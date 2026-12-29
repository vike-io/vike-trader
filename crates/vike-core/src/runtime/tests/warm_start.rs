//! **A live mount starts WARM** (decision 0195's items 8 to 11, the owner's MOM-5 «yes» of 2026-12-29), white-box over
//! the runtime mount door (`CoreThread::add_mounts_hot`) and the real `dispatch` path: the closed bars its own series
//! holds when it first starts (or the first seed after that start) are stepped through its bar hook before its first
//! live hook, as a history run over the same bars steps them; every order a warm bar places is heard `Denied`
//! `warming-up` and reaches no book; each warm bar reads its inputs as of its own close and hands a strategy that hears
//! bar steps its step; a seed after the first live bar steps nothing; a mount holding a resting order, and a sandboxed
//! one that hears bar steps, start cold, said once; a history run never warms.

use std::ops::Range;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use tracing_test::traced_test;
use vike_execution::testing::RecordingClient;
use vike_marketdata::test_support::bar_interval;
use vike_model::{
    OrderBroker, OrderPlacement, OrderStrategyId, RefusalOrderDenial, SymbolId, Venue,
};
use vike_order_sessions::OrderSessions;
use vike_paper::ExecutionClientPaper;

use super::*;
use crate::history::CoreStepper;
use crate::runtime::test_support::{core_of, sim_engine_with};

const H: i64 = 3_600_000;
/// An hour's open, the first bar's.
const T0: i64 = 472_222 * H;
const BTC: &str = "BTCUSDT";

/// What a [`Probe`] heard, in order.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Heard {
    Start,
    Status,
    /// A bar: its open, the index and the length of the history it was lent, `now()`, its EMA(3) (bits; `None`
    /// before the EMA's seed) and the id of the order it placed, if it placed one.
    Bar {
        open: i64,
        index: usize,
        bars: usize,
        now: i64,
        ema: Option<u64>,
        placed: Option<OrderStrategyId>,
    },
    Tick,
    Denied(Option<OrderStrategyId>, RefusalOrderDenial),
}

/// What a [`Probe`] places on a bar.
#[derive(Clone, Copy)]
enum Places {
    Nothing,
    /// A market buy when the close crosses above its EMA(3).
    OnCross,
    /// A buy limit at 1, which never fills, on every bar.
    EveryBar,
}

/// Records what it hears; keeps an EMA(3) of the closes (an SMA of the first three its seed, then `α = 0.5`): state in
/// its fields, which only the bars it lived can fill.
struct Probe {
    heard: Arc<Mutex<Vec<Heard>>>,
    places: Places,
    /// A buy limit at 1 on its first tick, which rests.
    rests_on_tick: bool,
    /// How many times a heard `Denied` places the order again.
    again: usize,
    seed: Vec<f64>,
    ema: Option<f64>,
    last: Option<(f64, f64)>,
}

impl Probe {
    fn new(places: Places) -> (Self, Arc<Mutex<Vec<Heard>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let probe = Probe {
            heard: Arc::clone(&heard),
            places,
            rests_on_tick: false,
            again: 0,
            seed: Vec::new(),
            ema: None,
            last: None,
        };
        (probe, heard)
    }

    fn hear(&self, heard: Heard) {
        self.heard.lock().expect("heard").push(heard);
    }
}

/// A buy limit at 1, which never fills.
fn limit(b: &mut LiveBroker) -> OrderStrategyId {
    b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Limit { price: 1.0 }, false)
}

impl Strategy<LiveBroker<'_>> for Probe {
    fn on_start(&mut self, _b: &mut LiveBroker) {
        self.hear(Heard::Start);
    }
    fn on_trading_status(&mut self, _b: &mut LiveBroker, _status: &vike_model::TradingStatus) {
        self.hear(Heard::Status);
    }
    fn on_tick_quote(&mut self, b: &mut LiveBroker, _q: &vike_marketdata::TickQuote) {
        if std::mem::take(&mut self.rests_on_tick) {
            limit(b);
        }
        self.hear(Heard::Tick);
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let close = bar.close;
        self.ema = match self.ema {
            Some(ema) => Some(ema + 0.5 * (close - ema)),
            None => {
                self.seed.push(close);
                (self.seed.len() == 3).then(|| self.seed.iter().sum::<f64>() / 3.0)
            }
        };
        let crossed =
            matches!((self.last, self.ema), (Some((c, e)), Some(ema)) if c <= e && close > ema);
        self.last = self.ema.map(|ema| (close, ema));
        let placed = match self.places {
            Places::Nothing => None,
            Places::OnCross if crossed => {
                Some(b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false))
            }
            Places::OnCross => None,
            Places::EveryBar => Some(limit(b)),
        };
        let (index, bars, now) = (b.index(), b.bars(SymbolId::OWN).len(), b.now());
        let ema = self.ema.map(f64::to_bits);
        self.hear(Heard::Bar { open: bar.timestamp, index, bars, now, ema, placed });
    }
    fn on_order_event(&mut self, b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, .. } = event.kind {
            self.hear(Heard::Denied(event.order_strategy_id, denial));
            if self.again > 0 {
                self.again -= 1;
                limit(b);
            }
        }
    }
}

/// A stated `paper` book of `sim` BTCUSDT, no costs.
fn paper() -> Engine<ExecutionClientPaper> {
    let mut engine = sim_engine_with(ExecutionClientPaper::new(Venue::Sim, BTC, 0.0, 0.0, 0.0));
    engine.set_tier(vike_model::AccountTier::Paper);
    engine
}

/// `probe` mounted on `sim` BTCUSDT 1h, its strategy handed through `gate` first (a sandboxed mount's mint gate).
fn mount_of(probe: impl for<'a> Strategy<LiveBroker<'a>> + Send + 'static, gated: bool) -> Mount {
    let mut mount = crate::testkit::mount_of(Venue::Sim, BTC, "1h", Box::new(probe));
    mount.controller_id = Some("warm".into());
    if gated {
        mount.strategy.gate_with(Arc::new(crate::MintGate::new()));
    }
    mount
}

/// A live core over `engine` with no boot mount, `mount` mounted through the runtime door (`add_mounts_hot`), and a
/// clock the test moves.
fn live<C: ExecutionClient<Sessions = OrderSessions>>(
    engine: Engine<C>,
    mount: Mount,
) -> (CoreThread<C>, Arc<AtomicI64>) {
    live_with(engine, mount, None)
}

/// [`live`], the mount's inputs read through `input_opener`.
fn live_with<C: ExecutionClient<Sessions = OrderSessions>>(
    engine: Engine<C>,
    mount: Mount,
    input_opener: Option<crate::InputOpener>,
) -> (CoreThread<C>, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(T0));
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        input_opener,
        ..CoreConfig::default()
    };
    let mut core = core_of(engine, Vec::new(), config);
    core.add_mounts_hot(Box::new(vec![mount]));
    (core, now)
}

/// `msg` at the core clock `at`, then the boundary, as a live core's drain loop takes one message.
fn at<C: ExecutionClient>(core: &mut CoreThread<C>, now: &AtomicI64, at: i64, msg: Ingest) {
    now.store(at, Ordering::Relaxed);
    core.dispatch(msg);
    core.boundary();
}

/// The 1h bar opened `k` hours after `T0`, flat at `close`, naming no symbol (as a venue's bar comes).
fn bar(k: i64, close: f64) -> Bar {
    Bar::ohlcv(T0 + k * H, close, close, close, close, 1.0)
}

/// The closes [`a_seeded_mount_steps_its_seed_and_trades_on_its_first_live_bar_as_a_history_run_does`] steps: ten
/// falling from 100 (each under its EMA), then 120, which crosses above it.
fn close_of(k: i64) -> f64 {
    if k < 10 { 100.0 - k as f64 } else { 120.0 }
}

/// The series' seed of the bars opened at hours `hours`, as the datahub seeds a subscribed key.
fn seed(hours: Range<i64>, close: impl Fn(i64) -> f64) -> Ingest {
    Ingest::BarSeed(Box::new(BarSeed {
        venue: Venue::Sim,
        symbol: BTC.into(),
        interval: bar_interval("1h"),
        bars: hours.map(|k| bar(k, close(k))).collect(),
    }))
}

/// Hour `k`'s live bar, at its close.
fn live_bar<C: ExecutionClient>(core: &mut CoreThread<C>, now: &AtomicI64, k: i64, close: f64) {
    let msg = Ingest::BarClose(BarUpdate {
        venue: Venue::Sim,
        symbol: BTC.into(),
        interval: bar_interval("1h"),
        bar: bar(k, close),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    });
    at(core, now, T0 + (k + 1) * H, msg);
}

/// One quote of `sim` BTCUSDT at `at`, through the tick lane.
fn quote<C: ExecutionClient>(core: &mut CoreThread<C>, now: &AtomicI64, at: i64) {
    now.store(at, Ordering::Relaxed);
    core.hot.engine.now_ms = at;
    let q = vike_marketdata::TickQuote {
        timestamp: at,
        local_timestamp: at,
        bid: 99.9,
        ask: 100.1,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: BTC.into(),
    };
    core.drive_strategy_tick_named("sim", BTC, 99.9, 100.1, at, |s, b| s.on_tick_quote(b, &q));
}

/// The bars of `heard`, and nothing else.
fn bars(heard: &Mutex<Vec<Heard>>) -> Vec<Heard> {
    let heard = heard.lock().expect("heard");
    heard.iter().copied().filter(|h| matches!(h, Heard::Bar { .. })).collect()
}

/// `heard` in words: a bar by its index, every other hook by its name.
fn words(heard: &Mutex<Vec<Heard>>) -> Vec<String> {
    let heard = heard.lock().expect("heard");
    (heard.iter())
        .map(|h| match h {
            Heard::Bar { index, .. } => format!("bar {index}"),
            other => format!("{other:?}"),
        })
        .collect()
}

/// **The owner's case**: a strategy whose state lives in its fields (an EMA(3) and the last cross test) mounted on a
/// key whose seed holds ten bars, then one live bar that crosses. The live core steps the ten seed bars warm and the
/// live bar after them, each lent what a history run over the same eleven bars lends it (its open, its index from the
/// series' first bar, the history up to it, `now()`), with the same EMA, and so buys on the live bar where the run
/// buys. Before the warm start the strategy met the live bar with one close and bought nothing.
#[test]
#[traced_test]
fn a_seeded_mount_steps_its_seed_and_trades_on_its_first_live_bar_as_a_history_run_does() {
    let (probe, live_heard) = Probe::new(Places::OnCross);
    let (mut core, now) = live(paper(), mount_of(probe, false));
    at(&mut core, &now, T0 + 10 * H, seed(0..10, close_of));
    live_bar(&mut core, &now, 10, close_of(10));
    let (probe, run_heard) = Probe::new(Places::OnCross);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(Venue::Sim, BTC, "1h", Box::new(probe))),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(paper(), Vec::new(), config, T0);
    let key = vike_model::SeriesKey::from_words("sim", BTC, "1h").expect("a roster venue");
    let id = stepper.series(key, Arc::new((0..11).map(|k| bar(k, close_of(k))).collect()));
    stepper.run(&[id]);
    assert_eq!(stepper.fault(), None);
    let (live, run) = (bars(&live_heard), bars(&run_heard));
    assert_eq!(run.len(), 11, "the run steps every bar");
    assert!(
        matches!(run.last(), Some(Heard::Bar { placed: Some(_), .. })),
        "premise: the run buys on the eleventh bar: {run:?}"
    );
    assert_eq!(live, run, "the live mount lived the seed as the run did, and buys where it buys");
    assert!(logs_contain("WARM START"), "one line says what was stepped");
    assert!(logs_contain("bars=10"));
}

/// **No order leaves a warm bar**: a mount started by its first tick, then seeded with five bars, places a limit on
/// each warm bar; each is heard `Denied` `warming-up` under the id its verb returned, none reaches the venue client,
/// and the operator's list of refused orders holds none. Its first LIVE bar's order is sent, under the next id: the
/// warm ids are spent (decision 0313).
#[test]
#[traced_test]
fn a_warm_bar_order_is_heard_denied_warming_up_and_never_reaches_the_book() {
    let (probe, heard) = Probe::new(Places::EveryBar);
    let (mut core, now) =
        live(sim_engine_with(RecordingClient::<OrderSessions>::default()), mount_of(probe, false));
    quote(&mut core, &now, T0 + 5 * H - 10);
    at(&mut core, &now, T0 + 5 * H, seed(0..5, |_| 100.0));
    let id = |n| OrderStrategyId::new(n).expect("an id");
    let denied: Vec<Heard> =
        (1..=5).map(|n| Heard::Denied(Some(id(n)), RefusalOrderDenial::WarmingUp)).collect();
    let heard_denied: Vec<Heard> = (heard.lock().expect("heard").iter().copied())
        .filter(|h| matches!(h, Heard::Denied(..)))
        .collect();
    assert_eq!(heard_denied, denied, "each warm bar's order heard refused under its own id");
    assert_eq!(bars(&heard).len(), 5, "five warm bars");
    assert!(core.hot.engine.client.submissions.is_empty(), "no warm order reached the venue");
    assert!(core.hot.engine.registry.is_empty(), "nor the book");
    assert!(
        core.cold.denied_orders.as_deref().unwrap_or_default().is_empty(),
        "nor the operator's list"
    );
    assert!(logs_contain("refused=5"));
    live_bar(&mut core, &now, 5, 100.0);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the live bar's order is sent");
    let live_id = match bars(&heard).last() {
        Some(Heard::Bar { placed, .. }) => *placed,
        _ => None,
    };
    assert_eq!(live_id, Some(id(6)), "placed under the id after the spent ones");
}

/// **A denial that places again is refused again, three rounds deep**: each `Denied` of a warm bar's order places one
/// more; the first three are heard refused, the fourth is dropped unheard with one WARN, and none is sent.
#[test]
#[traced_test]
fn a_denial_that_places_again_is_refused_again_and_dropped_past_the_last_round() {
    let (mut probe, heard) = Probe::new(Places::EveryBar);
    probe.again = 3;
    let (mut core, now) =
        live(sim_engine_with(RecordingClient::<OrderSessions>::default()), mount_of(probe, false));
    quote(&mut core, &now, T0 + H - 10);
    at(&mut core, &now, T0 + H, seed(0..1, |_| 100.0));
    let ids: Vec<Option<u64>> = (heard.lock().expect("heard").iter())
        .filter_map(|h| match h {
            Heard::Denied(id, _) => Some(id.map(OrderStrategyId::get)),
            _ => None,
        })
        .collect();
    // `WARM_DENIAL_ROUNDS`: three rounds heard
    assert_eq!(ids, [Some(1), Some(2), Some(3)], "three rounds heard");
    assert!(core.hot.engine.client.submissions.is_empty(), "none sent");
    assert!(logs_contain("dropped=1"), "the fourth dropped, said once");
}

/// **Once**: a seed that comes after the mount's first live bar steps nothing (a datahub restart's re-seed): a mount
/// seeded with three bars lives them warm and then its live bar (four hooks), and a re-seed adds none; a mount started
/// by a tick whose first live bar comes with no seed lives that bar alone, and a later seed adds none.
#[test]
fn a_seed_after_the_first_live_bar_steps_nothing() {
    let (probe, heard) = Probe::new(Places::Nothing);
    let (mut core, now) = live(paper(), mount_of(probe, false));
    at(&mut core, &now, T0 + 3 * H, seed(0..3, |_| 100.0));
    live_bar(&mut core, &now, 3, 100.0);
    assert_eq!(bars(&heard).len(), 4, "the seed's three bars warm, then the live bar");
    at(&mut core, &now, T0 + 5 * H, seed(0..5, |_| 100.0));
    assert_eq!(bars(&heard).len(), 4, "a re-seed after the first live bar steps nothing");

    let (probe, heard) = Probe::new(Places::Nothing);
    let (mut core, now) = live(paper(), mount_of(probe, false));
    quote(&mut core, &now, T0 + H - 10);
    live_bar(&mut core, &now, 0, 100.0);
    assert_eq!(bars(&heard).len(), 1, "its live bar, with nothing before it to warm on");
    at(&mut core, &now, T0 + 5 * H, seed(0..5, |_| 100.0));
    assert_eq!(bars(&heard).len(), 1, "a seed after it steps nothing");
}

/// **A mount holding a resting order starts cold, said once** (decision 0195's item 11): a warm bar's cancel or move of
/// that REAL order could not be refused in a way the strategy hears. A mount whose first tick rested a limit is seeded:
/// no warm bar, one `WARM START skipped` line naming why; its live bar is stepped as today.
#[test]
#[traced_test]
fn a_mount_holding_a_resting_order_is_not_warmed_and_says_so() {
    let (mut probe, heard) = Probe::new(Places::Nothing);
    probe.rests_on_tick = true;
    let (mut core, now) =
        live(sim_engine_with(RecordingClient::<OrderSessions>::default()), mount_of(probe, false));
    quote(&mut core, &now, T0 + 5 * H - 10);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "premise: its limit rests");
    at(&mut core, &now, T0 + 5 * H, seed(0..5, |_| 100.0));
    assert!(bars(&heard).is_empty(), "no warm bar");
    assert!(logs_contain("WARM START skipped"), "said once");
    assert!(logs_contain("resting-order"), "and why");
    live_bar(&mut core, &now, 5, 100.0);
    assert_eq!(bars(&heard).len(), 1, "its live bar is stepped as today");
}

/// **A mount whose strategy carries a mint gate (a sandboxed proxy's) warms as any other**: its child refuses what a
/// warm bar places itself (`vike_tradehub_core`'s `serve`, `Hook::BarWarm`), so the core steps its seed, then its
/// live bar, and says no skip.
#[test]
#[traced_test]
fn a_gated_mount_is_warmed_as_any_other() {
    let (probe, heard) = Probe::new(Places::Nothing);
    let (mut core, now) = live(paper(), mount_of(probe, true));
    at(&mut core, &now, T0 + 5 * H, seed(0..5, |_| 100.0));
    live_bar(&mut core, &now, 5, 100.0);
    let indices: Vec<usize> = (bars(&heard).iter())
        .filter_map(|h| match h {
            Heard::Bar { index, .. } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(indices, [0, 1, 2, 3, 4, 5], "its seed warm, then its live bar");
    assert!(logs_contain("bars=5"));
    assert!(!logs_contain("WARM START skipped"));
}

/// **A history run never warms**: nothing sets its wait (`CoreStepper` is no live door), so each bar is stepped once, in
/// order, and no `WARM START` line is said.
#[test]
#[traced_test]
fn a_history_run_never_warms() {
    let (probe, heard) = Probe::new(Places::EveryBar);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(Venue::Sim, BTC, "1h", Box::new(probe))),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(paper(), Vec::new(), config, T0);
    let key = vike_model::SeriesKey::from_words("sim", BTC, "1h").expect("a roster venue");
    let id = stepper.series(key, Arc::new((0..5).map(|k| bar(k, 100.0)).collect()));
    stepper.run(&[id]);
    assert_eq!(stepper.fault(), None);
    let indices: Vec<usize> = (bars(&heard).iter())
        .filter_map(|h| match h {
            Heard::Bar { index, .. } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(indices, [0, 1, 2, 3, 4], "each bar once");
    assert!(!words(&heard).iter().any(|w| w.starts_with("Denied")), "no order refused warming up");
    assert!(!logs_contain("WARM START"));
}

/// **Start, status, the warm bars, then the hook that started it** (decision 0305's order, the warm bars between): a
/// mount seeded with three bars before it started is started by its first tick.
#[test]
fn start_then_status_then_warm_bars_then_the_live_hook() {
    let (probe, heard) = Probe::new(Places::Nothing);
    let (mut core, now) =
        live(sim_engine_with(RecordingClient::<OrderSessions>::default()), mount_of(probe, false));
    at(&mut core, &now, T0 + 3 * H, seed(0..3, |_| 100.0));
    quote(&mut core, &now, T0 + 3 * H + 10);
    assert_eq!(words(&heard), ["Start", "Status", "bar 0", "bar 1", "bar 2", "Tick"]);
}

/// Says what it hears in words: each bar by its hour (and, when it `reads`, the close of its `4h` input's newest bar
/// closed at the decision), each bar step by its hour, `now()`'s hour and the id of the limit it places there (when it
/// hears `steps`), and each `Denied`.
struct Extras {
    heard: Arc<Mutex<Vec<String>>>,
    reads: bool,
    steps: bool,
}

impl Extras {
    fn new(reads: bool, steps: bool) -> (Self, Arc<Mutex<Vec<String>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        (Extras { heard: Arc::clone(&heard), reads, steps }, heard)
    }

    fn hear(&self, heard: String) {
        self.heard.lock().expect("heard").push(heard);
    }
}

impl Strategy<LiveBroker<'_>> for Extras {
    fn inputs(&self) -> Vec<String> {
        if self.reads { vec!["4h".into()] } else { Vec::new() }
    }
    fn hears_bar_steps(&self) -> bool {
        self.steps
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let k = (bar.timestamp - T0) / H;
        if self.reads {
            let read = b.input(vike_model::InputId::nth(0)).map(|x| x.close);
            self.hear(format!("bar {k} read {read:?}"));
        } else {
            self.hear(format!("bar {k}"));
        }
    }
    fn on_bar_step(&mut self, b: &mut LiveBroker, step: &vike_model::BarStep<'_>) {
        let id = limit(b);
        let (k, now) = ((step.timestamp - T0) / H, (b.now() - T0) / H);
        self.hear(format!("step {k} at {now}h placed {}", id.get()));
    }
    fn on_order_event(&mut self, _b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, .. } = event.kind {
            let id = event.order_strategy_id.map_or(0, OrderStrategyId::get);
            self.hear(format!("denied {id} {denial:?}"));
        }
    }
}

/// The `4h` input of `sim` BTCUSDT as the store holds it: three bars, opened 2h before `T0` and 4h apart, so closing
/// 2h, 6h and 10h after it, at closes 1, 2 and 3.
fn four_hour_input() -> crate::InputOpener {
    Box::new(|name: &str, _: &str, _: &str, _: &str| {
        if name != "4h" {
            return Err(format!("no series {name}"));
        }
        let bar = |k: i64| {
            let close = (k + 1) as f64;
            Bar::ohlcv(T0 - 2 * H + k * 4 * H, close, close, close, close, 1.0)
        };
        Ok(crate::InputRead {
            key: vike_model::SeriesKey::from_words("sim", BTC, "4h").expect("a series key"),
            interval_ms: 4 * H,
            bars: (0..3).map(bar).collect(),
            calendar: None,
            streamed: false,
            perp_metrics: None,
        })
    })
}

/// **A warm bar reads its inputs as of its own close** (decision 0271: no look-ahead): a 1h mount reading a 4h input is
/// seeded with eight bars. Warm bar `k` reads the input's newest bar closed by its own close (none before 2h, the first
/// until 6h, the second after), never the third, which closes at 10h and which the store already holds; its first live
/// bar reads as a live bar does.
#[test]
#[traced_test]
fn a_warm_bar_reads_its_input_as_of_its_own_close() {
    let (strategy, heard) = Extras::new(true, false);
    let (mut core, now) = live_with(paper(), mount_of(strategy, false), Some(four_hour_input()));
    at(&mut core, &now, T0 + 8 * H, seed(0..8, |_| 100.0));
    live_bar(&mut core, &now, 8, 100.0);
    let read = |k: i64| match k {
        0 => "None",
        1..=4 => "Some(1.0)",
        _ => "Some(2.0)",
    };
    let want: Vec<String> = (0..=8).map(|k| format!("bar {k} read {}", read(k))).collect();
    assert_eq!(*heard.lock().expect("heard"), want, "eight warm bars, then the live one");
    assert!(!logs_contain("WARM START skipped"));
}

/// **A strategy that hears bar steps hears each warm bar's step**, after its bar, at its close, and each order the step
/// places is heard `Denied` `warming-up`, none sent; its first live bar's step is sent, under the id after the spent
/// ones.
#[test]
#[traced_test]
fn a_bar_step_hearer_hears_each_warm_step_and_its_orders_are_refused() {
    let (strategy, heard) = Extras::new(false, true);
    let (mut core, now) = live(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        mount_of(strategy, false),
    );
    quote(&mut core, &now, T0 + 3 * H - 10);
    at(&mut core, &now, T0 + 3 * H, seed(0..3, |_| 100.0));
    assert!(core.hot.engine.client.submissions.is_empty(), "no warm order sent");
    live_bar(&mut core, &now, 3, 100.0);
    let mut want: Vec<String> = (0..3)
        .flat_map(|k| {
            let id = k + 1;
            [
                format!("bar {k}"),
                format!("step {k} at {id}h placed {id}"),
                format!("denied {id} WarmingUp"),
            ]
        })
        .collect();
    want.extend(["bar 3".to_string(), "step 3 at 4h placed 4".to_string()]);
    assert_eq!(*heard.lock().expect("heard"), want);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the live step's order is sent");
    assert!(logs_contain("refused=3"));
}

/// **A sandboxed mount that hears bar steps starts cold, said once**: its child's bar step has no warm twin on the pipe
/// (`vike_tradehub_core`'s `Hook::BarStep` is a live one), so the core warms none of its bars.
#[test]
#[traced_test]
fn a_gated_mount_that_hears_bar_steps_is_not_warmed_and_says_so() {
    let (strategy, heard) = Extras::new(false, true);
    let (mut core, now) = live(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        mount_of(strategy, true),
    );
    quote(&mut core, &now, T0 + 3 * H - 10);
    at(&mut core, &now, T0 + 3 * H, seed(0..3, |_| 100.0));
    assert!(heard.lock().expect("heard").is_empty(), "no warm bar");
    assert!(logs_contain("WARM START skipped"));
    assert!(logs_contain("bar-steps"));
}
