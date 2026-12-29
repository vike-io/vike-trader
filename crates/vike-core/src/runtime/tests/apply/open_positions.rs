//! The open-position limits (RISK-10) at the core, one test per verb row the core lowers: a strategy's entry past
//! `open_positions_max` heard as a typed denial (row 1), a bracket's exits released over a full limit (row 5), the
//! operator's own order judged by the same law (row 14), the panic button's and a margin call's closes passing over a
//! full limit (rows 15, 16), and the counts a replay rebuilds (§4.3). Every close passes by ONE rule: the lane runs
//! only for an order that is no covered reduce (`RiskGate::judge`'s `covered_reduce`, `vike_model::is_covered_reduce`:
//! the position covers it in direction and size, whatever its flag).
//!
//! Elsewhere: the engine's gather (`crates/vike-execution/tests/risk/open_positions.rs`), a held order (rows 4 and 12:
//! `crates/vike-core/src/runtime/tests/emulated.rs` and `crates/vike-core/src/runtime/tests/held_release/releasing.rs`),
//! a rebalance (row 9: `crates/vike-core/src/runtime/cold/tests/rebalance/release_law.rs`) and the lane twin's
//! hand-over (`crates/vike-core/src/runtime/tests/mount_account/core_minted_orders.rs`).

use std::sync::{Arc, Mutex};
use vike_order_sessions::OrderSessions;

use super::*;
use vike_marketdata::TickQuote;
use vike_model::events::PositionSide;
use vike_model::{OrderBroker, OrderPlacement, RefusalOrderDenial, SymbolId};

/// A strategy that does nothing on its own: the test lowers its intents.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

/// Every denial a strategy hears, in order.
type Heard = Arc<Mutex<Vec<RefusalOrderDenial>>>;

/// A strategy that places one market buy of 1 on its own symbol at its first quote, through the broker seam as a
/// strategy file does, and keeps every denial it hears.
struct BuysOnce(Heard, bool);

impl Strategy<LiveBroker<'_>> for BuysOnce {
    fn on_tick_quote(&mut self, b: &mut LiveBroker, _: &TickQuote) {
        if !std::mem::replace(&mut self.1, true) {
            b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_order_event(&mut self, _: &mut LiveBroker, e: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, .. } = &e.kind {
            self.0.lock().unwrap().push(*denial);
        }
    }
}

/// A core mounted on sim/`BTCUSDT` running `strategy`, also accepting `ETHUSDT`, holding one open-position slot.
fn one_slot_running(
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(Venue::Sim, "BTCUSDT", "1m", strategy)),
        ..CoreConfig::default()
    });
    c.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    c.hot.engine.gate.limits.open_positions_max = Some(1);
    c
}

/// [`one_slot_running`] a strategy that does nothing.
fn one_slot() -> CoreThread<RecordingClient<OrderSessions>> {
    one_slot_running(Box::new(Idle))
}

fn hold(c: &mut CoreThread<RecordingClient<OrderSessions>>, symbol: &str, size: f64) {
    c.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(Venue::Sim, symbol), PositionSide::Both),
        vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
    );
}

fn limit(symbol: &str, side: i32, qty: f64) -> OrderIntent {
    OrderIntent::Submit(Box::new(OrderRequest {
        venue: Venue::Sim,
        symbol: symbol.into(),
        side,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    }))
}

/// **Row 1**: the mounted strategy's entry on a new symbol at the limit never reaches the venue, and the strategy
/// hears it as the typed denial `OverOpenPositions`, never words.
#[test]
fn a_strategy_hears_denied_over_open_positions() {
    let heard = Heard::default();
    let mut c = one_slot_running(Box::new(BuysOnce(Arc::clone(&heard), false)));
    // the mount hears its order events as a spawned core's are collected
    c.hot.engine.collect_applied_fills = true;
    hold(&mut c, "ETHUSDT", 1.0);
    let quote = TickQuote {
        timestamp: 1,
        local_timestamp: 1,
        bid: 99.0,
        ask: 101.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    c.drive_strategy_tick_named("sim", "BTCUSDT", 99.0, 101.0, 1, |s, ctx| {
        s.on_tick_quote(ctx, &quote)
    });
    c.dispatch_applied_fills();
    assert!(c.hot.engine.client.submissions.is_empty(), "the entry never reached the venue");
    let heard = heard.lock().unwrap().clone();
    assert_eq!(heard, [RefusalOrderDenial::OverOpenPositions], "{:?}", c.hot.recent);
}

/// **Row 15**: the panic button's closes are covered reduces and pass while the account is OVER the limit (two
/// symbols open against one slot, as adopted positions can leave it).
#[test]
fn a_flatten_passes_over_the_limit() {
    let mut c = one_slot();
    hold(&mut c, "BTCUSDT", 2.0);
    hold(&mut c, "ETHUSDT", -3.0);
    let order_client_ids =
        c.apply_intent(OrderIntent::MarketExit { venue: None, account: None }, 1);
    assert_eq!(order_client_ids.len(), 2, "one close per open position");
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 2, "both closes reached the venue: {:?}", c.hot.recent);
    assert!(sent.iter().all(|o| o.reduce_only), "{sent:?}");
}

/// **Row 14**: the operator's order meets the same gate by the same law: an open on a new symbol at the limit is
/// refused, a close of the open symbol passes.
#[test]
fn an_operator_open_at_the_limit_is_refused_and_a_close_passes() {
    let mut c = one_slot();
    hold(&mut c, "BTCUSDT", 2.0);
    c.apply_intent(limit("ETHUSDT", 1, 1.0), 1);
    assert!(c.hot.engine.client.submissions.is_empty(), "the open was refused");
    c.apply_intent(limit("BTCUSDT", -1, 2.0), 2);
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "the close passed: {:?}", c.hot.recent);
    assert_eq!((sent[0].symbol.as_str(), sent[0].side), ("BTCUSDT", -1));
}

/// [`one_slot`], also accepting `SOLUSDT`: the third symbol a non-vacuity check opens on.
fn one_slot_of_three() -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = one_slot();
    c.hot.engine.set_extra_symbols(vec!["ETHUSDT".into(), "SOLUSDT".into()]);
    c
}

/// **Row 5**: a bracket's held exits are covered reduces of the position its entry opened, so they are released while
/// the account is OVER the limit (a position on another symbol appeared after the entry was placed), and an entry on
/// a third symbol at that moment is refused: the limit is armed, and the exits pass by the covered-reduce rule.
#[test]
fn a_bracket_child_that_closes_passes_at_the_limit() {
    let mut c = one_slot_of_three();
    let spec = super::bracket_contingency::bracket_spec();
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the entry went: {:?}", c.hot.recent);
    hold(&mut c, "ETHUSDT", 1.0);
    super::bracket_contingency::feed_full_fill(&mut c, &ids[0], 1, 2.0, 100.0);
    let sent: Vec<OrderClientId> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect();
    assert!(
        sent.contains(&ids[1]) && sent.contains(&ids[2]),
        "both exits released over the limit: {sent:?} {:?}",
        c.hot.recent
    );
    c.apply_intent(limit("SOLUSDT", 1, 1.0), 2);
    let sent = c.hot.engine.client.submissions.len();
    assert_eq!(sent, 3, "a new symbol is refused: {:?}", c.hot.recent);
}

/// **Row 16**: a margin-call liquidation sends covered reduces, so its close goes out while the account is OVER the
/// limit (two symbols against one slot), the same account refusing an entry on a third symbol a moment before.
#[test]
fn the_margin_call_close_passes_over_the_limit() {
    let mut c = one_slot_of_three();
    hold(&mut c, "BTCUSDT", 300.0);
    hold(&mut c, "ETHUSDT", -3.0);
    c.apply_intent(limit("SOLUSDT", 1, 1.0), 1);
    assert!(c.hot.engine.client.submissions.is_empty(), "the limit is full: {:?}", c.hot.recent);
    // at 40 the long is down 18 000 on a seed of 10 000
    for (symbol, bid) in [("BTCUSDT", 40.0), ("ETHUSDT", 100.0)] {
        let instrument = vike_model::InstrumentKey::new(Venue::Sim, symbol);
        c.hot.engine.price_board.set_quote(instrument, bid, bid + 0.5, 2);
    }
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    c.sweep_margin_call(&config, 3);
    let sent = &c.hot.engine.client.submissions;
    assert!(
        sent.iter().any(|o| o.symbol.as_str() == "BTCUSDT" && o.side == -1),
        "the liquidation's close went out: {sent:?} {:?}",
        c.hot.recent
    );
    assert!(sent.iter().all(|o| o.reduce_only), "{sent:?}");
}

/// **§4.3**: the counts derive from the book, and a replay rebuilds the book. A journaling core holds an `X` position
/// and a resting `Y` entry against a limit of two and refuses a `Z` entry, all in the tail after its `Snapshot`; the
/// state a restart restores from that journal gathers the same counts and keeps the limit, and the fenced offline
/// replay reproduces the live digest.
#[test]
fn the_open_position_counts_after_a_replay_equal_the_counts_before() {
    let dir = crate::scratch::Scratch::reserved("open-positions-replay");
    let journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let mut c = core_of(
        engine_on(Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig { journal_fence_waits_out_stalls: true, journal, ..Default::default() },
    );
    c.hot.engine.set_extra_symbols(vec!["Y".into(), "Z".into()]);
    c.hot.engine.gate.limits.open_positions_max = Some(2);
    c.write_snap(1);
    for (id, symbol) in [("x-1", "X"), ("y-1", "Y"), ("z-1", "Z")] {
        let buy = OrderRequest {
            order_client_id: vike_order_sessions::test_support::key(id),
            venue: Venue::Deribit,
            symbol: symbol.into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(100.0),
            ..Default::default()
        };
        c.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(buy)))));
    }
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "Z is refused: {:?}", c.hot.recent);
    for event in fill_events(&OrderClientId::new("x-1"), "deribit", "X", 1, 1.0, 100.0) {
        c.dispatch(Ingest::Event(event));
    }
    let z = vike_order_sessions::test_support::key("z-1");
    let live = c.hot.engine.open_positions_excluding("Z".into(), &z, None);
    assert_eq!(live, vike_risk::RiskOpenPositions { all: 2, long: 2, short: 0 });
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");

    let state =
        crate::replay::restore_from_journal(&dir, &vike_order_sessions::test_support::table())
            .expect("readable")
            .expect("a Snapshot");
    let restored = Engine::from_snapshot(
        &state.engines[0],
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    assert_eq!(restored.gate.limits.open_positions_max, Some(2), "the limit rides the Snapshot");
    assert_eq!(restored.open_positions_excluding("Z".into(), &z, None), live, "the same counts");

    let live_state = c.hot.engine.snapshot_state();
    c.write_snap(9_000);
    drop(c);
    let out = crate::replay::replay_offline::<OrderSessions>(&dir)
        .unwrap_or_else(|e| panic!("the fence: {e}"));
    let digest = vike_order_sessions::test_support::in_table(|| {
        vike_execution::state_hash(std::slice::from_ref(&live_state))
    });
    assert_eq!(out.final_hash, digest, "the replay reproduces the live state");
}
