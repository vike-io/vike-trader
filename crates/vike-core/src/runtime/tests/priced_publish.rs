//! **A price publishes only what it moves** — the regression gates of `crates/vike-core/src/runtime/tick_rows.rs`'s
//! `PricedPairs` and of the publish's reuse of what did not move (`publish.rs`' `published_recent_events`,
//! `crate::snapshot::AccountsEpochCache`, the account marks left out while the core runs).
//!
//! The claim the priced pairs exist for is "nothing a reader sees changes": a core that marks its prices moved only
//! for a pair whose price moves a published figure publishes, at every moment, the snapshot a core that marks them
//! for every pair publishes, but for its `sequence` and its `marks`. [`the_priced_pairs_publish_what_every_pair_would`]
//! holds the two equal after every message of a run that opens and closes positions on a dollar ledger, a coin
//! ledger and a converted ledger.

use super::*;
use crate::runtime::test_support::{core_of, publish_now, sim_engine_with};
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, MarketTick, TickLaneNo};
use vike_marketdata::{Symbol, TickQuote, TickTrade};
use vike_model::events::{FillEvent, PositionSide, TradeId};
use vike_model::{InstrumentKey, RiskLimits, Venue};
use vike_order_sessions::OrderSessions;
use vike_risk::RiskGate;

const COIN: &str = "BTC-PERPETUAL";
const COIN_OTHER: &str = "ETH-PERPETUAL";

/// The run's three engines: the dollar ledger on `sim` (`BTCUSDT`, `ETHUSDT`), a COIN ledger on `deribit` (an
/// inverse contract whose books are in the coin, half a coin of balance, so its dollar money moves with the
/// contract's price) and a CONVERTED ledger on `oanda` (a dollar account that admitted `FXQ0` and `FXQ1`, quoted in
/// yen at a rate, holding a long in `FXQ0`).
#[expect(clippy::type_complexity)] // the double names its table type (0317, 2026-12-28)
fn engines()
-> (Engine<RecordingClient<OrderSessions>>, Vec<(f64, Engine<RecordingClient<OrderSessions>>)>) {
    let mut dollar = sim_engine_with(RecordingClient::<OrderSessions>::default());
    dollar.set_extra_symbols(vec![Symbol::from("ETHUSDT")]);

    let mut grid = indexmap::IndexMap::new();
    grid.insert(COIN.to_string(), vike_model::ContractValue::inverse(10.0));
    let mut coin = Engine::new(
        Account::new(1.0, Venue::Deribit, Some(grid), BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Deribit,
        COIN,
    );
    coin.share_sessions(vike_order_sessions::test_support::table());
    coin.set_extra_symbols(vec![Symbol::from(COIN_OTHER)]);
    coin.account.set_coin_books(COIN.into());
    coin.account.balance = 0.5;

    let mut fx = Engine::new(
        Account::new(1.0, Venue::Oanda, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Oanda,
        "EURUSD",
    );
    fx.share_sessions(vike_order_sessions::test_support::table());
    fx.quote_asset = vike_model::Asset::USD;
    for symbol in ["FXQ0", "FXQ1"] {
        let admission: vike_execution::SymbolAdmission =
            serde_json::from_value(serde_json::json!({
                "route_key": fx.route_key,
                "symbol": symbol,
                "grid": {"tick_size": 0.01, "lot_size": 0.0001},
                "initial_mark": 100.0,
                "quote_currency": "JPY",
                "quote_rate": 1.0 / 150.0,
                "rate_as_of_ms": 0,
            }))
            .expect("a SymbolAdmission");
        assert_eq!(fx.admit_symbol(&admission), vike_execution::AdmitOutcome::Admitted, "{symbol}");
    }
    fx.account.positions.insert(
        (InstrumentKey::new(Venue::Oanda, "FXQ0"), PositionSide::Both),
        vike_execution::PositionEntry { size: 1_000.0, average_price: 150.0, ..Default::default() },
    );
    fx.sync_valuation_slots();
    (dollar, vec![(10_000.0, coin), (10_000.0, fx)])
}

/// A core over [`engines`] on a clock the run steps.
fn core_on(
    clock: &Arc<std::sync::atomic::AtomicI64>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let read = Arc::clone(clock);
    let (primary, extras) = engines();
    core_of(
        primary,
        extras,
        CoreConfig {
            seed_cash: 10_000.0,
            clock: Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed)),
            ..CoreConfig::default()
        },
    )
}

fn quote(venue: Venue, symbol: &str, bid: f64, at: i64) -> Ingest {
    Ingest::Quote(QuoteUpdate {
        venue,
        symbol: symbol.into(),
        quote: TickQuote {
            timestamp: at,
            local_timestamp: at,
            bid,
            ask: bid + 0.5,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: symbol.into(),
        },
        lane: TickLaneNo::NONE,
    })
}

fn trade(venue: Venue, symbol: &str, price: f64, at: i64) -> Ingest {
    Ingest::Trade(TradeUpdate {
        venue,
        symbol: symbol.into(),
        trade: TickTrade {
            timestamp: at,
            local_timestamp: at,
            price,
            size: 1.0,
            is_buyer_maker: false,
            symbol: symbol.into(),
        },
        lane: TickLaneNo::NONE,
    })
}

fn fill(venue: Venue, symbol: &str, side: i32, qty: f64, price: f64, at: i64) -> Ingest {
    Ingest::Event(Event::Fill(FillEvent {
        trade_id: TradeId::new(format!("t-{symbol}-{at}")).expect("a trade id"),
        order_client_id: Default::default(),
        venue,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: price,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: at,
        mark_price: None,
        position_side: PositionSide::Both,
    }))
}

/// One message as the live loop folds it, then its idle moment's publish when the core was marked for one (the
/// price cadence aside: both cores of the run publish at every marked idle moment, so only the pairs differ).
fn step(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    msg: &dyn Fn() -> Ingest,
    mark: Option<(Venue, &str, f64)>,
) {
    match mark {
        Some((venue, symbol, price)) => {
            let key = InstrumentKey::new(venue, symbol);
            let tick = MarketTick { key, price, timestamp: 0 };
            core.hot.market.state.lock().unwrap().slots.insert(key, tick);
            let _ = core.handle(Ingest::Market);
        }
        None => {
            let _ = core.handle(msg());
        }
    }
    core.boundary();
    if core.hot.dirty || core.hot.prices_moved {
        core.publish_guarded();
    }
}

/// What a reader sees of the published snapshot: all of it but its `sequence` and its `marks`.
///
/// The order table every key is said in is the process's test table, which the tests running beside this one write
/// to: it is compared by identity ([`same_table`]) and its rows are left out here, one blank table in its place.
fn seen(core: &CoreThread<RecordingClient<OrderSessions>>) -> String {
    static BLANK: std::sync::LazyLock<Arc<OrderSessions>> =
        std::sync::LazyLock::new(|| Arc::new(OrderSessions::new()));
    let mut snap = (*core.cold.snapshot.load_full()).clone();
    snap.sequence = 0;
    snap.marks.clear();
    snap.order_sessions = BLANK.clone();
    if let Some(notes) = snap.recent_notes.as_mut() {
        notes.sessions = BLANK.clone();
    }
    format!("{snap:?}")
}

/// Whether the two cores' published snapshots say their keys in one table.
fn same_table(
    a: &CoreThread<RecordingClient<OrderSessions>>,
    b: &CoreThread<RecordingClient<OrderSessions>>,
) -> bool {
    Arc::ptr_eq(&a.cold.snapshot.load().order_sessions, &b.cold.snapshot.load().order_sessions)
}

/// **The priced pairs publish, after every message, the snapshot that pricing every pair publishes** (but its
/// `sequence` and `marks`): quotes, trades and marks of pairs nobody holds and of held ones, positions opened and
/// closed (a closed row stays priced: its mark source moves with the price), a coin ledger whose money moves with its
/// contract's price with no position, and a converted ledger's held and unheld symbols. The reference core is priced
/// for every pair again after each of its publishes, the core before the priced pairs.
#[test]
fn the_priced_pairs_publish_what_every_pair_would() {
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(1_000));
    let mut subject = core_on(&clock);
    let mut every = core_on(&clock);
    let (sim, deribit, oanda) = (Venue::Sim, Venue::Deribit, Venue::Oanda);
    type Step = (Box<dyn Fn(i64) -> Ingest>, Option<(Venue, &'static str, f64)>);
    let q = |venue, symbol: &'static str, px: f64| -> Step {
        (Box::new(move |at| quote(venue, symbol, px, at)), None)
    };
    let t = |venue, symbol: &'static str, px: f64| -> Step {
        (Box::new(move |at| trade(venue, symbol, px, at)), None)
    };
    let f = |venue, symbol: &'static str, side: i32, qty: f64, px: f64| -> Step {
        (Box::new(move |at| fill(venue, symbol, side, qty, px, at)), None)
    };
    let m = |venue, symbol: &'static str, px: f64| -> Step {
        (Box::new(move |at| quote(venue, symbol, px, at)), Some((venue, symbol, px)))
    };
    let script: Vec<Step> = vec![
        // the first quote publishes (the pairs are not derived yet) and derives them: nothing is held on sim
        q(sim, "BTCUSDT", 100.0),
        q(sim, "ETHUSDT", 2_000.0),
        t(sim, "BTCUSDT", 101.0),
        m(sim, "ETHUSDT", 2_001.0),
        // a long opens in BTCUSDT: its price moves the equity now
        f(sim, "BTCUSDT", 1, 2.0, 101.0),
        q(sim, "BTCUSDT", 103.0),
        q(sim, "ETHUSDT", 2_002.0),
        t(sim, "BTCUSDT", 104.0),
        m(sim, "BTCUSDT", 104.5),
        // …and closes: the flat row stays
        f(sim, "BTCUSDT", -1, 2.0, 105.0),
        q(sim, "BTCUSDT", 99.0),
        q(sim, "BTCUSDT", 110.0),
        // the coin ledger's coin, held by nobody, values its money; its other contract values nothing
        q(deribit, COIN, 50_000.0),
        q(deribit, COIN_OTHER, 3_000.0),
        m(deribit, COIN, 50_500.0),
        t(deribit, COIN_OTHER, 3_010.0),
        q(deribit, COIN, 49_000.0),
        f(deribit, COIN, 1, 100.0, 49_000.0),
        q(deribit, COIN, 51_000.0),
        // the converted ledger: its held symbol, then its unheld one, then that one opened
        q(oanda, "FXQ0", 151.0),
        q(oanda, "FXQ1", 152.0),
        t(oanda, "FXQ1", 152.5),
        f(oanda, "FXQ1", -1, 500.0, 152.5),
        q(oanda, "FXQ1", 153.0),
        q(oanda, "FXQ0", 149.0),
        // ETHUSDT opened late
        q(sim, "ETHUSDT", 2_010.0),
        f(sim, "ETHUSDT", 1, 1.0, 2_010.0),
        q(sim, "ETHUSDT", 2_020.0),
        m(sim, "ETHUSDT", 2_030.0),
    ];
    for (i, (msg, mark)) in script.iter().enumerate() {
        let at = 1_000 + i as i64;
        clock.store(at, std::sync::atomic::Ordering::Relaxed);
        let msg = || msg(at);
        step(&mut subject, &msg, *mark);
        step(&mut every, &msg, *mark);
        every.price_every_pair();
        assert_eq!(seen(&subject), seen(&every), "step {i}: what a reader sees");
        assert!(same_table(&subject, &every), "step {i}: one order table");
    }
    let snap = subject.cold.snapshot.load_full();
    assert!(
        snap.positions.iter().any(|p| p.symbol == "BTCUSDT" && p.size == 0.0),
        "PREMISE: BTCUSDT opened and closed"
    );
    assert!(
        snap.portfolio.venues[2].positions.len() == 2,
        "PREMISE: the converted ledger holds two rows"
    );
    assert!(
        subject.cold.sequence < every.cold.sequence,
        "the priced pairs published less ({} against {})",
        subject.cold.sequence,
        every.cold.sequence
    );
}

/// **A pair is priced by what values it**: no position, no coin, no armed margin order, no mount ledger, no armed
/// book prices nothing (a quote marks nothing); a position, a coin ledger's coin and a live order under an armed
/// margin lane each price their pair, derived at the publish after the fact.
#[test]
fn a_pair_is_priced_by_a_position_a_coin_or_an_armed_margin_order() {
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(1_000));
    let mut core = core_on(&clock);
    let marked = |core: &mut CoreThread<RecordingClient<OrderSessions>>, msg: Ingest| {
        (core.hot.dirty, core.hot.prices_moved) = (false, false);
        let _ = core.handle(msg);
        core.hot.prices_moved
    };
    assert!(
        marked(&mut core, quote(Venue::Sim, "ETHUSDT", 2_000.0, 1)),
        "underived: every pair priced"
    );
    publish_now(&mut core);
    assert!(!marked(&mut core, quote(Venue::Sim, "ETHUSDT", 2_000.0, 2)), "nothing values ETHUSDT");
    assert!(marked(&mut core, quote(Venue::Deribit, COIN, 50_000.0, 3)), "the coin ledger's coin");
    assert!(!marked(&mut core, quote(Venue::Deribit, COIN_OTHER, 3_000.0, 4)), "nothing values it");
    assert!(
        marked(&mut core, quote(Venue::Oanda, "FXQ0", 151.0, 5)),
        "the converted ledger's long"
    );
    assert!(!marked(&mut core, quote(Venue::Oanda, "FXQ1", 151.0, 6)), "admitted, held by nobody");
    // a live order in ETHUSDT under an armed margin lane: its price is in the free buying power
    core.hot.engine.gate.limits.initial_margin_requirement = Some(0.1);
    let order = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("margin-1"),
        venue: Venue::Sim,
        symbol: "ETHUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1_900.0),
        ..Default::default()
    };
    let mut record = vike_model::OrderRecord::new(order);
    record.status = vike_model::OrderStatus::Accepted;
    core.hot.engine.registry.insert(vike_order_sessions::test_support::key("margin-1"), record);
    publish_now(&mut core);
    assert!(
        marked(&mut core, quote(Venue::Sim, "ETHUSDT", 2_001.0, 7)),
        "the armed margin lane's order"
    );
    core.hot.engine.gate.limits.initial_margin_requirement = None;
    publish_now(&mut core);
    assert!(
        !marked(&mut core, quote(Venue::Sim, "ETHUSDT", 2_002.0, 8)),
        "disarmed: the order values nothing"
    );
    // a fill opens ETHUSDT: the core publishes the fill at once, and the pair from then on
    (core.hot.dirty, core.hot.prices_moved) = (false, false);
    let _ = core.handle(fill(Venue::Sim, "ETHUSDT", 1, 1.0, 2_002.0, 9));
    assert!(core.hot.dirty, "a fill publishes at once");
    publish_now(&mut core);
    assert!(marked(&mut core, quote(Venue::Sim, "ETHUSDT", 2_003.0, 10)), "the position prices it");
}

/// **The publish reuses what did not move**: the recent-events list is the same `Arc` while no line landed and a new
/// one once a line did; the account-set epoch is what a fresh derivation gives, again after an engine's key moved;
/// and the account marks are left out while the core runs and listed at its end.
#[test]
fn the_publish_reuses_the_ring_and_the_epoch_and_lists_marks_at_the_end() {
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(1_000));
    let mut core = core_on(&clock);
    let _ = core.handle(quote(Venue::Sim, "BTCUSDT", 100.0, 1));
    let first = publish_now(&mut core);
    let again = publish_now(&mut core);
    assert!(
        Arc::ptr_eq(&first.recent_events, &again.recent_events),
        "no line landed: the same list"
    );
    let _ = core.handle(fill(Venue::Sim, "BTCUSDT", 1, 1.0, 100.0, 2));
    let filled = publish_now(&mut core);
    assert!(!Arc::ptr_eq(&again.recent_events, &filled.recent_events), "a line landed");
    assert_eq!(
        &*filled.recent_events,
        core.hot.recent.iter().cloned().collect::<Vec<_>>().as_slice()
    );
    assert!(!filled.recent_events.is_empty(), "PREMISE: the fill wrote a line");

    let fresh = crate::snapshot::accounts_epoch_of(
        std::iter::once(&core.hot.engine)
            .chain(core.hot.extra_engines.iter().map(|(_, e)| e))
            .enumerate()
            .map(|(i, e)| crate::snapshot::EngineEpochKey::of(i, e)),
    );
    assert_eq!(filled.accounts_epoch, fresh, "the kept epoch is the derived one");
    core.hot.extra_engines[0].1.stand_in = true;
    let moved = publish_now(&mut core);
    assert_ne!(moved.accounts_epoch, filled.accounts_epoch, "an engine's key moved: derived again");
    let fresh = crate::snapshot::accounts_epoch_of(
        std::iter::once(&core.hot.engine)
            .chain(core.hot.extra_engines.iter().map(|(_, e)| e))
            .enumerate()
            .map(|(i, e)| crate::snapshot::EngineEpochKey::of(i, e)),
    );
    assert_eq!(moved.accounts_epoch, fresh);

    assert!(moved.marks.is_empty(), "no marks while the core runs");
    core.publish_final();
    let last = core.cold.snapshot.load_full();
    assert!(
        last.marks.iter().any(|(_, s, _)| s == "BTCUSDT"),
        "the last publish lists the marks: {:?}",
        last.marks
    );
}
