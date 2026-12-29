//! **A `.rhai` mount resolves and runs AT THE START** — pinned on the code from before the start stopped waiting
//! for a `.rs` file's build (the owner's ruling of 2026-11-14), and kept after it: the file compiles in this
//! process at resolve, no build is asked for, its params line and its file are what they were, and the core
//! holds the mount from its first publish, with nothing handed to it later. And it starts WARM: its seed is stepped
//! through its `on_bar` before its first live bar (`a_rhai_mount_hears_its_seed_before_its_first_live_bar`).

use std::time::{Duration, Instant};

use crate::config::ProfileDaemon;
use crate::tradehub_cli::profile::resolve_mounts;

/// **A file that no longer resolves stops ITS mount alone** (the owner's ruling of 2026-12-10): beside a mount that
/// resolves, one whose script does not compile and one that names the read-only library each come back NOT RUNNING
/// with the reason, parked, their rows saying why; the start goes on and the good mount runs.
#[test]
fn a_refused_file_stops_its_own_mount_and_every_other_mount_runs() {
    let broken = crate::test_strategy_files::BUY_HOLD.replace("fn on_bar", "fn on_bar(((");
    let files = crate::test_strategy_files::folder(&[
        ("buy_hold.rhai", crate::test_strategy_files::BUY_HOLD),
        ("broken.rhai", broken.as_str()),
    ]);
    let profile = ProfileDaemon::from_toml_str(
        "[[mounts]]\nvenue = \"sim\"\nsymbol = \"GOOD\"\ninterval = \"1m\"\n[mounts.strategy]\n\
         file = \"buy_hold.rhai\"\n\n\
         [[mounts]]\nvenue = \"sim\"\nsymbol = \"BROKEN\"\ninterval = \"1m\"\n[mounts.strategy]\n\
         file = \"broken.rhai\"\n\n\
         [[mounts]]\nvenue = \"sim\"\nsymbol = \"LIBRARY\"\ninterval = \"1m\"\n[mounts.strategy]\n\
         file = \"vendor/vike-strategies/buy_hold.rhai\"\n",
    )
    .expect("the profile loads");
    let resolved =
        resolve_mounts(&profile, true, Some(files.path()), false).expect("the start goes on");
    assert_eq!(resolved.len(), 3);
    assert!(resolved[0].refused.is_none(), "the good mount runs");
    let broken = resolved[1].refused.as_deref().expect("the broken script stops its mount");
    assert!(broken.starts_with("NOT RUNNING") && broken.contains("broken.rhai"), "{broken}");
    let library = resolved[2].refused.as_deref().expect("a library file is never traded");
    assert!(library.contains("read-only strategy library"), "{library}");
    assert_eq!(resolved[2].strategy_params, library, "its row says why");

    let parked = crate::tradehub_cli::awaited_builds::awaiting_ids(&resolved);
    assert_eq!(parked.len(), 2, "both refused mounts are parked: {parked:?}");
    let builds = crate::config::MountBuilds::default();
    crate::tradehub_cli::awaited_builds::say_refused(&resolved, true, &builds);
    for id in &parked {
        assert!(
            builds
                .get(id.name())
                .is_some_and(|row| row.is_err_and(|why| why.to_string().contains("NOT RUNNING"))),
            "{id}'s row says NOT RUNNING"
        );
        assert!(
            builds.refused(id.name()),
            "{id}: the node refused its file (`MountViewWire::refused`)"
        );
    }
}

#[test]
fn a_rhai_mount_resolves_and_runs_at_the_start_as_before() {
    let files = crate::test_strategy_files::standard();
    let profile = ProfileDaemon::from_toml_str(
        "venue = \"bybit\"\nsymbol = \"BTCUSDT\"\ninterval = \"1m\"\n[strategy]\n\
         file = \"buy_hold.rhai\"\n[strategy.params]\nsize = { order_units = 1.0 }\n",
    )
    .expect("the profile loads");
    let mut resolved =
        resolve_mounts(&profile, false, Some(files.path()), false).expect("resolves at the start");
    assert_eq!(resolved.len(), 1);
    let m = resolved.remove(0);
    assert!(m.remote.is_none(), "a .rhai file runs in this process");
    assert_eq!(m.strategy_params, "script=buy_hold.rhai size={ order_units = 1 }");
    let file = m.spec.strategy_file.clone().expect("its file and sha256 are recorded");
    assert_eq!(file.path, "buy_hold.rhai");
    assert_eq!(
        file.sha256,
        vike_hub_protocol::hash::sha256_hex(crate::test_strategy_files::BUY_HOLD.as_bytes())
    );

    // A sentinel this test owns and never creates: the paper book's HALT stays off.
    let sentinel = std::env::temp_dir()
        .join(format!("vike-tradehub-rhai-at-start-{}", std::process::id()))
        .join("HALT");
    let opts = vike_tradehub_core::StrategyCorePaperConfig {
        halt: vike_tradehub_core::StrategyCorePaperHalt::Pinned(sentinel),
        ..Default::default()
    };
    let core = vike_tradehub_core::build_paper_strategy_core_with(m.into_build(), opts);
    let cell = core.handle.snapshot_cell();
    // An idle core publishes on a change: an EMPTY parcel of mounts hands it nothing and makes it publish.
    core.handle
        .event_sender()
        .add_account_mounts(Box::new(Vec::<vike_core::Mount>::new()))
        .expect("the core runs");
    let deadline = Instant::now() + Duration::from_secs(10);
    while cell.load().sequence == 0 {
        assert!(Instant::now() < deadline, "the core never published");
        std::thread::sleep(Duration::from_millis(10));
    }
    let held = cell.load().mounts.iter().any(|v| v.mount_id.name() == "bybit__BTCUSDT__1m");
    core.handle.shutdown_and_join();
    assert!(held, "the core holds the .rhai mount from its first publish");
}

/// `counts.rhai`: one market buy of `size` once the 11-bar mean of the closes is ready. Its mean is fed one bar per
/// `on_bar` (`vike_rhai`'s streaming indicator cache), so it counts the bars the script has HEARD, not those its history
/// holds.
const COUNTS_ELEVEN: &str = "\
// A test strategy file: buy `size` once from flat, once eleven bars are heard.
//
// ```toml
// [strategy]
// runs_on = \"live\"
// why = \"a test file: one market buy once its 11-bar mean is ready\"
//
// [params.size]
// type = \"size\"
// default = { order_units = 1.0 }
// ```
fn on_bar(strategy) {
    let m = sma(11);
    if m.is_nan() { return; }
    if strategy.position() == 0.0 { strategy.order(Long).label(\"counted\"); }
}
";

/// **A `.rhai` mount starts WARM** (decision 0195's items 8 and 9, the owner's MOM-5 «yes» of 2026-12-29): its series
/// seeded with ten bars before its first live bar, the core steps the seed through its `on_bar` first, so its 11-bar
/// mean, which counts the bars the script heard, is ready at the FIRST live bar and its buy fills. A cold start hears
/// one bar there and its mean waits ten more.
#[test]
fn a_rhai_mount_hears_its_seed_before_its_first_live_bar() {
    let files = crate::test_strategy_files::folder(&[("counts.rhai", COUNTS_ELEVEN)]);
    let profile = ProfileDaemon::from_toml_str(
        "venue = \"sim\"\nsymbol = \"BTCUSDT\"\ninterval = \"1m\"\n[strategy]\nfile = \"counts.rhai\"\n",
    )
    .expect("the profile loads");
    let mut resolved =
        resolve_mounts(&profile, false, Some(files.path()), false).expect("resolves at the start");
    let m = resolved.remove(0);
    assert!(m.refused.is_none() && m.remote.is_none(), "a .rhai file runs in this process");
    // A sentinel this test owns and never creates: the paper book's HALT stays off.
    let sentinel = std::env::temp_dir()
        .join(format!("vike-tradehub-rhai-warm-{}", std::process::id()))
        .join("HALT");
    let opts = vike_tradehub_core::StrategyCorePaperConfig {
        halt: vike_tradehub_core::StrategyCorePaperHalt::Pinned(sentinel),
        ..Default::default()
    };
    let core = vike_tradehub_core::build_paper_strategy_core_with(m.into_build(), opts);
    let interval = vike_marketdata::test_support::bar_interval("1m");
    let bar = |k: i64| vike_marketdata::Bar::ohlcv(k * 60_000, 100.0, 100.0, 100.0, 100.0, 1.0);
    let bars = core.handle.bar_sender();
    bars.seed(vike_execution::BarSeed {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval,
        bars: (0..10).map(bar).collect(),
    })
    .expect("the core runs");
    // the first live bar, and the next one, which fills a market order the first placed at the latest
    for k in 10..12 {
        let update = vike_execution::BarUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval,
            bar: bar(k),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        };
        bars.close(update).expect("the core runs");
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while core.fills.lock().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let fills = core.fills.lock().unwrap().len();
    core.handle.shutdown_and_join();
    assert_eq!(fills, 1, "its mean is ready at its first live bar: the seed was heard first");
}
