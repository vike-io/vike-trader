//! HELD STEPS (decision 0307 as amended 2026-12-13, `crate::runtime::moment`'s "A strategy's set"), white-box over the
//! real `dispatch` path and its boundary: a strategy decides only with the newest bar of every series it decides on.
//! A mount with a leg on another venue decides once, after the leg's bar, on both closes, whatever the delay; past the
//! moment timeout it says `STRATEGY WAITING` once, then `STRATEGY RESUMED` when it steps; a dead leg moves its hold
//! close by close while the account's checks run on the mount venue's moments, its opening orders refused from any lane and a
//! reduce passed, and unmounting drops the hold. Twenty symbols of one venue with one five seconds late: the moment
//! goes at its timeout for the other mount, the portfolio steps once the late bar comes. A streamed input late past the
//! timeout holds the step; a lane input never does. A leg whose market is closed (an FX weekend) holds nothing. A core
//! that starts again holds nothing, and its next complete close steps. A dead leg's bars fill completes the set: one
//! step, at the newest close.

use super::*;
use std::sync::Mutex as TestMutex;
use std::sync::atomic::AtomicI64;

use vike_execution::Account;
use vike_marketdata::TickQuote;
use vike_model::{InputId, RiskLimits, SymbolId, Venue};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;

use crate::runtime::test_support::{MOMENT_TIMEOUT_NOTES, core_of, param, said_note, said_notes};
use vike_marketdata::test_support::bar_interval;

const H: i64 = 3_600_000;
/// An hour's open, the first bar's.
const T0: i64 = 472_222 * H;
const BTC: &str = "BTCUSDT";
const ETH: &str = "ETHUSDT";
/// The moment timeout every core here keeps (`CoreConfig::moment_timeout_ms`'s default).
const ROW: i64 = crate::MOMENT_TIMEOUT_DEFAULT_MS;

/// What each step read: the bar's symbol, its open, and its leg's last bar (open, close).
type Log = Arc<TestMutex<Vec<Step>>>;

/// One step [`Log`] holds.
type Step = (String, i64, Option<(i64, f64)>);

/// What a [`Spread`] does beside logging: buy 1 at market on the bar opened at `buy_at`; on its first fill, place each
/// `(side, qty)` of `on_fill`; and keep the word of every denial it hears.
#[derive(Default)]
struct Script {
    buy_at: Option<i64>,
    on_fill: Vec<(i32, f64)>,
    denied: Vec<String>,
}

/// Logs every bar it steps on with its leg's last bar (place 1 of its universe), and acts on its [`Script`].
struct Spread {
    log: Log,
    script: Arc<TestMutex<Script>>,
}

impl Strategy<LiveBroker<'_>> for Spread {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let leg = b.bars(SymbolId::from_index(1)).last().map(|l| (l.timestamp, l.close));
        let symbol = bar.symbol.map_or(String::new(), |s| s.as_str().to_string());
        self.log.lock().unwrap().push((symbol, bar.timestamp, leg));
        if self.script.lock().unwrap().buy_at == Some(bar.timestamp) {
            b.place(SymbolId::OWN, "", 1, 1.0, vike_model::OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, b: &mut LiveBroker, _fill: &vike_model::Fill) {
        let orders = std::mem::take(&mut self.script.lock().unwrap().on_fill);
        for (side, qty) in orders {
            b.place(SymbolId::OWN, "", side, qty, vike_model::OrderPlacement::Market, false);
        }
    }
    fn on_order_event(&mut self, _b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, .. } = &event.kind {
            self.script.lock().unwrap().denied.push(denial.to_string());
        }
    }
}

type Paper = CoreThread<ExecutionClientPaper>;

/// A stated `paper` engine of `venue` on `symbol`'s one book, no costs, its fills and events delivered (what
/// `spawn_core` arms for a core with a mount).
fn paper(venue: Venue, symbol: &str) -> Engine<ExecutionClientPaper> {
    let mut engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0),
        venue,
        symbol,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    engine.collect_applied_fills = true;
    engine
}

/// A core on binance (BTCUSDT) and bybit (ETHUSDT), one [`Spread`] mount on binance BTCUSDT 1h trading ETHUSDT on
/// bybit as a declared leg, its drawdown latch at `max_drawdown`, and a clock the test moves.
fn xv_rig(
    script: Script,
    max_drawdown: Option<f64>,
) -> (Paper, Log, Arc<TestMutex<Script>>, Arc<AtomicI64>) {
    let (log, script) = (Log::default(), Arc::new(TestMutex::new(script)));
    let now = Arc::new(AtomicI64::new(T0 + H));
    let strategy = Box::new(Spread { log: Arc::clone(&log), script: Arc::clone(&script) });
    let mut mount = crate::testkit::mount_of(Venue::Binance, BTC, "1h", strategy);
    mount.symbols = vec![MountLeg::at(ETH, Venue::Bybit)];
    mount.controller_id = Some("spread".into());
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        max_drawdown,
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let core =
        core_of(paper(Venue::Binance, BTC), vec![(10_000.0, paper(Venue::Bybit, ETH))], config);
    (core, log, script, now)
}

/// The 1h bar of `symbol` on `venue` opened `k` hours after `T0`, flat at `close`.
fn bar(venue: Venue, symbol: &str, k: i64, close: f64) -> Ingest {
    Ingest::BarClose(BarUpdate {
        venue,
        symbol: symbol.into(),
        interval: bar_interval("1h"),
        bar: Bar::ohlcv(T0 + k * H, close, close, close, close, 1.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    })
}

/// `msg` at the core clock `at`, then the boundary, as a live core's drain loop takes one message.
fn at<C: ExecutionClient>(core: &mut CoreThread<C>, now: &AtomicI64, at: i64, msg: Ingest) {
    now.store(at, Ordering::Relaxed);
    core.dispatch(msg);
    core.boundary();
}

/// The boundary alone at the core clock `at` (a waiting moment's or a held step's wake).
fn wake<C: ExecutionClient>(core: &mut CoreThread<C>, now: &AtomicI64, at: i64) {
    now.store(at, Ordering::Relaxed);
    core.boundary();
}

/// The steps the log holds at the bar opened at hour `k`.
fn steps_at(log: &Log, k: i64) -> Vec<Step> {
    log.lock().unwrap().iter().filter(|r| r.1 == T0 + k * H).cloned().collect()
}

/// Hour `k` of both venues, binance first, bybit `delay` ms later: BTCUSDT closes at `100 + k`, ETHUSDT at `1000 + k`.
fn hour(core: &mut Paper, now: &AtomicI64, k: i64, delay: i64) {
    let close = T0 + (k + 1) * H;
    at(core, now, close, bar(Venue::Binance, BTC, k, 100.0 + k as f64));
    at(core, now, close + delay, bar(Venue::Bybit, ETH, k, 1000.0 + k as f64));
}

/// One market quote of BTCUSDT on binance at `ts`, `bid`/`bid + 1`.
fn btc_quote(core: &mut Paper, now: &AtomicI64, ts: i64, bid: f64) {
    let quote = TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid,
        ask: bid + 1.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Default::default(),
    };
    at(
        core,
        now,
        ts,
        Ingest::Quote(QuoteUpdate {
            venue: Venue::Binance,
            symbol: BTC.into(),
            quote,
            lane: vike_execution::TickLaneNo::NONE,
        }),
    );
}

/// **A cross-venue strategy decides once, on both closes, whatever the delay** (the spec's binance-with-bybit
/// example): binance's bar of hour 0 comes, bybit's 2 s later. Nothing steps on binance's bar alone; after bybit's,
/// ONE `on_bar` reads both hour-0 closes, and its market order fills at the quote standing when it decided (the
/// binance quote between the two bars), not at a bar's price. Nothing is said: the hold never outlived the timeout.
#[test]
fn a_cross_venue_strategy_decides_once_on_both_closes_within_any_delay() {
    let script = Script { buy_at: Some(T0), ..Script::default() };
    let (mut core, log, _script, now) = xv_rig(script, None);
    let close = T0 + H;
    at(&mut core, &now, close, bar(Venue::Binance, BTC, 0, 100.0));
    assert!(log.lock().unwrap().is_empty(), "no decision on binance's close alone");
    assert_eq!(core.cold.held_steps.len(), 1, "the step is held for bybit's bar");
    btc_quote(&mut core, &now, close + 1_500, 150.0);
    at(&mut core, &now, close + ROW, bar(Venue::Bybit, ETH, 0, 1000.0));
    assert_eq!(
        *log.lock().unwrap(),
        [(BTC.to_string(), T0, Some((T0, 1000.0)))],
        "one decision, reading bybit's hour-0 close"
    );
    assert!(core.cold.held_steps.is_empty());
    let both = vike_model::events::PositionSide::Both;
    let held = core.hot.engine.position_and_average_of_key(BTC.into(), both);
    assert_eq!(held, (1.0, 151.0), "filled at the standing ask, the price when it decided");
    let lines = [NoteCoreDataId::StepAwaiting.word(), NoteCoreDataId::StepResumed.word()];
    assert!(said_notes(&core, &lines).is_empty(), "a hold within the timeout says nothing");
}

/// **Past the timeout the strategy waits, says so once, and decides once on both closes**: bybit's bar of hour 1 comes
/// 30 s after binance's. No `on_bar` before it (the hour-0 leg view never reaches a decision at hour 1); `STRATEGY
/// WAITING` is said once, at the timeout, and not again; bybit's bar steps the strategy once on both hour-1 closes,
/// then `STRATEGY RESUMED` names the wait. Binance's moment expected no bybit series, so it wrote no timeout.
#[test]
fn beyond_the_timeout_it_waits_says_so_once_and_decides_once_on_both_closes() {
    let (mut core, log, _script, now) = xv_rig(Script::default(), None);
    hour(&mut core, &now, 0, 10);
    let close = T0 + 2 * H;
    at(&mut core, &now, close, bar(Venue::Binance, BTC, 1, 101.0));
    wake(&mut core, &now, close + ROW - 1);
    assert!(
        said_note(&core, NoteCoreDataId::StepAwaiting.word()).is_empty(),
        "not a millisecond before"
    );
    wake(&mut core, &now, close + ROW);
    wake(&mut core, &now, close + 10_000);
    let waiting = said_note(&core, NoteCoreDataId::StepAwaiting.word());
    assert_eq!(waiting.len(), 1, "said once a stretch");
    assert_eq!(param(&waiting[0], "mount"), "spread");
    assert_eq!(param(&waiting[0], "close"), close.to_string());
    assert!(steps_at(&log, 1).is_empty(), "no decision on binance's hour 1 with bybit's hour 0");
    // the in-process fact a reader decides on (`CoreSnapshot::strategies_waiting`): the mount and its wait's start
    core.publish_guarded();
    let waiting = core.cold.snapshot.load_full().strategies_waiting.clone();
    assert_eq!(waiting, [(MountId::new("spread"), close)], "published while it waits");
    at(&mut core, &now, close + 30_000, bar(Venue::Bybit, ETH, 1, 1001.0));
    core.publish_guarded();
    assert!(
        core.cold.snapshot.load_full().strategies_waiting.is_empty(),
        "and gone once it stepped"
    );
    assert_eq!(steps_at(&log, 1), [(BTC.to_string(), T0 + H, Some((T0 + H, 1001.0)))]);
    let resumed = NoteCoreData::StepResumed {
        mount: MountId::new("spread"),
        close,
        waited_ms: 30_000,
        skipped: 0,
    };
    assert_eq!(crate::runtime::test_support::said_times(&core, resumed.error_code()), 1);
    assert!(
        said_notes(&core, &MOMENT_TIMEOUT_NOTES).is_empty(),
        "binance's moment waited for nothing"
    );
}

/// **A dead leg**: bybit stops after hour 0. The hold moves to every later binance close, an older one skipped
/// (hours 1 to 3: two skipped), said once; the account's checks run on binance's moments meanwhile (the drawdown latch
/// trips on hour 2's crash); the buy placed at hour 0 fills at hour 1's open while the step is held, and from its
/// `on_fill` an opening buy is refused by name (the input hold's lane) while a covered reduce passes; unmounting the
/// strategy drops the hold.
#[test]
fn a_dead_leg_moves_the_hold_while_safety_runs_and_unmount_drops_it() {
    let script =
        Script { buy_at: Some(T0), on_fill: vec![(1, 1.0), (-1, 0.5)], ..Script::default() };
    let (mut core, log, script, now) = xv_rig(script, Some(0.001));
    hour(&mut core, &now, 0, 10);
    assert_eq!(steps_at(&log, 0).len(), 1);
    for (k, close) in [(1, 101.0), (2, 1.0), (3, 1.0)] {
        let at_close = T0 + (k + 1) * H;
        at(&mut core, &now, at_close, bar(Venue::Binance, BTC, k, close));
        wake(&mut core, &now, at_close + ROW);
    }
    assert_eq!(log.lock().unwrap().len(), 1, "no decision after bybit went silent");
    let [(slot, held)] = core.cold.held_steps[..] else { panic!("one held step") };
    assert_eq!(
        (slot, held.close, held.skipped),
        (0, T0 + 4 * H, 2),
        "the newest close, two skipped"
    );
    assert_eq!(
        said_note(&core, NoteCoreDataId::StepAwaiting.word()).len(),
        1,
        "one line a stretch"
    );
    assert_ne!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "the drawdown latch tripped while it waited"
    );
    assert_eq!(
        script.lock().unwrap().denied,
        ["input-stale"],
        "the opening buy refused, the reduce not"
    );
    let both = vike_model::events::PositionSide::Both;
    assert_eq!(
        core.hot.engine.position_and_average_of_key(BTC.into(), both).0,
        0.5,
        "the reduce filled"
    );
    at(
        &mut core,
        &now,
        T0 + 4 * H + ROW,
        Ingest::Command(Command::UnmountStrategy {
            controller_id: "spread".into(),
            position: vike_model::UnmountPosition::Keep,
        }),
    );
    assert!(core.cold.held_steps.is_empty(), "unmounting drops the hold");
    assert!(core.hot.mount_policy.iter().all(|p| !p.awaiting));
}

/// **A BARS FILL completes a held set** (MOM-6, decision 0307's 2026-12-13 amendment): bybit's feed drops after hour 0;
/// binance's hours 1 to 3 move the hold to hour 3's close, two closes skipped, said waiting. Bybit's fill of hours 1 to
/// 3 folds each as a late bar and its last completes the set: the strategy steps ONCE, at hour 3's close, reading
/// bybit's hour 3, and `STRATEGY RESUMED` counts the two skipped closes.
#[test]
fn a_fill_completes_a_held_set_and_steps_once_on_the_newest_close() {
    let (mut core, log, _script, now) = xv_rig(Script::default(), None);
    hour(&mut core, &now, 0, 10);
    for k in 1..=3 {
        let close = T0 + (k + 1) * H;
        at(&mut core, &now, close, bar(Venue::Binance, BTC, k, 100.0 + k as f64));
        wake(&mut core, &now, close + ROW);
    }
    assert_eq!(log.lock().unwrap().len(), 1, "no decision while bybit is down");
    let bars = (1..=3)
        .map(|k| {
            let close = 1000.0 + k as f64;
            Bar::ohlcv(T0 + k * H, close, close, close, close, 1.0)
        })
        .collect();
    let fill =
        BarSeed { venue: Venue::Bybit, symbol: ETH.into(), interval: bar_interval("1h"), bars };
    let back = T0 + 4 * H + 60_000;
    at(&mut core, &now, back, Ingest::BarFill(Box::new(fill)));
    assert_eq!(
        steps_at(&log, 3),
        [(BTC.to_string(), T0 + 3 * H, Some((T0 + 3 * H, 1003.0)))],
        "one step at the newest close, on bybit's hour 3"
    );
    assert_eq!(log.lock().unwrap().len(), 2, "no step at hours 1 and 2");
    assert!(core.cold.held_steps.is_empty());
    let resumed = NoteCoreData::StepResumed {
        mount: MountId::new("spread"),
        close: T0 + 4 * H,
        waited_ms: back - (T0 + 2 * H),
        skipped: 2,
    };
    assert_eq!(crate::runtime::test_support::said_times(&core, resumed.error_code()), 1);
}

/// What each portfolio step read: its bar's symbol, its open, and the open of the last bar of each of its 20 symbols.
type FolioLog = Arc<TestMutex<Vec<(String, i64, Vec<i64>)>>>;

/// A portfolio of `n` symbols: logs every bar with the last open of each symbol it decides on.
struct Folio(FolioLog, usize);

impl Strategy<LiveBroker<'_>> for Folio {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let lasts = (0..self.1)
            .map(|i| b.bars(SymbolId::from_index(i)).last().map_or(i64::MIN, |l| l.timestamp))
            .collect();
        let symbol = bar.symbol.map_or(String::new(), |s| s.as_str().to_string());
        self.0.lock().unwrap().push((symbol, bar.timestamp, lasts));
    }
}

/// **Twenty symbols of one venue, one five seconds late**: hour 1's bars come but S19's. At the timeout the moment
/// goes (said, journaled as ever) with 19 symbols and `X`: the mount on `X` decides, the portfolio is held (said
/// waiting). S19's late bar folds, and the portfolio steps once on every symbol's hour-1 close.
#[test]
fn twenty_symbols_one_late_hold_the_portfolio_and_step_the_other_mount() {
    let names: Vec<String> = (0..20).map(|i| format!("S{i}")).collect();
    let (folio, other) = (FolioLog::default(), FolioLog::default());
    let now = Arc::new(AtomicI64::new(T0 + H));
    let mut client = ExecutionClientPaperMulti::new();
    for name in names.iter().map(String::as_str).chain(["X"]) {
        client.add_book(ExecutionClientPaper::new(Venue::Sim, name, 0.0, 0.0, 0.0));
    }
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        "S0",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(
        names[1..].iter().map(String::as_str).chain(["X"]).map(Into::into).collect(),
    );
    engine.set_tier(vike_model::AccountTier::Paper);
    let mut portfolio =
        crate::testkit::mount_of(Venue::Sim, "S0", "1h", Box::new(Folio(Arc::clone(&folio), 20)));
    portfolio.symbols = names[1..].iter().map(MountLeg::same_venue).collect();
    portfolio.controller_id = Some("folio".into());
    let mut lone =
        crate::testkit::mount_of(Venue::Sim, "X", "1h", Box::new(Folio(Arc::clone(&other), 1)));
    lone.controller_id = Some("lone".into());
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(portfolio),
        extra_mounts: vec![lone],
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let mut core = core_of(engine, Vec::new(), config);
    let sim = |symbol: &str, k: i64| bar(Venue::Sim, symbol, k, 100.0 + k as f64);
    for name in names.iter().map(String::as_str).chain(["X"]) {
        at(&mut core, &now, T0 + H, sim(name, 0));
    }
    assert_eq!(
        folio.lock().unwrap().len(),
        20,
        "hour 0: every symbol in time, one step of 20 bars"
    );
    let close = T0 + 2 * H;
    for name in names[..19].iter().map(String::as_str).chain(["X"]) {
        at(&mut core, &now, close, sim(name, 1));
    }
    wake(&mut core, &now, close + ROW);
    let deadline = said_note(&core, NoteCoreDataId::MomentDeadline.word());
    assert_eq!(deadline.len(), 1, "the moment went at its timeout, said");
    let at_1 = |log: &FolioLog| log.lock().unwrap().iter().filter(|r| r.1 == T0 + H).count();
    assert_eq!((at_1(&folio), at_1(&other)), (0, 1), "the portfolio held, the other mount decided");
    assert_eq!(
        said_note(&core, NoteCoreDataId::StepAwaiting.word()).len(),
        1,
        "said at the timeout"
    );
    at(&mut core, &now, close + 5_000, sim("S19", 1));
    let steps: Vec<_> = folio.lock().unwrap().iter().filter(|r| r.1 == T0 + H).cloned().collect();
    assert_eq!(steps.len(), 20, "one step: an on_bar per symbol");
    assert!(steps.iter().all(|s| s.2 == vec![T0 + H; 20]), "each read all 20 hour-1 closes");
    assert_eq!(steps[0].0, "S0", "its own symbol first, then its legs in order");
    assert_eq!(said_note(&core, NoteCoreDataId::StepResumed.word()).len(), 1);
}

/// What an input reader saw at each step: its bar's open and the close of each input it reads (`ETHUSDT`, the lane).
type InputLog = Arc<TestMutex<Vec<(i64, Option<f64>, Option<f64>)>>>;

struct Inputs(InputLog);

impl Strategy<LiveBroker<'_>> for Inputs {
    fn inputs(&self) -> Vec<String> {
        vec!["sim:ETHUSDT:1h".into(), "lane".into()]
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let read = |k: usize| b.input(InputId::nth(k)).map(|x| x.close);
        self.0.lock().unwrap().push((bar.timestamp, read(0), read(1)));
    }
}

/// **A streamed input late past the timeout holds the step until it is filed; a lane input never holds**: the mount on
/// BTCUSDT reads ETHUSDT's 1h candles (streamed by its venue) and a lane (nothing streams it). Hour 1: ETHUSDT's bar
/// comes 30 s late and the lane's never; the moment goes at its timeout and the step waits for ETHUSDT alone, then
/// steps once reading it. Hour 2: ETHUSDT in time, the lane behind: the step goes at once, held by nothing.
#[test]
fn a_streamed_input_holds_the_step_and_a_lane_input_never_does() {
    let log = InputLog::default();
    let now = Arc::new(AtomicI64::new(T0 + H));
    let eth = SeriesKey::from_words("sim", ETH, "1h").expect("a series key");
    let lane = SeriesKey::from_words("sim", "user-mine:LANE", "1h").expect("a series key");
    let opener: InputOpener = Box::new(move |name: &str, _: &str, _: &str, _: &str| {
        let (key, streamed) = if name == "lane" { (lane, false) } else { (eth, true) };
        let bars = vec![Bar::ohlcv(T0 - H, 1.0, 1.0, 1.0, 1.0, 1.0)];
        Ok(InputRead { key, interval_ms: H, bars, calendar: None, streamed, perp_metrics: None })
    });
    let mut mount =
        crate::testkit::mount_of(Venue::Sim, BTC, "1h", Box::new(Inputs(Arc::clone(&log))));
    mount.controller_id = Some("reads".into());
    let clock = Arc::clone(&now);
    let mut core = crate::runtime::test_support::core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        input_opener: Some(opener),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    });
    let sim = |symbol: &str, k: i64| bar(Venue::Sim, symbol, k, 100.0 + k as f64);
    // hour 0: both inputs in time
    at(&mut core, &now, T0 + H, sim(ETH, 0));
    at(&mut core, &now, T0 + H, bar(Venue::Sim, "user-mine:LANE", 0, 7.0));
    at(&mut core, &now, T0 + H, sim(BTC, 0));
    assert_eq!(*log.lock().unwrap(), [(T0, Some(100.0), Some(7.0))]);
    // hour 1: ETHUSDT 30 s late, the lane missing
    let close = T0 + 2 * H;
    at(&mut core, &now, close, sim(BTC, 1));
    wake(&mut core, &now, close + ROW);
    assert_eq!(log.lock().unwrap().len(), 1, "the step waits for the streamed input");
    // ...the lane's bar of hour 1 still missing: it held nothing
    at(&mut core, &now, close + 30_000, sim(ETH, 1));
    assert_eq!(log.lock().unwrap()[1], (T0 + H, Some(101.0), Some(7.0)), "one step, reading it");
    // hour 2: ETHUSDT in time, the lane behind (no moment waits for an input that far behind): the step goes at once
    let close = T0 + 3 * H;
    at(&mut core, &now, close, sim(ETH, 2));
    at(&mut core, &now, close, sim(BTC, 2));
    assert_eq!(
        log.lock().unwrap()[2],
        (T0 + 2 * H, Some(102.0), Some(7.0)),
        "a lane input holds no step"
    );
    assert!(core.cold.held_steps.is_empty());
}

/// **A leg whose market is closed holds nothing** (its calendar, `CoreConfig::series_calendar`): a binance 1h mount
/// with an EURUSD leg on oanda, through the FX weekend (Friday 2026-12-11 18:00 to Monday 01:00 UTC). While the FX
/// market trades, its bar comes first and binance's completes the set; over the weekend binance's alone does, as the
/// leg owes no bar. Every binance close steps once, and nothing is held or said.
#[test]
fn a_calendar_leg_steps_through_a_weekend_with_no_hold() {
    // Friday 2026-12-11 00:00 UTC
    const FRIDAY: i64 = 20_798 * 24 * H;
    let log = Log::default();
    let now = Arc::new(AtomicI64::new(FRIDAY));
    let strategy = Box::new(Spread { log: Arc::clone(&log), script: Arc::default() });
    let mut mount = crate::testkit::mount_of(Venue::Binance, BTC, "1h", strategy);
    mount.symbols = vec![MountLeg::at("EURUSD", Venue::Oanda)];
    mount.controller_id = Some("fx".into());
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        series_calendar: Some(Box::new(|key: SeriesKey| {
            (key.instrument.venue == Venue::Oanda).then_some(vike_venues::session::FX_WEEK)
        })),
        ..CoreConfig::default()
    };
    let mut core = core_of(
        paper(Venue::Binance, BTC),
        vec![(10_000.0, paper(Venue::Oanda, "EURUSD"))],
        config,
    );
    let fx_bar = |open: i64| {
        Ingest::BarClose(BarUpdate {
            venue: Venue::Oanda,
            symbol: "EURUSD".into(),
            interval: bar_interval("1h"),
            bar: Bar::ohlcv(open, 1.1, 1.1, 1.1, 1.1, 1.0),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        })
    };
    let (first, last) = (FRIDAY + 18 * H, FRIDAY + 73 * H);
    let mut binance = 0;
    for open in (first..=last).step_by(H as usize) {
        let close = open + H;
        let fx_open = (open..close)
            .step_by(vike_model::MS_PER_MINUTE as usize)
            .any(|t| vike_venues::session::FX_WEEK.is_open_civil(t));
        if fx_open {
            at(&mut core, &now, close, fx_bar(open));
        }
        let btc = Bar::ohlcv(open, 100.0, 100.0, 100.0, 100.0, 1.0);
        let msg = Ingest::BarClose(BarUpdate {
            venue: Venue::Binance,
            symbol: BTC.into(),
            interval: bar_interval("1h"),
            bar: btc,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        });
        at(&mut core, &now, close, msg);
        binance += 1;
        assert!(core.cold.held_steps.is_empty(), "nothing held at {open}");
        assert_eq!(
            log.lock().unwrap().len(),
            binance,
            "binance's close at {close} stepped at once"
        );
    }
    let lines = [NoteCoreDataId::StepAwaiting.word(), NoteCoreDataId::StepResumed.word()];
    assert!(said_notes(&core, &lines).is_empty());
}

/// **A restart forgets a hold** (neither journaled nor snapshotted, as an open moment): a core waits at hour 1 for
/// bybit's bar; a core started over the same history (its seeds, as a restart reads the datahub) holds nothing, and
/// its next complete close (hour 2) steps once on both closes.
#[test]
fn a_restart_forgets_a_hold_and_the_next_complete_close_steps() {
    let (mut core, log, _script, now) = xv_rig(Script::default(), None);
    hour(&mut core, &now, 0, 10);
    at(&mut core, &now, T0 + 2 * H, bar(Venue::Binance, BTC, 1, 101.0));
    assert_eq!(core.cold.held_steps.len(), 1);
    drop(core);
    let (mut core, log2, _script, now) = xv_rig(Script::default(), None);
    let seed = |venue, symbol: &str, closes: &[f64]| {
        let bars =
            closes.iter().enumerate().map(|(k, &c)| Bar::ohlcv(T0 + k as i64 * H, c, c, c, c, 1.0));
        Ingest::BarSeed(Box::new(BarSeed {
            venue,
            symbol: symbol.into(),
            interval: bar_interval("1h"),
            bars: bars.collect(),
        }))
    };
    at(&mut core, &now, T0 + 2 * H + 1, seed(Venue::Binance, BTC, &[100.0, 101.0]));
    at(&mut core, &now, T0 + 2 * H + 1, seed(Venue::Bybit, ETH, &[1000.0]));
    assert!(core.cold.held_steps.is_empty(), "a new core holds nothing");
    hour(&mut core, &now, 2, 10);
    assert_eq!(steps_at(&log2, 2), [(BTC.to_string(), T0 + 2 * H, Some((T0 + 2 * H, 1002.0)))]);
    assert_eq!(log.lock().unwrap().len(), 1, "the first core decided at hour 0 only");
}

/// Builds the daily frame of its 30-minute bars, cut by the market its broker names for its own symbol
/// (`vike_tactics::TacticsInput::market_day`, read once, on its first bar), and keeps each day's stamp.
struct DailyFrame {
    frame: Option<vike_tactics::HigherTimeframe>,
    days: Arc<TestMutex<Vec<i64>>>,
}

impl vike_tactics::Rule for DailyFrame {
    fn defaults(&self) -> vike_tactics::RuleDefaults {
        vike_tactics::RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut vike_tactics::Tactics<'_>, bar: &Bar) {
        let frame = self.frame.get_or_insert_with(|| {
            let market = strategy.input(vike_tactics::higher::HALF_HOUR).market_day();
            vike_tactics::HigherTimeframe::new(
                vike_tactics::HigherTimeframePeriod::Minutes(1_440),
                H / 2,
            )
            .in_market(vike_venues::session::market_day_of(market))
        });
        self.days.lock().unwrap().extend(frame.next(bar, None).iter().map(|d| d.timestamp));
    }
}

/// EURUSD's 30-minute bars from Sunday 2024-01-07 22:00 UTC (winter: the FX week's first day starts at 17:00 New
/// York) to Wednesday 10:00, every one inside the FX week.
fn eurusd_half_hours() -> Vec<Bar> {
    // 2024-01-07 is day 19_729 of the epoch
    let first = 19_729 * 24 * H + 22 * H;
    (0..120).map(|k| Bar::ohlcv(first + k * (H / 2), 1.1, 1.1, 1.1, 1.1, 1.0)).collect()
}

/// The days [`DailyFrame`] saw on the live core, its oanda EURUSD mount's series calendar answered by `calendar`.
fn core_days(calendar: Option<vike_venues::SessionCalendar>) -> Vec<i64> {
    let days = Arc::new(TestMutex::new(Vec::new()));
    let rule = DailyFrame { frame: None, days: Arc::clone(&days) };
    let strategy = Box::new(
        vike_tactics::RuleRun::new(rule, vike_marketdata::Symbol::new("EURUSD"))
            .trade_size(vike_model::order_units(1.0)),
    );
    let bars = eurusd_half_hours();
    let now = Arc::new(AtomicI64::new(bars[0].timestamp));
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(Venue::Oanda, "EURUSD", "30m", strategy)),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        series_calendar: Some(Box::new(move |_: SeriesKey| calendar)),
        ..CoreConfig::default()
    };
    let mut core = core_of(paper(Venue::Oanda, "EURUSD"), Vec::new(), config);
    for bar in bars {
        let close = bar.timestamp + H / 2;
        let msg = Ingest::BarClose(BarUpdate {
            venue: Venue::Oanda,
            symbol: "EURUSD".into(),
            interval: bar_interval("30m"),
            bar,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        });
        at(&mut core, &now, close, msg);
    }
    days.lock().unwrap().clone()
}

/// The days [`DailyFrame`] saw on the simulator, its EURUSD's market day `market` (the harness's kept row's).
fn simulator_days(market: vike_model::MarketDayKind) -> Vec<i64> {
    let days = Arc::new(TestMutex::new(Vec::new()));
    let rule = DailyFrame { frame: None, days: Arc::clone(&days) };
    let run = vike_tactics::RuleRun::new(rule, vike_marketdata::Symbol::new("EURUSD"))
        .trade_size(vike_model::order_units(1.0));
    let config = vike_simulator::StrategyEngineConfig {
        market_days: vec![("EURUSD".to_string(), market)],
        inputs: vike_simulator::Inputs { bar_ms: H / 2, series: Vec::new() },
        ..vike_simulator::StrategyEngineConfig::default()
    };
    let symbols = vec![("EURUSD".to_string(), eurusd_half_hours())];
    vike_simulator::StrategyEngine::new(symbols, run, config).run();
    days.lock().unwrap().clone()
}

/// **A strategy's daily frame is its market's day, on the live core as on the simulator** (decision 0329): an FX
/// pair's day opens at 17:00 New York (22:00 UTC in winter), the mount's series calendar typed once into the broker's
/// `market_day`, and the simulator, told the same market by the harness, cuts the very same days. Without a calendar
/// (a coin's market) both cut the UTC day from 00:00.
#[test]
fn a_rules_daily_frame_is_its_markets_day_on_the_core_as_on_the_simulator() {
    let day = 24 * H;
    let fx = core_days(Some(vike_venues::session::FX_WEEK));
    assert_eq!(fx.len(), 2, "Sunday's and Monday's FX days closed by Wednesday 10:00: {fx:?}");
    assert!(fx.iter().all(|ts| ts.rem_euclid(day) == 22 * H), "each opens at 22:00 UTC: {fx:?}");
    assert_eq!(
        fx,
        simulator_days(vike_model::MarketDayKind::FxWeek),
        "the simulator cuts the same days"
    );
    let utc = core_days(None);
    assert_eq!(utc.len(), 3, "{utc:?}");
    assert!(utc.iter().all(|ts| ts.rem_euclid(day) == 0), "each opens at 00:00 UTC: {utc:?}");
    assert_eq!(utc, simulator_days(vike_model::MarketDayKind::Utc));
}
