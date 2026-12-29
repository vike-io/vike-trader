//! THE READ HALF of the multi-symbol lane: does `OrderBroker::position(symbol)` / `price(symbol)` /
//! `bars(symbol)` answer about `symbol` in BOTH engines?
//!
//! The two-leg routing program (#909/#911/#913/#914/#916/#917/#918/#922/#924/#927/#997) fixed the
//! WRITE half: an order verb's `symbol` argument used to be discarded live, so a two-leg strategy
//! backtested correctly and traded wrongly. `vike-core/tests/wiring/multi_symbol_routing.rs` is that
//! program's regression proof, and it covers orders and bar DELIVERY.
//!
//! It does not cover the READS. A strategy decides from `position`/`price`/`bars` and only then
//! submits; routing the submission correctly while answering the reads about the WRONG instrument
//! moves the divergence one step upstream instead of removing it — the strategy now sends a
//! correctly-addressed order it should never have sent.
//!
//! # Why the probe is portable, and why the law is intrinsic
//!
//! [`ReadProbe`] is `impl<B: OrderBroker> Strategy<B>`, so the backtest engine and the live core run
//! the SAME source. But the two engines cannot be compared by tuple equality: a backtest step is
//! atomic (every symbol's bar `i` exists before any `on_bar` fires) while the live core is
//! event-driven (leg B's bar `i` has not arrived when leg A's dispatch runs), so `bars(B).len()`
//! legitimately differs. The comparison is therefore a LAW checked identically on both runs —
//! [`assert_reads_are_symbol_addressed`] — over observations that carry the same account state.
//! The two legs are given disjoint price bands (leg A in the 100s, leg B in the 50s) and opposite
//! positions, so a read that answers about the wrong instrument is unambiguous from one number.
//!
//! Both runs establish the positions with the probe's OWN two orders, each engine filling them its own
//! way: the backtest at the next bar, the live core's stub client ([`LegMarkClient`]) as it takes
//! them, each inside its own leg's band (a fill prices its leg). They must be the mount's own: a
//! strategy reads only its own share (the owner's ruling of 2026-12-23), so a fill no mount minted
//! moves the account and none of the reads here. The law is about what a read ANSWERS, not about how
//! the position got there.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use vike_core::{CoreConfig, Mount, MountLeg, spawn_core};
use vike_execution::testing::TestExecutionClient;
use vike_execution::{Account, BalanceMode, BarUpdate, Engine, ExecutionClient};
use vike_marketdata::Bar;
use vike_model::RiskLimits;
use vike_model::events::Event;
use vike_model::{OrderBroker, OrderCancelIntent, OrderPlacement, OrderRequest, Strategy};
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};

const VENUE: Venue = Venue::Binance;
/// The MOUNTED symbol — leg A. Its closes live in the 100s.
const LEG_A: &str = "BTCUSDT";
/// The DECLARED second leg. Its closes live in the 50s, so one close identifies the series.
const LEG_B: &str = "ETHUSDT";
const INTERVAL: &str = "1m";

/// Leg A ends up LONG this much, leg B SHORT this much — distinct magnitudes AND distinct signs,
/// so a position read that answers about the wrong leg cannot coincidentally look right.
const POS_A: f64 = 3.0;
const POS_B: f64 = -7.0;

const STEPS: usize = 4;

fn bar(ts: i64, px: f64, symbol: &str) -> Bar {
    Bar {
        // The BACKTEST caller stamps this; live, the runtime's `Ingest::BarClose` arm does (#924).
        symbol: Some(symbol.into()),
        ..vike_simulator::test_support::bar(ts, px, px, px, px, 1.0)
    }
}

fn series(symbol: &str, base: f64) -> Vec<Bar> {
    (0..STEPS).map(|i| bar(60_000 + i as i64 * 60_000, base + i as f64, symbol)).collect()
}

/// What the strategy could SEE at one dispatch. Every field is a read the portable `OrderBroker`
/// surface promises to answer about the symbol NAMED, not about whatever series happens to be
/// dispatching.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    /// `bar.symbol` of the bar this dispatch carried — which series woke the strategy.
    dispatch: Option<String>,
    pos_a: f64,
    pos_b: f64,
    price_a: f64,
    price_b: f64,
    /// `bars(LEG_A).last().close`, `0.0` when that series is empty.
    last_a: f64,
    last_b: f64,
}

/// PORTABLE by construction (`impl<B: OrderBroker> Strategy<B>`) — the backtest and the live core
/// mount the very same code, which is what makes a disagreement between them a RUNTIME defect
/// rather than two strategy copies drifting.
struct ReadProbe {
    looks: Arc<Mutex<Vec<Look>>>,
    /// The two legs submitted once, so each engine's own fill path establishes the positions the
    /// law is read against.
    seeded: bool,
}

impl<B: OrderBroker> Strategy<B> for ReadProbe {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        let leg_a = broker.symbol(LEG_A).expect("leg A is in the universe");
        let leg_b = broker.symbol(LEG_B).expect("leg B is in the universe");
        self.looks.lock().unwrap().push(Look {
            dispatch: bar.symbol.map(String::from),
            pos_a: broker.position(leg_a),
            pos_b: broker.position(leg_b),
            price_a: broker.price(leg_a),
            price_b: broker.price(leg_b),
            last_a: broker.bars(leg_a).last().map_or(0.0, |b| b.close),
            last_b: broker.bars(leg_b).last().map_or(0.0, |b| b.close),
        });
        if !self.seeded {
            self.seeded = true;
            // the two-leg taker's shape (`PairsZScore`): a market `place` per named leg, no label
            broker.place(leg_a, "", 1, POS_A, OrderPlacement::Market, false);
            broker.place(leg_b, "", -1, -POS_B, OrderPlacement::Market, false);
        }
    }
}

/// Observations from the point both engines carry the same account state. The first two dispatches
/// are the seeding step's, and are deliberately excluded: the engines fill the seed at different
/// points (live as the client takes it, the backtest at the next bar), which is about the ENGINES'
/// cadence, not about symbol addressing.
const SETTLED_FROM: usize = 2;

fn settled(looks: &[Look]) -> &[Look] {
    assert!(
        looks.len() > SETTLED_FROM,
        "the probe must observe past the seeding step, got {} looks",
        looks.len()
    );
    &looks[SETTLED_FROM..]
}

/// THE LAW, applied identically to both engines' observations.
///
/// A read names a symbol; the answer must be about THAT symbol, whichever series woke the
/// strategy. Nothing here mentions an engine — that is the point.
fn assert_reads_are_symbol_addressed(looks: &[Look], engine: &str) {
    for (i, l) in looks.iter().enumerate() {
        assert_eq!(
            l.pos_a, POS_A,
            "{engine}[{i}] dispatch={:?}: position({LEG_A}) must be leg A's own position \
             ({POS_A}); reading {} means the answer came from whichever series dispatched",
            l.dispatch, l.pos_a
        );
        assert_eq!(
            l.pos_b, POS_B,
            "{engine}[{i}] dispatch={:?}: position({LEG_B}) must be leg B's own position ({POS_B})",
            l.dispatch
        );
        assert!(
            (100.0..200.0).contains(&l.price_a),
            "{engine}[{i}] dispatch={:?}: price({LEG_A}) = {} is outside leg A's price band — a \
             price answered about the wrong instrument",
            l.dispatch,
            l.price_a
        );
        assert!(
            (50.0..100.0).contains(&l.price_b),
            "{engine}[{i}] dispatch={:?}: price({LEG_B}) = {} is outside leg B's price band",
            l.dispatch,
            l.price_b
        );
    }
}

// ---------------------------------------------------------------------------------------------
// the two runs
// ---------------------------------------------------------------------------------------------

fn run_backtest() -> Vec<Look> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = ReadProbe { looks: Arc::clone(&looks), seeded: false };
    let params = StrategyEngineConfig { cash: 1_000_000.0, ..StrategyEngineConfig::default() };
    let mut engine = StrategyEngine::new(
        vec![(LEG_A.to_string(), series(LEG_A, 100.0)), (LEG_B.to_string(), series(LEG_B, 50.0))],
        probe,
        params,
    );
    engine.run();

    looks.lock().unwrap().clone()
}

/// The live stub client, filling each leg's market order at that leg's first close: a fill prices
/// its leg, so one mark for both legs would put `price(LEG_B)` in leg A's band.
struct LegMarkClient(TestExecutionClient<OrderSessions>);

impl ExecutionClient for LegMarkClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        r: &OrderRequest,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.0.mark = if r.symbol.as_str() == LEG_A { 100.0 } else { 50.0 };
        self.0.submit(r, sessions)
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.0.cancel(key, sessions, intent)
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.0.poll_events()
    }
}

fn run_live() -> Vec<Look> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = ReadProbe { looks: Arc::clone(&looks), seeded: false };

    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        LegMarkClient(TestExecutionClient::new(VENUE, 100.0)),
        VENUE,
        LEG_A,
    );
    engine.set_extra_symbols(vec![LEG_B.into()]);

    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            // THE DECLARATION — without it the mount never receives leg B's bars at all and the
            // per-symbol read tables are not built.
            symbols: vec![MountLeg::same_venue(LEG_B)],
            controller_id: None,
            underlying_symbol: None,
            venue: VENUE,
            symbol: LEG_A.into(),
            interval: INTERVAL.into(),
            strategy: Box::new(probe).into(),
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);

    let (a, b) = (series(LEG_A, 100.0), series(LEG_B, 50.0));
    for i in 0..STEPS {
        // The same per-step order the backtest fans out in: leg A then leg B.
        for (symbol_name, bars) in [(LEG_A, &a), (LEG_B, &b)] {
            handle
                .bar_sender()
                .close(BarUpdate {
                    venue: VENUE,
                    symbol: symbol_name.into(),
                    interval: vike_marketdata::interval::BarInterval::from_word(INTERVAL)
                        .expect("a bar interval"),
                    // Live bars arrive symbol-less; the runtime stamps the series symbol (#924).
                    bar: Bar { symbol: None, ..bars[i].clone() },
                    sides: None,
                    lane: vike_execution::SeriesLaneNo::NONE,
                })
                .unwrap();
        }
    }
    handle.shutdown_and_join();

    looks.lock().unwrap().clone()
}

// ---------------------------------------------------------------------------------------------
// the gates
// ---------------------------------------------------------------------------------------------

/// Both engines wake the strategy on the same series in the same order — the precondition that
/// makes every comparison below about the READS rather than about dispatch scheduling.
#[test]
fn both_engines_dispatch_the_same_series_in_the_same_order() {
    let bt: Vec<Option<String>> = run_backtest().iter().map(|l| l.dispatch.clone()).collect();
    let live: Vec<Option<String>> = run_live().iter().map(|l| l.dispatch.clone()).collect();
    assert_eq!(bt, live, "the two engines must fan the same bars out to the same hooks");
    assert!(
        bt.iter().any(|d| d.as_deref() == Some(LEG_B)),
        "leg B must dispatch at all, else every law below holds vacuously: {bt:?}"
    );
}

/// THE BACKTEST SIDE OF THE LAW — the reference. `OrderBrokerSimulator` indexes every read by symbol, so this
/// has always held; it is asserted so the law itself is proven non-vacuous before the live run is
/// judged against it.
#[test]
fn backtest_reads_are_symbol_addressed() {
    assert_reads_are_symbol_addressed(settled(&run_backtest()), "backtest");
}

/// **THE GATE.** The same probe, the same law, the live core.
///
/// FAILS ON THE PRE-FIX CODE: `declared_views` built the per-symbol tables from the mount's
/// DECLARED legs only, leaving the mount's OWN symbol absent from them. `LiveBrokerState::declared_read`
/// then missed on `position(LEG_A)` and fell through to the scalar — which is the DISPATCHING
/// series' position — so during a leg-B bar `position(BTCUSDT)` answered with leg B's position.
///
/// That is not hypothetical. The file `strategies/pairs/pairs_zscore.rs`'s `PairsZScore` runs `evaluate`
/// from whichever leg's bar completes the pair, and its `flatten` does `broker.position(&symbol)` for BOTH legs and
/// submits `p.abs()` at `closing_side(p)`. Reached from a leg-B dispatch it read leg B's signed
/// size for leg A and therefore closed leg A with the wrong QUANTITY and, whenever the two legs'
/// signs differ (which for a beta-weighted spread is the normal case), the wrong SIDE — silently,
/// and only when live.
#[test]
fn live_reads_are_symbol_addressed() {
    assert_reads_are_symbol_addressed(settled(&run_live()), "live");
}

/// **THE INVERSION.** This test used to be `live_bars_still_ignore_the_symbol_argument`, a
/// CHARACTERIZATION pinning `bars`' wrong answer so it was wrong on the record rather than by
/// accident: `LiveBroker::bars` discarded its `symbol` argument (it was spelled `_symbol`) and
/// returned the DISPATCHING series, so `bars(LEG_B)` on a leg-A bar handed back leg A's history and
/// a strategy computing a spread from it read one leg twice. The pin asserted
/// `last_b == last_a`. It now asserts the opposite, which is what makes this the regression proof —
/// exactly as `both_legs_route_to_their_own_symbols` was for the order half.
///
/// `LiveBrokerState::bar_views` is the per-symbol bar table that closed it, built by the same
/// `CoreThread::declared_views` pass — and off the same per-leg venue rule — that already answered
/// `position`/`price`. `OrderBroker::bars`' own licence ("single-symbol live brokers may ignore
/// `symbol`") is unaffected and still exercised: the table is EMPTY for an undeclared mount, which
/// is every mount `vike-tradehub-core` builds, and the argument is ignored there byte-identically.
///
/// ⚠ NOT an equality against the backtest, deliberately — see the module doc. The engines' cadences
/// differ (a backtest step is atomic; live, leg B's bar `i` has not arrived when leg A's dispatch
/// runs), so at this dispatch live sees leg B's PREVIOUS close and the backtest its current one.
/// The law both must satisfy is that the answer comes from leg B's own series, which the disjoint
/// price bands make unambiguous from one number.
#[test]
fn live_bars_are_symbol_addressed() {
    let looks = run_live();
    let leg_a_dispatch = looks
        .iter()
        .skip(SETTLED_FROM)
        .find(|l| l.dispatch.as_deref() == Some(LEG_A))
        .expect("a settled leg-A dispatch");

    assert!(
        (100.0..200.0).contains(&leg_a_dispatch.last_a),
        "leg A's own history is correct on its own dispatch: {leg_a_dispatch:?}"
    );
    assert!(
        (50.0..100.0).contains(&leg_a_dispatch.last_b),
        "`bars({LEG_B})` must be leg B's OWN series on a leg-A dispatch, not the dispatching one \
         — {} is outside leg B's price band ({leg_a_dispatch:?}). `OrderBrokerSimulator::bars` indexes by \
         symbol and always answered this correctly (see `backtest_bars_are_symbol_addressed`).",
        leg_a_dispatch.last_b
    );
}

/// The backtest half of the law above — the behaviour the live path had to reach, and the proof it
/// is not vacuous (`OrderBrokerSimulator` has always indexed `bars` by symbol).
#[test]
fn backtest_bars_are_symbol_addressed() {
    let looks = run_backtest();
    let l = looks
        .iter()
        .skip(SETTLED_FROM)
        .find(|l| l.dispatch.as_deref() == Some(LEG_A))
        .expect("a settled leg-A dispatch");
    assert!((100.0..200.0).contains(&l.last_a), "bars({LEG_A}) is leg A's series: {l:?}");
    assert!(
        (50.0..100.0).contains(&l.last_b),
        "bars({LEG_B}) is leg B's OWN series even on a leg-A dispatch: {l:?}"
    );
}
