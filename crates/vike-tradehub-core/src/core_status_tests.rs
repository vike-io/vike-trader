//! The HALT mirror over a real file and a bounded lane (the first reading, one fact per change, the end with the
//! core, a full lane asked again), and the PAPER roots' call of [`start_core_status`]: each builder's core mirrors the
//! sentinel its books watch. The live assembly's call is `node/hot_tests.rs`'s
//! `the_live_assembly_says_the_first_passes_owed_and_mirrors_the_backends_sentinel`.

use std::time::Instant;
use vike_model::Venue;

use super::*;
use vike_core::LiveBroker;
use vike_model::{Strategy, TradingStatusCause};

/// A strategy that does nothing: the paper roots need a mount.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

/// The cause the core publishes for its first account, `None` while it publishes none or says `Active`.
fn first_cause(core: &vike_core::CoreHandle) -> Option<TradingStatusCause> {
    let snap = core.snapshot();
    snap.portfolio.venues.first().and_then(|v| v.trading_status).and_then(|s| s.cause())
}

/// A paper core's trading status follows the sentinel its books watch: `HaltFile` while the file exists, nothing once
/// it is gone.
fn mirrors_its_sentinel(core: &vike_core::CoreHandle, halt: &Path) {
    let within = Duration::from_secs(10);
    std::fs::File::create(halt).expect("the operator's touch");
    let halted = || first_cause(core) == Some(TradingStatusCause::HaltFile);
    assert!(vike_log::poll::wait_until(within, halted), "mirrored: {:?}", first_cause(core));
    std::fs::remove_file(halt).expect("the operator's rm");
    let lifted = || first_cause(core).is_none() && core.snapshot().portfolio.venues.len() == 1;
    assert!(vike_log::poll::wait_until(within, lifted), "lifted: {:?}", first_cause(core));
}

/// **Both paper builders start the mirror at the sentinel their books watch** (`crate::core_status`'s one place): the
/// single-mount one and the multi-mount one (which the xEMM rehearsal rides too).
#[test]
fn every_paper_builder_mirrors_the_sentinel_its_books_watch() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let halt = dir.path().join("HALT");
    let opts = || crate::StrategyCorePaperConfig {
        halt: crate::StrategyCorePaperHalt::Pinned(halt.clone()),
        ..Default::default()
    };
    let spec = || crate::MountPlacement::new(Venue::Binance, "BTCUSDT", 1_000.0, 0.0);

    let single = crate::build_paper_strategy_core_with(
        crate::MountBuild { strategy: Box::new(Idle).into(), spec: spec() },
        opts(),
    );
    mirrors_its_sentinel(&single.handle, &halt);
    single.handle.shutdown_and_join();

    let mount = crate::MountBuild { strategy: Box::new(Idle).into(), spec: spec() };
    let multi = crate::build_paper_multi_strategy_core_with(vec![mount], opts());
    mirrors_its_sentinel(&multi.handle, &halt);
    multi.handle.shutdown_and_join();
}

/// The next HALT fact on the lane, waited for a bounded while (`None`: none came).
fn next(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) -> Option<bool> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match rx.try_recv() {
            Ok(Ingest::TradingStatusFact(TradingStatusFact::HaltFile { engaged })) => {
                return Some(engaged);
            }
            Ok(other) => panic!("the mirror sends HALT facts only: {other:?}"),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            Err(_) => return None,
        }
    }
}

/// The mirror over `path`, polling fast, on its own thread.
fn start(path: &Path, tx: &tokio::sync::mpsc::Sender<Ingest>) -> std::thread::JoinHandle<()> {
    let (weak, path) = (tx.downgrade(), path.to_path_buf());
    std::thread::spawn(move || mirror(&weak, &path, Duration::from_millis(5)))
}

#[test]
fn the_mirror_says_its_first_reading_then_each_change_once_and_ends_with_the_core() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("HALT");
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let thread = start(&path, &tx);
    assert_eq!(next(&mut rx), Some(false), "the first reading: no file");
    std::fs::File::create(&path).expect("the operator's touch");
    assert_eq!(next(&mut rx), Some(true));
    std::fs::remove_file(&path).expect("the operator's rm");
    assert_eq!(next(&mut rx), Some(false));
    std::thread::sleep(Duration::from_millis(50));
    assert!(rx.try_recv().is_err(), "no change, nothing said");
    drop(tx); // the core is gone: the weak sender upgrades no more
    thread.join().expect("the mirror ends with the core");
}

#[test]
fn a_full_lane_is_asked_again_and_the_reading_is_not_lost() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("HALT");
    std::fs::File::create(&path).expect("engaged before the start");
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tx.try_send(Ingest::Watchdog).expect("the lane has room for one");
    let thread = start(&path, &tx);
    std::thread::sleep(Duration::from_millis(50));
    assert!(matches!(rx.try_recv(), Ok(Ingest::Watchdog)), "only the filler got in");
    assert_eq!(next(&mut rx), Some(true), "asked again once the lane had room");
    drop(tx);
    thread.join().expect("the mirror ends with the core");
}
