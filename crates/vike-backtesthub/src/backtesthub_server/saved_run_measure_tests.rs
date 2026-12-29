//! **The save census** (a MEASUREMENT, not a check; the owner's yes of 2026-12-28 to the speed work on the saved run):
//! what this daemon pays to SAVE a backtest's answer, a plain `RunBacktest`'s and a summarized one's (what the CLI and
//! the MCP tool send), on 250,000 one-minute bars of about 8,000 trades, each step alone under callgrind.
//!
//! On a lane, `--release`, by name, `-- --ignored --nocapture --test-threads=1`, under `valgrind --tool=callgrind
//! --collect-atstart=no --toggle-collect='*saved_run_measure_tests::counted*'`: each step is its own monomorph of
//! [`counted`] (its closure's type), so `callgrind_annotate --inclusive=yes` names each step's instructions by its
//! `{closure#N}` (the deflate of every part shares one closure, so it is one sum). The runs go into the workspace's
//! `tmp/save-census/runs.db`, where [`measure_dump_or_compare_the_census_runs`] writes every document of every run once
//! and, on a later build, compares each run it wrote before byte for byte, its census folder's path made one
//! ([`census_blind`]): what a run an older build saved reads as.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use vike_backtesthub_client::proto::{Request, Response};
use vike_data::HistoryStore;
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};
use vike_strategy::file::scan::StrategyRoots;

use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::saved_run::{
    MintedRun, StudioRun, answer_of, save, save_studio, start, take_series, take_trade_ledger,
};
use crate::run_summary::{CurveRebuild, HeldAs, HeldRuns};
use crate::studio_run::StrategyFiles;

const BARS: usize = 250_000;
const SYMBOL: &str = "TESTUSDT";
const MINUTE: i64 = 60_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
/// The census's clock: every run it saves starts and finishes at this second.
const SECOND: i64 = 1_800_000_000;

/// The SMA 10/50 cross, long AND short, one unit a trade (`crates/vike-bench/benches/core_route.rs`'s, as Rhai).
const SMA_10_50: &str = r#"
fn on_bar(strategy) {
    let f = sma(10); let s = sma(50);
    if s.is_nan() { return; }
    if f > s {
        strategy.entry(Long).label("Long").size(1.0);
    } else {
        strategy.entry(Short).label("Short").size(1.0);
    }
}
"#;

/// The census's runs database, kept between two builds' runs on one lane: the workspace's re-derivable scratch.
fn census_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/save-census")
}

/// `bytes` with every path to the census folder ([`census_root`]) written `<census>`: a reading that fails names its
/// path, and two builds' censuses may sit in two checkouts.
fn census_blind(bytes: &[u8]) -> Vec<u8> {
    const FOLDER: &[u8] = b"tmp/save-census";
    let (mut blind, mut rest) = (Vec::with_capacity(bytes.len()), bytes);
    while let Some(at) = rest.windows(FOLDER.len()).position(|window| window == FOLDER) {
        let head = &rest[..at];
        // The path starts after the space or quote before it.
        let start = head.iter().rposition(|byte| b" \"'(".contains(byte)).map_or(0, |i| i + 1);
        blind.extend_from_slice(&head[..start]);
        blind.extend_from_slice(b"<census>");
        rest = &rest[at + FOLDER.len()..];
    }
    blind.extend_from_slice(rest);
    blind
}

#[test]
fn census_blind_makes_two_checkouts_census_paths_one() {
    let read = |root: &str| {
        format!("error: {root}/tmp/save-census/runs.db: gone; \"{root}/tmp/save-census/x\"")
            .into_bytes()
    };
    assert_eq!(census_blind(&read("/one/lane")), census_blind(&read("/another")));
    assert_eq!(census_blind(&read("/one/lane")), b"error: <census>/runs.db: gone; \"<census>/x\"");
    assert_eq!(census_blind(b"no path"), b"no path");
}

/// `crates/vike-bench/benches/core_route.rs`'s seeded walk: a price pulled back to 30 000 with relative noise, a
/// wick each side.
fn bars() -> Vec<Bar> {
    let mut state = SEED;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let anchor = 30_000.0;
    let mut price: f64 = anchor;
    (0..BARS)
        .map(|i| {
            let open = price;
            price += 0.02 * (anchor - price) + 0.002 * price * noise();
            let close = price;
            let wick = 1.0 + 0.0004 * (noise() + 0.5);
            Bar {
                timestamp: START + i as i64 * MINUTE,
                open,
                high: open.max(close) * wick,
                low: open.min(close) / wick,
                close,
                volume: 10.0 + 10.0 * (noise() + 0.5),
                symbol: None,
            }
        })
        .collect()
}

/// One step alone: callgrind collects inside this function only and dumps after each call (the module doc).
#[inline(never)]
fn counted<R>(step: impl FnOnce() -> R) -> R {
    std::hint::black_box(step())
}

/// [`counted`], its label printed first with its place in the order of the dumps.
fn step<R>(n: &mut usize, label: &str, run: impl FnOnce() -> R) -> R {
    *n += 1;
    println!("step {n}: {label}");
    counted(run)
}

/// The census: the two runs saved, each step of their saves counted, then each part of each saved run deflated alone.
#[test]
#[ignore = "a measurement: run it by name on a lane, --release -- --ignored --nocapture, under callgrind"]
fn measure_the_save_of_a_250k_bar_run() {
    let store_dir = tempfile::tempdir().expect("a store root");
    let store = vike_store::HistoryStoreDataFusion::open(store_dir.path()).expect("the store");
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    let bars = bars();
    store
        .append_bars(SeriesOrigin::venue(Venue::User), SYMBOL, minute, &bars, None)
        .expect("the store takes bars");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    let files = tempfile::tempdir().expect("a strategies folder");
    let draft = vike_strategy::file::draft::draft_of(SMA_10_50, &[]).expect("a draft");
    let path = files.path().join(&draft.file);
    std::fs::create_dir_all(path.parent().expect("its folder")).expect("the drafts folder");
    std::fs::write(&path, &draft.text).expect("the draft");
    let (from, to) = (bars[0].timestamp, bars[BARS - 1].timestamp + MINUTE);
    let profile = format!(
        "name = \"save-census\"\n\n[data]\nvenue = \"user\"\nsymbols = [\"{SYMBOL}\"]\nkind = \"bar\"\n\
         interval = \"1m\"\nfrom = \"{from}\"\nto = \"{to}\"\n\n[account]\ninitial_capital = 1000000.0\n\
         margin_mode = \"Cross\"\n\n[strategy]\nfile = \"{}\"\n",
        draft.file
    );
    let root = census_root();
    std::fs::create_dir_all(&root).expect("the census folder");
    let runs_root = root.join("runs.db");
    let roots = StrategyRoots::mine_only(files.path().to_path_buf());
    let study = StudyDirs {
        runs_root: runs_root.clone(),
        save_backtest_runs: true,
        strategies: StrategyFiles::hub(roots.clone()),
        ..StudyDirs::working_directory()
    };
    let clock = || SECOND * 1000;
    let mut n = 0;
    let ids = |runs: &Path| -> Vec<String> {
        vike_runs::scan_runs(runs).runs.iter().map(|run| run.run_id.clone()).collect()
    };
    let before = ids(&runs_root);

    // The plain verb's answer, saved as `super::dispatch::handle_request` saves it.
    let plain = Request::RunBacktest(profile.clone());
    let answer =
        crate::backtesthub_server::verbs::run_backtest(&profile, &study.strategies, &store, None);
    let Response::Report(report) = &answer else { panic!("the run answers a report: {answer:?}") };
    let text = step(&mut n, "whole: the answer's text (answer_of)", || answer_of(report));
    let (text, _) = text.expect("the answer's text");
    println!("answer text {} bytes", text.len());
    step(&mut n, "whole: the answer parsed again into a Value", || {
        drop(serde_json::from_str::<Value>(&text).expect("JSON"));
    });
    step(&mut n, "whole: the whole text a keyed run counts (KeptForm::of)", || {
        report.write_whole_text(std::io::sink()).expect("the whole text")
    });
    let (answer, ledger) = take_trade_ledger(answer);
    let (answer, series) = take_series(answer);
    if let Some(ledger) = &ledger {
        println!("trade ledger {} trades of {}", ledger.trades.len(), ledger.source_len);
        step(&mut n, "whole: the trade ledger's JSON", || {
            serde_json::to_vec(ledger).expect("JSON")
        });
    }
    if let Some(series) = &series {
        println!("series {} samples, stride {}", series.equity.len(), series.stride);
        step(&mut n, "whole: the series' pretty JSON", || {
            serde_json::to_string_pretty(series).expect("JSON")
        });
    }
    let begun = start(&plain, &clock).map(|start| start.with_strategy_text(&roots));
    step(&mut n, "whole: THE SAVE (take off + save)", || {
        save(answer, ledger, series, begun, &runs_root, &clock, None)
    });

    // The summarized run (the CLI's and the MCP tool's), held under its job and saved as the dispatch saves it.
    let inner = Request::RunBacktest(profile.clone());
    let summarized = Request::Summarized(Box::new(inner.clone()));
    let job =
        vike_runs::open_run(&runs_root, SECOND, br#"{"user":"local"}"#, None).expect("a job's run");
    let minted = MintedRun::new(job, SECOND);
    let id = minted.run_id().to_string();
    let user = vike_hub_protocol::access::LOCAL_USER_ID;
    let held = HeldAs { held: &study.held, runs_root: &runs_root, run: &id, user };
    let mut left = None;
    let response = crate::run_summary::summarized(inner, &roots, Some(held), |inner| {
        let (response, run, records) =
            crate::backtesthub_server::dispatch::answer_whole_here(inner, &store, &study, None);
        left = run;
        (response, records)
    });
    let Response::RunSummary(summary) = &response else { panic!("a summary: {response:?}") };
    println!("summary: {} trades, run {}", summary.n_trades, summary.run);
    let mut run: StudioRun = left.expect("the run left for the saver");
    let points = step(&mut n, "summary: the points and every trade (saved_points_of)", || {
        crate::run_summary::saved_points_of(held)
    });
    let mut begun = start(&summarized, &clock)
        .map(|start| start.with_strategy_text(&roots).into_minted(minted))
        .expect("a summarized run saves");
    let equity: Vec<f64> = summary.curve.iter().map(|&(_, equity)| equity).collect();
    begun.curve = crate::backtest_cli::persist::listed_curve(&equity);
    let saved = step(&mut n, "summary: THE SAVE (save_studio)", || {
        let (curve, logged) =
            (crate::run_summary::held_curve(held), crate::run_summary::held_log(held));
        let pinned = match (&curve, run.equity_log.as_mut()) {
            (Some(_), Some(log)) => {
                vike_backtest::run::equity_log::stamp(&mut log.recipe, store.as_ref(), None)
            }
            _ => true,
        };
        if !pinned {
            run.equity_log = None;
        }
        let log = logged.as_deref().map(|held| &held.log);
        save_studio(
            run,
            curve.as_deref(),
            log,
            points.as_ref(),
            Some(begun),
            &runs_root,
            &clock,
            None,
        )
    });
    println!("summary saved as {saved:?}");

    // Each part of the two runs this build saved, deflated alone at the writer's level.
    for found in
        vike_runs::scan_runs(&runs_root).runs.iter().filter(|run| !before.contains(&run.run_id))
    {
        let id = &found.run_id;
        for name in vike_runs::run_sections(&found.dir).expect("its sections").unwrap_or_default() {
            let bytes = vike_runs::read_section(&found.dir, &name).expect("a section");
            step(
                &mut n,
                &format!("deflate run {id} section {name} ({} bytes)", bytes.len()),
                || {
                    let mut writer = vike_runs::RunWriter::create_in(&found.dir).expect("a writer");
                    writer.section(&name, &bytes).expect("deflated");
                },
            );
        }
    }
    println!("steps {n}");
}

/// Every document, section, file, listing and first trades page of the run in `dir`, by a name each.
fn readings(dir: &Path, run_id: &str, runs_root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut read = Vec::new();
    let said = |result: Result<Vec<u8>, vike_runs::RunReadError>| match result {
        Ok(bytes) => bytes,
        Err(e) => format!("error: {e}").into_bytes(),
    };
    for name in vike_runs::RUN_DOCUMENTS {
        read.push((format!("document-{name}"), said(vike_runs::read_document(dir, name))));
    }
    for name in vike_runs::run_sections(dir).expect("its sections").unwrap_or_default() {
        read.push((format!("section-{name}"), said(vike_runs::read_section(dir, &name))));
    }
    for name in vike_runs::run_files(dir).expect("its files").unwrap_or_default() {
        read.push((format!("file-{name}"), said(vike_runs::read_run_file(dir, &name))));
    }
    let listing = vike_runs::read_listing(dir).expect("its listing");
    read.push(("listing".to_string(), format!("{listing:?}").into_bytes()));
    let held = HeldRuns::default();
    let empty: Arc<dyn HistoryStore + Send + Sync> = Arc::new(vike_data::HistoryStoreMemory::new());
    let rebuild = CurveRebuild { store: &empty, build: None };
    let user = vike_hub_protocol::access::LOCAL_USER_ID;
    for page in [0, 1] {
        let ask =
            Request::ReadTrades { run: run_id.to_string(), point: None, page, page_size: 100 };
        let answer = crate::run_summary::read(&ask, &held, user, runs_root, &rebuild);
        read.push((format!("trades-page-{page}"), format!("{answer:?}").into_bytes()));
    }
    read
}

/// **Every run of the census's database read as THIS build reads it**: written under `tmp/save-census/read/<run>/` the
/// first time, compared byte for byte every time after, so a run an older build saved reads here as it read there.
#[test]
#[ignore = "a measurement: run it by name on a lane after measure_the_save_of_a_250k_bar_run"]
fn measure_dump_or_compare_the_census_runs() {
    let root = census_root();
    let runs_root = root.join("runs.db");
    let scan = vike_runs::scan_runs(&runs_root);
    assert!(!scan.runs.is_empty(), "no census run: {:?}", scan.diagnostics);
    let (mut compared, mut written) = (0, 0);
    for run in &scan.runs {
        let folder = root.join("read").join(&run.run_id);
        let before = folder.is_dir();
        std::fs::create_dir_all(&folder).expect("the run's folder");
        for (name, bytes) in readings(&run.dir, &run.run_id, &runs_root) {
            let path = folder.join(&name);
            if before {
                let was =
                    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert!(
                    census_blind(&was) == census_blind(&bytes),
                    "run {} reads its {name} otherwise than it did",
                    run.run_id
                );
                compared += 1;
            } else {
                std::fs::write(&path, &bytes).expect("a reading");
                written += 1;
            }
        }
        println!("run {}: {}", run.run_id, if before { "compared" } else { "written" });
    }
    println!("readings compared {compared}, written {written}");
}
