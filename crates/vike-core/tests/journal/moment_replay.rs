//! **A live moment's timeout, journaled and replayed** (decision 0307, `crates/vike-core/src/runtime/moment.rs`): a
//! live core whose moment waited out its timeout for the input bar closing at its close journals the timeout
//! write-ahead of the moment's fold, at the clock of the boundary that fired it, then every step's order in mount
//! order; nothing of the moment folds before. The journal replays to the same engine state (the fence), with the
//! orders in the order the live core placed them.
//!
//! The clock is injected (`moment_clock`): it reads `T0` when the core stamps the bar and steps past the timeout
//! once the timeout has passed in real time since that stamp. The core's own wake (a thread `spawn_core` arms for a
//! waiting moment) reaches the boundary, so nothing but the bar reaches the journal's command lane.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use vike_core::replay::replay_offline;
use vike_core::{CoreConfig, InputRead, LiveBroker, MOMENT_TIMEOUT_DEFAULT_MS, Mount, spawn_core};
use vike_execution::BarUpdate;
use vike_journal::{JournalRecord, MomentTimeoutCause};
use vike_marketdata::Bar;
use vike_model::{Clock, OrderBroker, OrderClientId, OrderPlacement, Strategy};

use crate::kit::engines::sim_engine;
use crate::kit::journal::{journal_at, records};
use crate::scratch::Scratch;
use vike_model::SymbolId;

const H: i64 = 3_600_000;
const H4: i64 = 4 * H;
/// The input: the traded symbol's own 4h bars, stored at 0 and 4h (closing at 4h and 8h).
const HIGHER: &str = "sim:BTCUSDT:4h";
/// The core clock when the bar arrives.
const T0: i64 = 1_700_000_000_000;

/// What each decision read: `(mount, bar ts, the input's close)`.
type Log = Arc<Mutex<Vec<(&'static str, i64, Option<f64>)>>>;

/// Rests a buy limit at every decision, after logging what it read of the 4h input.
struct Placer {
    name: &'static str,
    reads: Vec<String>,
    log: Log,
}

impl Strategy<LiveBroker<'_>> for Placer {
    fn inputs(&self) -> Vec<String> {
        self.reads.clone()
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        // the 4h input by its declared place; a mount that declared none reads nothing
        let place = self.reads.iter().position(|r| r == HIGHER).map(vike_model::InputId::nth);
        let read = place.and_then(|p| b.input(p)).map(|x| x.close);
        self.log.lock().unwrap().push((self.name, bar.timestamp, read));
        b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Limit { price: 50.0 }, false);
    }
}

fn mount(name: &'static str, reads: &[&str], log: &Log) -> Mount {
    let strategy =
        Placer { name, reads: reads.iter().map(|s| s.to_string()).collect(), log: Arc::clone(log) };
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some(name.to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1h".into(),
        strategy: Box::new(strategy).into(),
    }
}

fn bar(ts: i64) -> Bar {
    Bar::ohlcv(ts, 100.0, 100.0, 100.0, 100.0, 1.0)
}

/// **The core's clock**: `T0`, and `T0 + MOMENT_TIMEOUT_DEFAULT_MS` once the moment's timeout has passed in real time
/// since the first read after `sent`.
///
/// That first read is the bar's stamp (the bar is the only message the test sends), and the moment's deadline runs
/// from it. The core's wake sleeps the timeout from the moment's open, which comes after that stamp, so the wake's read
/// is always past the deadline. Nothing depends on when the core runs the bar: a fixed sleep before a hand-moved clock
/// failed when the core dispatched the bar after the move, because its deadline then ran from the moved clock.
fn moment_clock(sent: &Arc<AtomicBool>) -> Box<dyn Clock + Send> {
    let sent = Arc::clone(sent);
    let stamp = OnceLock::new();
    let timeout = Duration::from_millis(MOMENT_TIMEOUT_DEFAULT_MS.unsigned_abs());
    Box::new(move || {
        let past =
            sent.load(Ordering::Relaxed) && stamp.get_or_init(Instant::now).elapsed() >= timeout;
        if past { T0 + MOMENT_TIMEOUT_DEFAULT_MS } else { T0 }
    })
}

fn until(what: &str, ok: impl Fn() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// **The timeout is on disk before the moment it released, and the journal replays**: the record order is the
/// timeout (stamped when it fired), then the reading mount's order, then the plain one's (mount order, in the one
/// fold); the reading mount read the 4h bar before the shared close; the replay reproduces the registry in that order.
#[test]
fn a_moment_timeout_is_journaled_and_replays_to_the_same_order() {
    let dir = Scratch::reserved("moment-replay");
    let sent = Arc::new(AtomicBool::new(false));
    let log = Log::default();
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: moment_clock(&sent),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        strategy: Some(mount("reads", &[HIGHER], &log)),
        extra_mounts: vec![mount("plain", &[], &log)],
        input_opener: Some(Box::new(|name: &str, _: &str, _: &str, _: &str| match name {
            HIGHER => Ok(InputRead {
                key: vike_model::SeriesKey::from_words(
                    vike_model::Venue::Sim.word(),
                    "BTCUSDT",
                    "4h",
                )
                .expect("a series key"),
                interval_ms: H4,
                bars: vec![Bar::ohlcv(0, 10.0, 10.0, 10.0, 10.0, 1.0), bar_at(H4, 20.0)],
                calendar: None,
                streamed: false,
                perp_metrics: None,
            }),
            other => Err(format!("no series {other}")),
        })),
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(&dir, 1 << 20, 1_000)),
        ..CoreConfig::default()
    };
    let handle = spawn_core(sim_engine(), config);
    // The decision at 12:00 shares its close with the 4h bar opened at 8h, which never comes.
    let update = BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1h"),
        bar: bar(11 * H),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    };
    // set before the send, so the core sees it when it takes the bar; its next clock read is the bar's stamp
    sent.store(true, Ordering::Relaxed);
    handle.bar_sender().close(update).unwrap();
    // nothing of the waiting moment folds before its timeout: the record order below
    until("the moment's release", || log.lock().unwrap().len() == 2);
    handle.shutdown_and_join();

    assert_eq!(
        *log.lock().unwrap(),
        vec![("reads", 11 * H, Some(20.0)), ("plain", 11 * H, None)],
        "one fold, in mount order; the reading mount read the 4h bar before the shared close"
    );
    let recs = records(&dir);
    let at = |pick: &dyn Fn(&JournalRecord) -> bool| recs.iter().position(pick).expect("a record");
    let timeout = at(&|r| matches!(r, JournalRecord::MomentTimeout { .. }));
    let reads = at(
        &|r| matches!(r, JournalRecord::StrategySubmit { mount_id, .. } if mount_id.name() == "reads"),
    );
    let plain = at(
        &|r| matches!(r, JournalRecord::StrategySubmit { mount_id, .. } if mount_id.name() == "plain"),
    );
    assert!(timeout < reads && reads < plain, "the timeout, then reads' order, then plain's");
    let JournalRecord::MomentTimeout { now_ms, venue, close_ms, series, inputs, cause, .. } =
        &recs[timeout]
    else {
        unreachable!()
    };
    assert_eq!((venue.word(), *close_ms), ("sim", 12 * H));
    assert!(series.is_empty(), "no series of the venue was missing");
    let inputs: Vec<(&str, &str)> = inputs.iter().map(|(m, n)| (m.name(), n.as_str())).collect();
    assert_eq!(
        inputs,
        [("reads", HIGHER)],
        "the input it waited for: its mount and its declared name"
    );
    assert_eq!(*cause, MomentTimeoutCause::Deadline);
    assert_eq!(*now_ms, T0 + MOMENT_TIMEOUT_DEFAULT_MS, "stamped when the timeout fired");

    let order_client_ids = |e: &vike_execution::EngineSnapshot| -> Vec<OrderClientId> {
        e.registry.iter().map(|(order_client_id, _)| order_client_id.clone()).collect()
    };
    let exit = recs.iter().rev().find_map(|r| match r {
        JournalRecord::Snapshot { engines, .. } => Some(order_client_ids(&engines[0])),
        _ => None,
    });
    let exit = exit.expect("the exit Snapshot");
    assert_eq!(exit.len(), 2, "two orders rest: {exit:?}");
    let out = replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("a session with a moment's timeout replays");
    let replayed = order_client_ids(&out.engines[0]);
    assert_eq!(replayed, exit, "the replay placed the two orders in the order the live core did");
}

fn bar_at(ts: i64, close: f64) -> Bar {
    Bar::ohlcv(ts, close, close, close, close, 1.0)
}
