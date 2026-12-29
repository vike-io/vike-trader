//! THE READ HALF of the multi-symbol lane, live side: three gaps closed here, and the fourth —
//! `bars` — closed since, in its own PR.
//!
//! `crates/vike-simulator/tests/parity/multi_symbol_read_parity.rs` established the law — **a read names a
//! symbol, and the answer must be about that symbol, whichever series woke the strategy** — by
//! running one portable probe through `OrderBrokerSimulator` and `LiveBroker`. It could only reach the BAR
//! lane, so it proved the law exactly where `CoreThread::declared_views` was already wired and
//! pinned the rest in `docs/superpowers/specs/2026-08-07-multi-symbol-read-half.md`.
//!
//! This file is the live-only remainder. Each block below drives ONE of the spec's gaps to failure
//! on the pre-change code, so the assertions ARE the regression proof rather than a restatement:
//!
//! 1. **The non-dispatch lanes carried EMPTY per-symbol tables.** `on_fill`, `on_order_event`,
//!    `on_feed_status`, `on_flow_toxicity`, `on_tick_mark` and `on_strategy_params` all built their
//!    `LiveBroker` with `positions: Vec::new(), prices: Vec::new()`, so every per-symbol read inside
//!    them fell through to that dispatch's SCALAR — a wrong number inside a hook, not a missing one.
//!    `vike_market_making::xemm`'s `HedgeLedger` module doc names it as one of three reasons the maker folds
//!    its own fill stream instead of reading inventory through the `OrderBroker` seam.
//! 2. **A declared leg resolved against the DISPATCHING venue's engine**, so a
//!    `MountLeg::at(symbol, other_venue)` leg — the shape an xEMM hedge requires by construction —
//!    reported the MAKER venue's book for the hedge instrument.
//! 3. **The tag registry keyed on the DISPATCHING series.** `drain_broker` built
//!    `{mount_index}|{venue}|{symbol}|{tag}` from its own arguments, which are the bar's / the tick's /
//!    the FILL's. A `cancel_tagged` issued from a lane whose drain series differs from the one that
//!    placed the quote looked up a key that was never written, found nothing, and silently left a
//!    REAL order resting at the venue. Tags are gone (decision 0313): a cancel names the id `place`
//!    minted, resolved by the MOUNT's index whichever series drains it, and the same two-direction
//!    pin (`multi_symbol_reads/tag_registry.rs`) holds it.
//!
//! ⚠ The fourth gap — `LiveBroker::bars` ignoring its `symbol` argument on every lane — was pinned
//! here as STILL OPEN, because closing it grows `LiveBroker`, which is built once per MARKET MESSAGE
//! on `drive_strategy_tick`. It is closed: `LiveBrokerState::bar_views` is the per-symbol table, filled
//! by the same `CoreThread::declared_views` pass and the same per-leg venue rule as the two above,
//! and `multi_symbol_read_parity.rs`'s `live_bars_are_symbol_addressed` is the inverted pin. The
//! same change gave an UNCARRIED symbol the empty answer instead of the dispatching series' numbers;
//! `vike_core`'s `LiveBrokerState::carries` carries that argument.
//!
//! # How these tests are made non-vacuous
//!
//! The two legs are given opposite-signed positions of different magnitude and DISJOINT price bands
//! (leg A in the 100s, leg B in the 50s), so ONE number identifies which instrument answered. Every
//! `#[test]` doc states what the pre-change code returned instead, and the values are chosen so that
//! number is never coincidentally the right one. The two `⚠ BYTE-IDENTITY GUARD` tests are the
//! exception and say so: they pass before and after, and exist to fail on the over-reach.
//!
//! Every position a declared mount reads is its OWN SHARE, its row of the mount's ledger (the owner's ruling of
//! 2026-12-23): a fill no mount minted moves the account, never a leg's row
//! (`non_dispatch_lanes.rs`'s `a_declared_legs_position_is_its_row_not_the_accounts`).
//!
//! ⚠ One design decision here is NOT observable and therefore NOT asserted: on the FILL lane
//! `declared_views` writes no row for the DISPATCHING symbol, so `position(f.symbol)` inside
//! `on_fill` keeps answering from the row THIS fill folded into (the mount's share after it) rather
//! than from the row after the whole batch. Proving it would need two fills on ONE
//! symbol inside ONE ingest message, and THIS HARNESS carries one `Event::Fill` per message (the core's own
//! rig pins it: `crates/vike-core/src/runtime/tests/multi_mount/share_reads.rs`'s
//! `on_fill_reads_the_share_after_each_fill_of_a_batch`).
//!
//! ⚠⚠ "so the two values can never differ here" is what this paragraph used to say, and it is true
//! only of the harness — NOT of the runtime, where a bar-close paper fill of two resting orders or
//! a reconcile fold produces a multi-fill batch. Every other declared leg reads its ledger row as the batch's
//! fills folded so far: each fill folds into its row before its own delivery, so a leg reads no fill of the batch
//! still to come.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::{CoreConfig, LiveBroker, Mount, MountLeg, spawn_core, spawn_core_multi};
use vike_execution::{Account, BalanceMode, BarUpdate, Engine, ExecutionClient};
use vike_marketdata::Bar;
use vike_marketdata::test_support::flat_bar_unit_volume;
use vike_model::RiskLimits;
use vike_model::SymbolId;
use vike_model::events::{Event, FillEvent, TradeId};
use vike_model::{
    FeedStatus, Fill, OrderBroker, OrderEvent, OrderPlacement, OrderRequest, Strategy,
};
use vike_risk::RiskGate;

#[path = "multi_symbol_reads/contract_values.rs"]
mod contract_values;
#[path = "multi_symbol_reads/non_dispatch_lanes.rs"]
mod non_dispatch_lanes;
#[path = "multi_symbol_reads/tag_registry.rs"]
mod tag_registry;

const VENUE: Venue = Venue::Binance;
/// The HEDGE venue for the cross-venue block — a second ENGINE, not a second symbol.
const VENUE_B: Venue = Venue::Bybit;
/// The MOUNTED symbol — leg A. Priced in the 100s.
const LEG_A: &str = "BTCUSDT";
/// The DECLARED second leg. Priced in the 50s, so one price identifies the series.
const LEG_B: &str = "ETHUSDT";
/// Never declared by any mount here: the order path REFUSES it, which is how the order-event lane
/// below gets a dispatch whose symbol is NEITHER leg.
const UNDECLARED: &str = "SOLUSDT";
/// The SAME-VENUE declared leg. Deliberately the SAME symbol as `UNDECLARED`: every other test here
/// leaves it undeclared (which is how they get a dispatch whose symbol is neither leg), and
/// `a_same_venue_leg_reads_and_writes_the_same_book` DECLARES it — so one symbol exercises both
/// sides of the declaration rule, and `engine()`'s `extra_symbols` already carries it.
const LEG_C: &str = UNDECLARED;
const INTERVAL: &str = "1m";

/// Leg A ends up LONG this much, leg B SHORT this much — distinct magnitudes AND distinct signs, so
/// a position read that answered about the wrong leg cannot coincidentally look right.
const POS_A: f64 = 3.0;
const POS_B: f64 = -7.0;
const PRICE_A: f64 = 100.0;
const PRICE_B: f64 = 50.0;
/// Leg C is seeded LONG on the MOUNT's own venue, at a magnitude shared with neither other leg.
const POS_C: f64 = 11.0;
const PRICE_C: f64 = 25.0;

/// The resting quote's label: words for people, compared nowhere (the quote is addressed by its id).
const QUOTE_LABEL: &str = "q";
/// Well inside leg A's band, so the resting quote is neither collared nor crossed away.
const QUOTE_PRICE: f64 = 90.0;

// ---------------------------------------------------------------------------------------------
// harness
// ---------------------------------------------------------------------------------------------

// Every bar below is `flat_bar_unit_volume`, whose `symbol` is `None`: live bars arrive
// symbol-less, and the runtime's `Ingest::BarClose` arm stamps the series symbol (#924).

fn close_bar(h: &vike_core::CoreHandle, symbol: &str, ts: i64, px: f64) {
    close_bar_on(h, VENUE.word(), symbol, ts, px);
}

fn close_bar_on(h: &vike_core::CoreHandle, venue: &str, symbol: &str, ts: i64, px: f64) {
    h.bar_sender()
        .close(BarUpdate {
            venue: Venue::from_word(venue).expect("a roster venue"),
            symbol: symbol.into(),
            interval: vike_marketdata::test_support::bar_interval(INTERVAL),
            bar: flat_bar_unit_volume(ts, px),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        })
        .unwrap();
}

fn fill(
    order_client_id: &str,
    venue: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    px: f64,
) -> FillEvent {
    FillEvent {
        // minted by this helper — same `t-<venue>-<symbol>-<side>` bytes as before
        trade_id: TradeId::prefixed("t-", format_args!("{venue}-{symbol}-{side}")),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// What the strategy could SEE at one dispatch, tagged with the LANE it was taken on. Every field is
/// a read the portable `OrderBroker` surface promises to answer about the symbol NAMED.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    lane: &'static str,
    pos_a: f64,
    pos_b: f64,
    /// The SAME-VENUE declared leg. Only `a_same_venue_leg_reads_and_writes_the_same_book` declares
    /// it, so every other test here holds nothing in it and reads `0.0` — no existing assertion moves.
    pos_c: f64,
    price_a: f64,
    price_b: f64,
}

/// The id the strategy names `name` by (`OrderBroker::symbol`, the one door from text). A symbol the mount does not
/// trade gets its own id outside the universe (from a broker with no table of them, none: the first id past the
/// universe stands in), which every read answers as not traded and the order path refuses.
fn id_of<B: OrderBroker>(b: &B, name: &str) -> SymbolId {
    b.symbol(name).unwrap_or(SymbolId::from_index(b.symbols().count()))
}

fn look<B: OrderBroker>(lane: &'static str, b: &B) -> Look {
    let (a, leg_b, c) = (id_of(b, LEG_A), id_of(b, LEG_B), id_of(b, LEG_C));
    Look {
        lane,
        pos_a: b.position(a),
        pos_b: b.position(leg_b),
        pos_c: b.position(c),
        price_a: b.price(a),
        price_b: b.price(leg_b),
    }
}

/// One scripted action per `on_bar`, keyed on the BAR's `ts` and its series' symbol rather than on a dispatch
/// counter — deliberately, because a declared mount receives its leg's bars and an undeclared one does not, so
/// a counter would silently mean different things in the two runs the byte-identity guards compare; and a declared
/// mount steps on every bar of its set at one close (decision 0307 as amended 2026-12-13), so an act names the series
/// whose dispatch it rides.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Nothing,
    /// Submit both legs, so their fills come back ATTRIBUTED to this mount. Attribution is required,
    /// not decorative: `dispatch_applied_fills` routes by minted order client id and falls back to a
    /// `(venue, symbol)` match that knows nothing about declared legs, so an UNattributed leg-B fill
    /// never reaches a mount whose own symbol is leg A at all.
    SeedLegs,
    /// [`Act::SeedLegs`] for a mount that declares no legs: both orders on the mount's own symbol
    /// (`""`), the one shape the drain lets such a mount send (another symbol is refused), so its two
    /// order client ids exist for the fills a test injects, one of them naming leg B.
    SeedOwn,
    /// [`Act::SeedLegs`] plus a buy of [`POS_C`] on the same-venue leg [`LEG_C`]: one order of the mount's own per
    /// row of its ledger, the own symbol's, the cross-venue leg's and the same-venue leg's.
    SeedThree,
    /// Submit a symbol the mount never declared — refused, and the refusal arrives as a `Denied`
    /// order event whose dispatch symbol is NEITHER leg.
    SubmitUndeclared,
    /// Rest a limit quote on the mount's own symbol and keep the id `place` answers.
    PlaceQuote,
    /// Cancel the kept quote by its id.
    CancelQuote,
    /// A resting quote on the mount's own series PLUS a hedge order on the declared cross-venue leg
    /// — the two-venue state `mass_cancel_pulls_the_mounts_book_not_the_drains` needs before it can
    /// ask which book a `mass_cancel()` pulls.
    QuoteAndHedge,
}

/// Records a [`Look`] on every hook it is given, and drives [`Act`]s off the bar lane.
struct Probe {
    looks: Arc<Mutex<Vec<Look>>>,
    script: Vec<(i64, &'static str, Act)>,
    /// Call `mass_cancel()` from inside `on_fill` — the canonical use of the verb (a maker pulling
    /// its quotes on adverse selection), and the ONE lane where the drain series is the fill's
    /// rather than the mount's.
    mass_cancel_on_fill: bool,
    /// Submit a MARKET order for this symbol from inside `on_fill` — the WRITE half of the
    /// read/write venue split, observable as which venue's client received it.
    submit_on_fill: Option<&'static str>,
    /// The id of the quote [`Act::PlaceQuote`] rested, which [`Act::CancelQuote`] names.
    quote: Option<vike_model::OrderStrategyId>,
}

impl Probe {
    fn new(looks: &Arc<Mutex<Vec<Look>>>, script: Vec<(i64, &'static str, Act)>) -> Self {
        Probe {
            looks: Arc::clone(looks),
            script,
            mass_cancel_on_fill: false,
            submit_on_fill: None,
            quote: None,
        }
    }

    fn mass_cancelling(mut self) -> Self {
        self.mass_cancel_on_fill = true;
        self
    }

    fn submitting_on_fill(mut self, symbol: &'static str) -> Self {
        self.submit_on_fill = Some(symbol);
        self
    }
}

impl Strategy<LiveBroker<'_>> for Probe {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        self.looks.lock().unwrap().push(look("bar", b));
        let symbol = bar.symbol.map_or("", |s| s.as_str());
        let act = self
            .script
            .iter()
            .find(|(ts, on, _)| *ts == bar.timestamp && *on == symbol)
            .map(|(.., a)| *a)
            .unwrap_or(Act::Nothing);
        match act {
            Act::Nothing => {}
            Act::SeedLegs => {
                b.place(id_of(b, LEG_A), "", 1, POS_A, OrderPlacement::Market, false);
                b.place(id_of(b, LEG_B), "", -1, -POS_B, OrderPlacement::Market, false);
            }
            Act::SeedOwn => {
                b.place(id_of(b, LEG_A), "", 1, POS_A, OrderPlacement::Market, false);
                b.place(SymbolId::OWN, "", -1, -POS_B, OrderPlacement::Market, false);
            }
            Act::SeedThree => {
                b.place(id_of(b, LEG_A), "", 1, POS_A, OrderPlacement::Market, false);
                b.place(id_of(b, LEG_B), "", -1, -POS_B, OrderPlacement::Market, false);
                b.place(id_of(b, LEG_C), "", 1, POS_C, OrderPlacement::Market, false);
            }
            // placed, so its refusal is heard under the id `place` minted (decision 0313)
            Act::SubmitUndeclared => {
                b.place(id_of(b, UNDECLARED), "undeclared", 1, 1.0, OrderPlacement::Market, false);
            }
            // A resting quote on the MOUNT's own symbol (`""`) plus a hedge order on the declared
            // cross-venue leg, so the hedge venue has a real order whose order client id a fill can
            // name; both placed, so their lifecycles are heard.
            Act::QuoteAndHedge => {
                let quote = OrderPlacement::Limit { price: QUOTE_PRICE };
                b.place(SymbolId::OWN, QUOTE_LABEL, 1, 1.0, quote, false);
                b.place(id_of(b, LEG_B), "hedge", -1, 1.0, OrderPlacement::Market, false);
            }
            // `""` is the mount's own symbol whichever series drains, and the cancel names the id,
            // never a series: what the two-direction pin in `tag_registry.rs` holds.
            Act::PlaceQuote => {
                let quote = OrderPlacement::Limit { price: QUOTE_PRICE };
                self.quote = Some(b.place(SymbolId::OWN, QUOTE_LABEL, 1, 1.0, quote, false));
            }
            Act::CancelQuote => {
                if let Some(quote) = self.quote {
                    b.cancel(quote);
                }
            }
        }
    }

    fn on_fill(&mut self, b: &mut LiveBroker, _f: &Fill) {
        self.looks.lock().unwrap().push(look("fill", b));
        if self.mass_cancel_on_fill {
            b.mass_cancel();
        }
        if let Some(symbol) = self.submit_on_fill {
            b.place(id_of(b, symbol), "", 1, 1.0, OrderPlacement::Market, false);
        }
    }

    fn on_order_event(&mut self, b: &mut LiveBroker, _event: &OrderEvent) {
        self.looks.lock().unwrap().push(look("order_event", b));
    }

    fn on_feed_status(&mut self, b: &mut LiveBroker, _s: FeedStatus) {
        self.looks.lock().unwrap().push(look("feed_status", b));
    }
}

/// The `ExecutionClient` the tests observe through: it fills NOTHING, so a limit order RESTS and a
/// cancel by id that resolves is visible as a `cancel` on the wire — and one that does NOT
/// resolve is visible as its ABSENCE, which is the exact failure mode the id-index block is
/// about (no error, no event, a real order still resting).
struct ProbeClient {
    submissions: Arc<Mutex<Vec<(String, String)>>>,
    cancels: Arc<Mutex<Vec<String>>>,
}

impl ExecutionClient for ProbeClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        r: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.submissions.lock().unwrap().push((
            vike_order_sessions::test_support::name(r.order_client_id).to_string(),
            r.symbol.to_string(),
        ));
        Ok(())
    }
    fn cancel(
        &mut self,
        key: vike_model::orders::client_id::OrderIdKey,
        sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        let order_client_id = &sessions.render(key);
        self.cancels.lock().unwrap().push(order_client_id.to_string());
        Ok(())
    }
}

/// One client plus the two observation cells it writes into.
struct Wires {
    client: ProbeClient,
    submissions: Arc<Mutex<Vec<(String, String)>>>,
    cancels: Arc<Mutex<Vec<String>>>,
}

fn wires() -> Wires {
    let submissions = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let client =
        ProbeClient { submissions: Arc::clone(&submissions), cancels: Arc::clone(&cancels) };
    Wires { client, submissions, cancels }
}

/// Block until the core has pushed `n` submissions to the client.
///
/// The ingest lane is ONE FIFO channel shared by every sender, so this is a plain progress wait, not
/// a race: the bar that buffers the orders was queued first. It exists so the fills injected next
/// can name the order client ids the mount ACTUALLY minted instead of a guessed session sequence — a guess
/// would silently mis-route (and the test would then assert about an unattributed fill) if the gate
/// ever rejected one of the seed orders.
fn wait_for_submissions(cell: &Arc<Mutex<Vec<(String, String)>>>, n: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        {
            let got = cell.lock().unwrap();
            if got.len() >= n {
                return got.iter().map(|(order_client_id, _)| order_client_id.clone()).collect();
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {n} submissions to reach the client — the RiskGate refused a \
             seed order, so nothing below would be testing what it claims to"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A `(venue, symbol)` engine that also accepts the other two symbols, so a declared leg's orders,
/// fills and bars are not turned away before the lane under test is reached.
fn engine(venue: Venue, symbol: &str, client: ProbeClient) -> Engine<ProbeClient> {
    let mut e = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        venue,
        symbol,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.set_extra_symbols(
        [LEG_A, LEG_B, UNDECLARED].iter().filter(|s| **s != symbol).map(|s| (*s).into()).collect(),
    );
    e
}

fn mount(symbols: Vec<MountLeg>, probe: Probe) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols,
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: LEG_A.into(),
        interval: INTERVAL.into(),
        strategy: Box::new(probe).into(),
    }
}

fn config(m: Mount) -> CoreConfig {
    let t = Arc::new(AtomicI64::new(0));
    CoreConfig {
        seed_cash: 1_000_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        strategy: Some(m),
        ..CoreConfig::default()
    }
}

/// The LAST look taken on `lane` — last rather than first because the seed orders can also produce
/// lifecycle events, and it is the final one (the refusal) the order-event test is about.
fn last_of(looks: &[Look], lane: &str) -> Look {
    looks
        .iter()
        .rfind(|l| l.lane == lane)
        .unwrap_or_else(|| panic!("no `{lane}` dispatch reached the strategy: {looks:#?}"))
        .clone()
}
