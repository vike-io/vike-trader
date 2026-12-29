//! A count run folds as its count moments do.

use super::*;

/// A `60t` series for the count doors: 30 bars of uneven width, each opening at or after the close before it, and a
/// BURST: bars 10 and 11 open and close in one millisecond.
fn count_tape() -> (Vec<Bar>, Vec<i64>) {
    let (mut bars, mut closes, mut open) = (Vec::new(), Vec::new(), START);
    for k in 0..30_i64 {
        let width = if k == 10 || k == 11 { 0 } else { 300 + 70 * (k % 7) };
        let price = 100.0 + (k % 5) as f64 - 0.5 * (k % 3) as f64;
        bars.push(Bar {
            timestamp: open,
            open: price,
            high: price + 1.0,
            low: price - 1.0,
            close: price + 0.25,
            volume: 1.0,
            symbol: None,
        });
        closes.push(open + width);
        // the burst's second bar opens at the first's close
        open += width + if k == 10 { 0 } else { 40 + 13 * (k % 4) };
    }
    (bars, closes)
}

/// What a count door's strategy wrote, hook by hook ([`CountScript`]).
type CountLog = Arc<std::sync::Mutex<Vec<String>>>;

/// At its `.0`-th decision a market order (side `.1`, quantity `.2`) of `plan`, a panic at its `panic_at`-th; every
/// hook written to `log`: a bar's open or a fill's stamp with `now()`, the equity's bits and the closed trades, each fill
/// whole, each order event.
struct CountScript {
    plan: &'static [(usize, i32, f64)],
    panic_at: Option<usize>,
    decisions: usize,
    log: CountLog,
}

impl CountScript {
    fn read(&self, hook: &str, at: i64, b: &LiveBroker) {
        let rows = vike_model::OrderBroker::closed_trades(b).map(<[_]>::to_vec);
        let now = vike_model::OrderBroker::now(b);
        let equity = vike_model::OrderBroker::equity(b).to_bits();
        self.log
            .lock()
            .unwrap()
            .push(format!("{hook} {at} now={now} equity={equity:x} rows={rows:?}"));
    }
}

impl Strategy<LiveBroker<'_>> for CountScript {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        self.read("bar", bar.timestamp, b);
        assert_ne!(self.panic_at, Some(self.decisions), "the script panics at this decision");
        if let Some(&(_, side, qty)) = self.plan.iter().find(|s| s.0 == self.decisions) {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(b, SymbolId::OWN, "", side, qty, market, false);
        }
        self.decisions += 1;
    }
    fn on_fill(&mut self, b: &mut LiveBroker, fill: &vike_model::Fill) {
        self.read("fill", fill.timestamp, b);
        self.log.lock().unwrap().push(format!("{fill:?}"));
    }
    fn on_order_event(&mut self, b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        let now = vike_model::OrderBroker::now(b);
        self.log.lock().unwrap().push(format!("event now={now} {event:?}"));
    }
}

/// How [`count_fold`] folds the count series: bar by bar (`CoreStepper::count_moment`, with the driver's order around
/// each bar) or in one call (`CoreStepper::count_run`).
#[derive(Clone, Copy, PartialEq)]
enum CountDoor {
    Moment,
    Run,
}

/// What a count door left: the strategy's log, the fault, the engine's snapshot as a journal's `Snapshot` entry carries
/// it (its JSON) and its state hash, the published equity's bits.
type CountFolded = (Vec<String>, Option<String>, String, u64, u64);

/// [`count_tape`] through `door`, a paper mount on `60t` running [`CountScript`] (`fill = "close"` when `at_close`).
fn count_fold(
    door: CountDoor,
    plan: &'static [(usize, i32, f64)],
    at_close: bool,
    panic_at: Option<usize>,
) -> CountFolded {
    let (bars, closes) = count_tape();
    let log: CountLog = Arc::default();
    let script = CountScript { plan, panic_at, decisions: 0, log: Arc::clone(&log) };
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0002, 0.0002, 0.0007),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    let mut mount = mount_of(Venue::Sim, "BTCUSDT", "60t", Box::new(script));
    mount.controller_id = Some("counter".to_string());
    let closers = if at_close { vec![vike_model::MountId::new("counter")] } else { Vec::new() };
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount),
        mount_fills_at_close: closers.into_iter().collect(),
        // one order-id session for both doors: a fresh one is random (decision 0270), and the snapshot holds the ids
        order_client_id_session: Some(("cafef00d".into(), 0)),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "60t").expect("a roster venue");
    let closes = Arc::new(closes);
    let id = stepper.count_series(key, Arc::new(bars), Arc::clone(&closes));
    if door == CountDoor::Run {
        stepper.count_run(&id);
        while let Some(due) = stepper.next_deadline() {
            stepper.at(due);
            stepper.boundary();
        }
    } else {
        for (k, &close) in closes.iter().enumerate() {
            stepper.at(close);
            stepper.count_moment(&id);
            stepper.boundary();
            let next = closes.get(k + 1).copied().unwrap_or(i64::MAX);
            while let Some(due) = stepper.next_deadline().filter(|&due| due < next) {
                stepper.at(due.max(close));
                stepper.boundary();
            }
        }
    }
    let fault = stepper.fault();
    let engines = [stepper.engine(0).snapshot_state()];
    let (bytes, hash) = vike_order_sessions::test_support::in_table(|| {
        let bytes = serde_json::to_string(&engines).expect("a snapshot serializes");
        (bytes, vike_execution::state_hash(&engines))
    });
    let equity = stepper.finish().portfolio.equity.to_bits();
    let log = log.lock().unwrap().clone();
    (log, fault, bytes, hash, equity)
}

/// **The count run folds as its count moments do** (decision 0315): one `60t` series through
/// `CoreStepper::count_moment` bar by bar and through `CoreStepper::count_run` hears the same hooks (each bar's open,
/// `now()` at its close, the equity, the closed trades with their bar indices), makes the same fills and order events,
/// and leaves the same engine snapshot (its bytes and its state hash: a history core writes no journal, and these are
/// what a journal's `Snapshot` entry would carry), fault and equity. Idle (every step plain), with next-open orders and
/// with `fill = "close"` orders (through the burst: a fill at bar 10's open or close books in bar 10, though bar 11
/// shares its millisecond), and with a strategy that panics mid-run (the run then reads its series, as a halted run
/// does).
#[test]
fn a_count_run_folds_as_its_count_moments_do() {
    const NEXT_OPEN: &[(usize, i32, f64)] = &[
        (2, 1, 2.0),
        (5, 1, 1.0),
        (7, -1, 2.5),
        (9, -1, 1.5),
        (10, 1, 0.5),
        (14, 1, 2.0),
        (18, -1, 1.0),
    ];
    const AT_CLOSE: &[(usize, i32, f64)] =
        &[(2, 1, 2.0), (5, 1, 1.0), (9, -1, 2.5), (10, -1, 1.5), (11, 1, 0.5), (18, -1, 1.0)];
    const IDLE: &[(usize, i32, f64)] = &[];
    let cases = [
        ("idle", IDLE, false, None),
        ("next open", NEXT_OPEN, false, None),
        ("fill = close", AT_CLOSE, true, None),
        ("a panic at bar 12", NEXT_OPEN, false, Some(12)),
    ];
    for (case, plan, at_close, panic_at) in cases {
        let by_moment = count_fold(CountDoor::Moment, plan, at_close, panic_at);
        let heard = |prefix: &str| by_moment.0.iter().filter(|l| l.starts_with(prefix)).count();
        if panic_at.is_none() {
            assert_eq!(by_moment.1, None, "{case}: no fault");
            assert_eq!(heard("bar "), 30, "{case}: every bar stepped");
            assert_eq!(heard("fill "), plan.len(), "{case}: every order filled");
        } else {
            assert!(by_moment.1.is_some(), "{case}: the panic halted the core");
        }
        let by_run = count_fold(CountDoor::Run, plan, at_close, panic_at);
        assert_eq!(by_run, by_moment, "{case}: the count run folds as its count moments do");
    }
}

/// [`count_tape`] filed as a count series, its closes moved by `edit` first.
fn file_count_tape(edit: impl FnOnce(&[Bar], &mut Vec<i64>)) {
    let (bars, mut closes) = count_tape();
    edit(&bars, &mut closes);
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), CoreConfig::default(), START);
    let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "60t").expect("a roster venue");
    let _ = stepper.count_series(key, Arc::new(bars), Arc::new(closes));
}

/// A count series' filing checks its times in ONE pass and says which rule a tape breaks as its two rules always did,
/// the closes' first: a tape whose bar 5 opens before bar 4's close AND whose bar 20 closes before its open is refused
/// in the closes' words, though the pass meets bar 5 first.
#[test]
#[should_panic(expected = "a trade-count bar closes at or after its open")]
fn a_count_tape_refuses_a_close_before_its_open_first() {
    file_count_tape(|bars, closes| {
        closes[4] = bars[5].timestamp + 1;
        closes[20] = bars[20].timestamp - 1;
    });
}

/// ...and a tape that breaks only the opens' rule, in that rule's words.
#[test]
#[should_panic(expected = "a trade-count bar opens at or after the close before it")]
fn a_count_tape_refuses_a_bar_opening_before_the_close_before_it() {
    file_count_tape(|bars, closes| closes[4] = bars[5].timestamp + 1);
}
