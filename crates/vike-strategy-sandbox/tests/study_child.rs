//! The study verb's production route, end to end (owner's rule, 2026-11-15: a research study is a FILE,
//! built, loaded and sandboxed exactly like a strategy file), on the two simple cases the owner chose on
//! 2026-12-09, each a moving-average cross on one symbol. The real builder builds the committed fixture
//! study `ma_cross` (`crates/vike-user-research/tests/fixture_user_data/research/studies/rust/ma_cross/`)
//! into an artifact, a real child process applies the real jail, the real loader opens it, and the
//! backtesthub's own halves run it (`vike_backtesthub::study_sandbox::run_in_child` here, `serve_child` in
//! the child). Each case's outcome must equal the SAME study compiled into this binary and run directly,
//! bit for bit: every metric's bits, every artifact.
//!
//! The study's one backtest is a `HarnessSim` in this process, the route every backtest takes: its
//! strategy FILE, a fixture under `crates/vike-user-research/tests/fixture_user_data/strategies/trend/`
//! (an SMA cross, then an EMA cross), is built by the real builder and run in its own sandboxed
//! `strategy-sandbox backtest` child, and each case must TRADE. No shipped `strategies/**` file is built
//! here: those compile only at the SDK cut. Then a Rhai study, its script sent down to the same child (no
//! artifact, jailed to no file), equal to its direct run, its `print` the run's script output. Last, an artifact
//! that was never built is the loader's refusal.
//!
//! The other committed fixture studies are proven in process, directly and across the study file's two
//! halves, by `crates/vike-user-research/tests/pipeline.rs`.
//!
//! `harness = false`: this binary is ALSO both children. Started as `<this> strategy-sandbox study|backtest
//! <builds> <sha>` (or `study` alone) it runs the crate's real verb (`vike_strategy_sandbox::run`), jail and all, which needs
//! a process with one thread and no descriptor above stderr — a libtest harness has neither.
//!
//! Run with `--ignored` it is the MEASUREMENT [`MEASURE`] instead (`linux::measure_message_cost`), and nothing else;
//! in a lane, release:
//!
//! ```text
//! cargo test --release -p vike-strategy-sandbox --test study_child -- --ignored
//! ```

use std::process::ExitCode;

const NAME: &str = "study_child";
/// The ignored measurement this binary holds: what one big study message costs across the jail.
const MEASURE: &str = "study_message_cost";
/// The build this binary states at both ends of its sandboxed children's pipes, as their parent and as
/// the child (the shipped binary hands in `vike_buildinfo::summary`).
const BUILD: &str = "study_child";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("strategy-sandbox") {
        return vike_strategy_sandbox::run(
            &args[1..],
            vike_backtesthub::strategy_sandbox::serve_child,
            vike_backtesthub::study_sandbox::serve_child,
            BUILD,
        );
    }
    let measure = args.iter().any(|a| a == "--ignored");
    if args.iter().any(|a| a == "--list") {
        println!("{}: test", if measure { MEASURE } else { NAME });
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    return if measure { linux::measure_message_cost() } else { linux::main() };
    #[cfg(not(target_os = "linux"))]
    {
        println!("SKIP: a Rust study file runs only on Linux");
        ExitCode::SUCCESS
    }
}

// The fixture study, compiled into THIS test binary for the direct run each sandboxed run is compared
// with (a test binary; no shipped one compiles a study).
#[cfg(target_os = "linux")]
#[path = "../../vike-user-research/tests/fixture_user_data/research/studies/rust/ma_cross/ma_cross.rs"]
pub mod user_ma_cross;

#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use vike_marketdata::interval::BarInterval;
    use vike_marketdata::interval::TimeUnit;
    use vike_model::SeriesOrigin;
    use vike_model::Venue;

    use vike_backtesthub::harness_sim::HarnessSim;
    use vike_data::{HistoryStore, HistoryStoreMemory, TimestampRange};
    use vike_marketdata::Bar;
    use vike_strategy_builder::render;
    use vike_user_research::{StudyContext, StudyError, StudyOutcome};

    /// The committed fixture tree: the study folders under `research/studies/rust/`, the strategy files
    /// under `strategies/`.
    const FIXTURES: &str = "../vike-user-research/tests/fixture_user_data";
    const TIER: &str = "research/studies/rust";

    pub(crate) fn main() -> ExitCode {
        // This binary plays the hub: the boot's step 0 first, so no descriptor it inherited (CI's runner
        // hands it two pipes) reaches the study process, which would refuse it.
        let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
        if let Err(why) = vike_sandbox::probe() {
            println!("SKIP: this box cannot apply the jail ({why}); nothing to prove here");
            return ExitCode::SUCCESS;
        }
        let builds = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("study-child-builds");
        // A strategy file a study's backtest names is built as the composition root has it built: by
        // the builder, into the folder the backtest's sandboxed child finds it in.
        let strategy_builds = vike_backtesthub::studio_run::strategy_files_dir();
        vike_backtesthub::strategy_sandbox::use_build(super::BUILD.to_string());
        vike_backtesthub::strategy_sandbox::use_builder(Box::new(move |path, text, _sdk| {
            let artifact = render::build_strategy_file(
                text,
                path,
                &strategy_builds,
                &workspace(),
                &cargo(),
                &render::child_env(&std::env::vars().collect()),
                render::Profile::of_this_binary(),
                &render::CargoHomePin::disabled(),
            )
            .map_err(|e| e.to_string())?;
            let sha = artifact.file_stem().map(|s| s.to_string_lossy().into_owned());
            let sha256 = sha.ok_or_else(|| format!("{} names no sha", artifact.display()))?;
            // The builder's answer: the artifact's path under the builds directory (decision 0296).
            let artifact = relative_artifact(&artifact, &strategy_builds);
            Ok(vike_backtesthub::strategy_sandbox::BuiltFile { sha256, artifact, cpu_ms: 0 })
        }));
        let study = build("ma_cross", &builds);

        // The backtest reads the strategy file under the fixture tree's `strategies/`, never the shipped one.
        let ctx = || {
            let (store, window) = zigzag_store();
            let sim = HarnessSim::new(vike_strategy::file::scan::StrategyRoots::mine_only(
                fixtures().join("strategies"),
            ));
            StudyContext::new(store, window, scratch()).with_sim(Arc::new(sim))
        };
        let me = std::env::current_exe().expect("this binary's path");
        for file in ["trend/sma_cross.rs", "trend/ema_cross.rs"] {
            let recipe = format!(
                "venue = \"binance\"\nsymbol = \"{SYMBOL}\"\ninterval = \"1m\"\nfile = \"{file}\"\n\
                 fast = 2\nslow = 5\n"
            );
            let params: toml::Value = toml::from_str(&recipe).expect("a recipe");
            let direct = super::user_ma_cross::run(&ctx(), &params);
            let sandboxed = vike_backtesthub::study_sandbox::run_in_child(
                &me,
                &builds,
                &study,
                &ctx(),
                &params,
            );
            println!("ok: ma_cross [{}]: {}", recipe.replace('\n', " "), same(&direct, &sandboxed));
            // The case must TRADE, not refuse the same way twice.
            let trades = sandboxed.as_ref().ok().and_then(|o| o.metric_value("trades"));
            assert!(trades.is_some_and(|t| t > 0.0), "{file} must trade: {sandboxed:?}");
        }

        // A Rhai study (decision 0284's amendment of 2026-12-10): its script sent down to the same child, jailed to
        // no file, which compiles and runs it; equal to its direct run, and what it printed reaches the reason
        // pipe, so the run's script output.
        let script = "fn run(ctx, params) {\n    let bars = ctx.bars(\"binance\", \"BTCUSDT\", \"1m\");\n    \
                      print(\"bars: \" + bars.len());\n    let out = outcome();\n    \
                      out.metric(\"n_bars\", bars.len());\n    return out;\n}\n";
        let params: toml::Value = toml::from_str("").unwrap();
        let direct = vike_study_runner::rhai_study::RhaiStudy::new("bars", script)
            .and_then(|study| study.run(&ctx(), &params));
        let printed = vike_rhai::ScriptOutput::default();
        let jailed = printed.capture(|| {
            vike_backtesthub::study_sandbox::run_rhai_in_child(&me, "bars", script, &ctx(), &params)
        });
        println!("ok: a Rhai study, jailed: {}", same(&direct, &jailed));
        let bars = jailed.as_ref().ok().and_then(|o| o.metric_value("n_bars"));
        assert!(bars.is_some_and(|n| n > 0.0), "it read the bars: {jailed:?}");
        let printed = String::from_utf8(printed.file_bytes().unwrap_or_default()).unwrap();
        let line = format!("bars: {}", bars.unwrap_or_default());
        assert!(printed.contains(&line), "its print is the run's script output: {printed:?}");

        // An artifact that was never built: the loader's refusal, as the study's error, and no run.
        let missing = vike_backtesthub::study_sandbox::run_in_child(
            &me,
            &builds,
            &format!("sdk-dev/00000000/{}.so", "0".repeat(64)),
            &ctx(),
            &toml::from_str("").unwrap(),
        );
        match missing {
            Err(StudyError::Study(why)) if why.contains("could not be loaded") => {
                println!("ok: an unbuilt study is refused: {why}");
            }
            other => panic!("an unbuilt study must be the loader's refusal, got {other:?}"),
        }
        println!("{}: ok", super::NAME);
        ExitCode::SUCCESS
    }

    /// One artifact of the measurement: 16 MiB less a page, so sixteen of them and their framing stay under the
    /// 256 MiB a study may hand its host in one message (`vike_backtesthub::study_sandbox`'s `MAX_STUDY_MESSAGE`).
    const PART: usize = 4095 << 12;

    /// **MEASURED: what one big study message costs across the jail** (the research-cloud plan's row 6.3 set
    /// `MAX_STUDY_MESSAGE`). A Rhai study in the real jailed child (`run_rhai_in_child`, this binary its program)
    /// returns 0, 16, 64 or 256 MiB of text artifacts, [`PART`] bytes each, so its finished answer crosses the channel
    /// as one message that this process, playing the hub, reads and decodes. Per size, one line: the run's wall time
    /// (spawn, jail, the script, the message, the decode), this process's peak resident growth over the run (`VmHWM`
    /// reset through `/proc/self/clear_refs`, over the resident set before) and the child's peak resident set (its
    /// `VmHWM`, sampled from here every millisecond: the jailed child reads no `/proc`).
    pub(crate) fn measure_message_cost() -> ExitCode {
        let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
        if let Err(why) = vike_sandbox::probe() {
            println!("SKIP: this box cannot apply the jail ({why}); nothing to measure here");
            return ExitCode::SUCCESS;
        }
        let me = std::env::current_exe().expect("this binary's path");
        let params: toml::Value = toml::from_str("").expect("an empty recipe");
        for mib in [0, 16, 64, 256] {
            let parts = mib / 16;
            // `pad` makes 4095 bytes and twelve doublings make the part ([`PART`]): no per-byte loop in the script.
            let script = format!(
                "fn run(ctx, params) {{\n    let out = outcome();\n    for i in 0..{parts} {{\n        \
                 let s = \"\";\n        s.pad(4095, 'x');\n        for k in 0..12 {{ s += s; }}\n        \
                 out.artifact(\"part\" + i + \".txt\", s);\n    }}\n    return out;\n}}\n"
            );
            let (store, window) = zigzag_store();
            let ctx = StudyContext::new(store, window, scratch());
            let reset = std::fs::write("/proc/self/clear_refs", "5").is_ok();
            let before = status_kib("self", "VmRSS:");
            let done = AtomicBool::new(false);
            let started = Instant::now();
            let (outcome, child_peak) = std::thread::scope(|scope| {
                let sampler = scope.spawn(|| children_peak_kib(&done));
                let outcome = vike_backtesthub::study_sandbox::run_rhai_in_child(
                    &me,
                    "message_cost",
                    &script,
                    &ctx,
                    &params,
                );
                done.store(true, Ordering::Relaxed);
                (outcome, sampler.join().expect("the sampler"))
            });
            let took = started.elapsed();
            let hub_peak = status_kib("self", "VmHWM:");
            let outcome = outcome.unwrap_or_else(|e| panic!("{mib} MiB: {e}"));
            let bytes: usize = outcome.artifacts().iter().map(|(_, body)| body.len()).sum();
            assert_eq!(bytes, parts * PART, "{mib} MiB: every byte came back");
            println!(
                "MEASURE {}: {mib} MiB ({bytes} B of artifacts) | wall {took:?} | hub peak +{:.1} MiB over {:.1} \
                 MiB resident (peak reset: {reset}) | child peak {:.1} MiB",
                super::MEASURE,
                hub_peak.saturating_sub(before) as f64 / 1024.0,
                before as f64 / 1024.0,
                child_peak as f64 / 1024.0,
            );
        }
        ExitCode::SUCCESS
    }

    /// `field` of `/proc/<process>/status` (`self`, or a pid), in KiB; 0 when it cannot be read.
    fn status_kib(process: &str, field: &str) -> u64 {
        let status = std::fs::read_to_string(format!("/proc/{process}/status")).unwrap_or_default();
        let line = status.lines().find(|l| l.starts_with(field)).unwrap_or_default();
        line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// The highest `VmHWM` (KiB) any child of this process showed, every millisecond until `done`: its children are
    /// listed per thread (`/proc/self/task/<tid>/children`), and a child's `status` reads from here though it is jailed.
    fn children_peak_kib(done: &AtomicBool) -> u64 {
        let mut peak = 0;
        while !done.load(Ordering::Relaxed) {
            let tasks = std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten();
            for children in
                tasks.filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
            {
                for pid in children.split_whitespace() {
                    peak = peak.max(status_kib(pid, "VmHWM:"));
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        peak
    }

    /// The checkout this test builds against.
    fn workspace() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// The committed fixture tree.
    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURES)
    }

    /// The `cargo` a nested build runs.
    fn cargo() -> String {
        std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string())
    }

    /// The study folder `name` built with the production builder, this binary's profile; its sha.
    fn build(name: &str, builds: &Path) -> String {
        let workspace = workspace();
        let folder = fixtures().join(TIER).join(name);
        let mut files: Vec<(String, String)> = std::fs::read_dir(&folder)
            .unwrap_or_else(|e| panic!("{}: {e}", folder.display()))
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "rs"))
            .map(|p| {
                let file = p.file_name().unwrap().to_string_lossy().into_owned();
                (file, std::fs::read_to_string(&p).unwrap())
            })
            .collect();
        files.sort();
        let cargo = cargo();
        let env = render::child_env(&std::env::vars().collect());
        let (artifact, sha) = render::build_study_file(
            name,
            &files,
            builds,
            &workspace,
            &cargo,
            &env,
            render::Profile::of_this_binary(),
            &render::CargoHomePin::disabled(),
        )
        .unwrap_or_else(|e| panic!("the study template must build {name}:\n{e}"));
        println!("built {name}: {} (sha256 {sha})", artifact.display());
        relative_artifact(&artifact, builds)
    }

    /// `artifact` relative to `builds`, `/`-separated: the builder's answer a hub hands its sandboxed
    /// child (`sdk-N/<folder>/<sha256>.so`, decision 0296).
    fn relative_artifact(artifact: &Path, builds: &Path) -> String {
        let relative = artifact.strip_prefix(builds).expect("the artifact lies under its builds");
        relative.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/")
    }

    /// The direct run and the sandboxed one, compared: the same outcome (every metric's BITS, every
    /// artifact) or the same refusal (variant and words). What they were, in a line.
    fn same(
        direct: &Result<StudyOutcome, StudyError>,
        sandboxed: &Result<StudyOutcome, StudyError>,
    ) -> String {
        match (direct, sandboxed) {
            (Ok(a), Ok(b)) => {
                let bits = |o: &StudyOutcome| -> Vec<(String, u64)> {
                    o.metrics().iter().map(|(n, v)| (n.clone(), v.to_bits())).collect()
                };
                assert_eq!(bits(a), bits(b), "the metrics, bit for bit");
                assert_eq!(a.artifacts(), b.artifacts(), "the artifacts, byte for byte");
                // The known part (its best point, its catalog metrics, its notes), across the child's pipe too.
                let known = |o: &StudyOutcome| {
                    format!(
                        "{:?} {:?} {:?} {:?}",
                        o.best_point(),
                        o.top_points(),
                        o.catalog_metrics(),
                        o.notes()
                    )
                };
                assert_eq!(known(a), known(b), "the known part, as it was recorded");
                format!(
                    "{} metric(s), {} artifact(s), identical",
                    a.metrics().len(),
                    a.artifacts().len()
                )
            }
            (Err(a), Err(b)) => {
                assert_eq!(format!("{a:?}"), format!("{b:?}"), "the same refusal");
                format!("the same refusal: {a}")
            }
            _ => panic!("the two runs disagree: directly {direct:?}, sandboxed {sandboxed:?}"),
        }
    }

    const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Binance);
    const SYMBOL: &str = "BTCUSDT";

    /// Sixty one-minute bars of `SYMBOL` zigzagging between 95 and 105 (the close steps by 7 modulo 11),
    /// so a fast average crosses a slow one again and again; the window over them.
    fn zigzag_store() -> (Arc<dyn HistoryStore + Send + Sync>, TimestampRange) {
        let store = HistoryStoreMemory::new();
        let bars: Vec<Bar> = (0..60_i64)
            .map(|i| {
                vike_marketdata::test_support::flat_bar_unit_volume_on(
                    SYMBOL,
                    60_000 * i,
                    100.0 + ((i * 7) % 11) as f64 - 5.0,
                )
            })
            .collect();
        store
            .append_bars(
                VENUE,
                SYMBOL,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &bars,
                Some("fixture"),
            )
            .unwrap();
        (Arc::new(store), TimestampRange::of(0, 60_000 * 59))
    }

    /// A path the study may be handed as its scratch: the parent's; the jailed study cannot write it.
    fn scratch() -> PathBuf {
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("study-child-scratch")
    }
}
