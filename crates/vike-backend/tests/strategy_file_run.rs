//! **THE JOIN, proved through the production route, which is a sandboxed child now.** A request naming a
//! real `.rs` strategy FILE (a profile's `[strategy] file`, which a Studio Run sends too) reaches a REAL
//! hub over its wire; the hub reads the file in its `strategies/` folder and routes the run to
//! `vike-backend strategy-sandbox backtest <builds> <sha256>` (this package's own binary); the child jails
//! itself, loads the artifact the builder made of that file's text, runs the request, and the answer trades.
//!
//! # Why this file exists rather than another hand-wired proof
//!
//! `docs/decisions/0082-the-plugin-mechanism-lands-without-the-feature.md` names the shape this test
//! refuses to repeat: a test that does the wiring BY HAND proves the two mechanisms agree while production
//! has no route to either. So nothing here loads a strategy file: the ONLY way the file reaches the engine
//! is the hub's own route (`vike_backtesthub::strategy_sandbox`) and the child's own load
//! (`crates/vike-strategy-sandbox/src/lib.rs`), and
//! [`this_file_reaches_the_strategy_file_only_through_the_production_route`] holds that. The artifact
//! half is the production builder (`vike_strategy_builder::render::build_strategy_file`).
//!
//! The by-hand in-process run a parity needs is `tests/strategy_sandbox_backtest.rs`'s, a separate file,
//! so this one keeps its property. It moved here from `vike-backtesthub` (plan 2b): the child is the
//! `vike-backend` binary, which only this package's tests can run.
//!
//! # ⚠ THE ONE STEP THIS FILE CANNOT EXERCISE, NAMED RATHER THAN LEFT TO BE FOUND
//!
//! **The CROSS-UNIT hand-off.** On a real box the builder is one unit writing its build folder under
//! `<root>/user_data/strategy-builds` and the backtesthub another reading it; here one process stages the
//! artifact with `std::fs::copy` where the hub's OWN resolver looks (`strategy_files_dir()`). The
//! writer's half is gated where the deploy files can be read:
//! `crates/vike-ops/tests/container_deploy/deploy_layout_gate/strategy_file_and_profile.rs`'s
//! `every_shipped_strategy_file_artifact_dir_is_one_spelling`.
//!
//! # One `#[test]` for the phases, on purpose
//!
//! The hub resolves its artifact directory from the PROCESS's working directory, which is process-global;
//! under the plain runner every `#[test]` of one binary shares a process. So the phases run in order in
//! one test.
//!
//! ```text
//! LANE=the build runner MSYS_NO_PATHCONV=1 just the CI box <branch> cargo test -p vike-backend --test strategy_file_run
//! ```
#![cfg(all(feature = "vike-strategy-sandbox", target_os = "linux"))]

#[path = "support/strategy_file.rs"]
mod strategy_file;

use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use vike_backtesthub::backtesthub_server::RunLimits;
use vike_backtesthub_client::job::{JobStateWire, JobWire};
use vike_backtesthub_client::proto::{Request, Response};
use vike_hub_protocol::frame::{read_frame_raw, write_frame};
use vike_hub_protocol::hash::sha256_hex;

use strategy_file::{
    FILE, SOURCE, ask, build_the_artifact, enter_a_project_holding, file_profile, profile_of,
    sandbox_children, sandbox_children_once_reaped, seeded_store, use_the_multicall_as_the_sandbox,
};

/// A Studio Run of `file` at `params_toml`: the SUMMARIZED `RunBacktest` of its profile, what a Studio Run sends
/// (the research-cloud plan's row 5.4).
fn run_file(file: &str, params_toml: &str) -> Request {
    Request::Summarized(Box::new(Request::RunBacktest(profile_of(file, params_toml, ""))))
}

/// [`run_file`] of [`FILE`] at `every`.
fn run(every: i64) -> Request {
    Request::Summarized(Box::new(Request::RunBacktest(file_profile(every, 0, ""))))
}

#[test]
fn a_strategy_file_request_runs_through_the_hub_and_its_sandboxed_child() {
    // This test plays the hub, so it runs the boot's step 0 first, as a root does: no descriptor it
    // inherited (CI's runner hands it a pipe) reaches the strategy process, which would refuse it.
    let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
    // ---- phase 0: build the artifact with the REAL builder, stage file and artifact ----------------
    let artifact = build_the_artifact();
    let sha = sha256_hex(SOURCE.as_bytes());
    assert_eq!(
        artifact.file_name().and_then(|n| n.to_str()),
        Some(format!("{sha}.so").as_str()),
        "the builder's artifact is named by the text's sha256"
    );
    let (_project, strategies, restore) = enter_a_project_holding(&artifact);
    use_the_multicall_as_the_sandbox();
    let address =
        vike_backtesthub::test_support::spawn_hub_over(seeded_store(400), strategies.clone());

    // ---- phase 1: THE JOIN — a full Run over the wire, exactly as a Studio Run reaches it ------------
    let dense = match ask(address, &run(5)) {
        Response::RunSummary(r) => r,
        other => panic!("a strategy file with a built artifact must RUN: {other:?}"),
    };
    assert!(!dense.curve.is_empty(), "the file ran over the slice");
    assert!(
        dense.n_trades > 0,
        "the file must TRADE — a loaded-but-inert file (a null handle from a params parse failure) \
         produces exactly this shape with no trade"
    );
    assert_eq!(dense.strategy_sha256, sha, "the result records the file's sha256");
    assert!(sandbox_children_once_reaped().is_empty(), "no child outlives the run it served");

    // ---- phase 2: the params table genuinely crossed the C-ABI, inside the child --------------------
    let sparse = match ask(address, &run(40)) {
        Response::RunSummary(r) => r,
        other => panic!("the same file with other params must run: {other:?}"),
    };
    assert!(
        sparse.n_trades < dense.n_trades,
        "a larger `every` must trade less: {} at 40 vs {} at 5",
        sparse.n_trades,
        dense.n_trades
    );

    // ---- phase 3: the SEARCH door reaches the same artifact, every point in the one child -----------
    let sweep = Request::RunParamscanProfile {
        profile_toml: file_profile(40, 0, "\n[paramscan]\nevery = [5, 40]\n"),
        rank_by: None,
        search: None,
    };
    let report: serde_json::Value = match ask(address, &sweep) {
        Response::ParamscanReport(report) => {
            serde_json::from_str(&report.whole_text().expect("its document"))
                .expect("a search's report")
        }
        other => panic!("the search door must run a strategy file: {other:?}"),
    };
    let trades_at = |every: i64| {
        report["rows"]
            .as_array()
            .expect("its rows")
            .iter()
            .find(|row| row["overrides"] == serde_json::json!([["every", every]]))
            .and_then(|row| row["report"]["n_trades"].as_u64())
            .expect("the point")
    };
    assert!(
        trades_at(40) < trades_at(5),
        "a sweep point's override must reach the file's params table: every=5 traded {}, every=40 {}",
        trades_at(5),
        trades_at(40)
    );

    // ---- phase 4: a PROFILE verb routes the same way (`[strategy] file`) ------------------------------
    let profile = format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\ninterval = \"1m\"\n\
         from = \"0\"\nto = \"100000000\"\n\n[account]\ninitial_capital = 100000.0\n\n[strategy]\nfile = \
         \"{FILE}\"\n[strategy.params]\nevery = 5\n"
    );
    match ask(address, &Request::RunBacktest(profile)) {
        Response::Report(report) => {
            let json = report.whole_text().expect("its document");
            assert!(json.contains(&sha), "the report records the file's sha256: {json}")
        }
        other => panic!("a profile naming a .rs file must run in the child: {other:?}"),
    }

    // ---- phase 5: the refusals, in their own words ---------------------------------------------------
    // A file the builder never built has no artifact: the loader's refusal, from the child, names the build.
    let unbuilt = "other/unbuilt.rs";
    std::fs::write(
        strategies.join(unbuilt),
        format!("{SOURCE}\n// edited: a new text, no build\n"),
    )
    .expect("write an unbuilt file");
    match ask(address, &run_file(unbuilt, "")) {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: m, .. }) => {
            assert!(m.starts_with("strategy: "), "a strategy error: {m}");
            assert!(m.contains("build"), "it tells the author to build it: {m}");
        }
        other => panic!("a file with no artifact behind it must not produce a run: {other:?}"),
    }
    // A key the file's header does not declare is the HUB's read refusing it, before any child.
    match ask(address, &run_file(FILE, "fast = 3\n")) {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: m, .. }) => {
            assert!(m.contains("fast"), "the refusal names the key: {m}")
        }
        other => panic!("an undeclared key must be refused: {other:?}"),
    }

    // ---- phase 6: a CANCELLED job KILLS its child, mid-engine ------------------------------------
    // 400 bars at 50 ms each is 20 s of run. A closed connection stops no run (decision 0078's amendment of
    // 2026-12-10): the run is a job, cancelled by its id from another connection once its child is seen running.
    let job = match ask(
        address,
        &Request::SubmitJob(Box::new(Request::RunBacktest(file_profile(5, 50, "")))),
    ) {
        Response::Job(job) => job.job,
        other => panic!("a submit answers its job: {other:?}"),
    };
    let seen = Instant::now();
    while sandbox_children().is_empty() {
        assert!(seen.elapsed() < Duration::from_secs(20), "the slow run's child never appeared");
        std::thread::sleep(Duration::from_millis(20));
    }
    match ask(address, &Request::CancelJob { job }) {
        Response::Job(_) => {}
        other => panic!("a cancel answers its job: {other:?}"),
    }
    let cancelled = Instant::now();
    while !sandbox_children().is_empty() {
        assert!(
            cancelled.elapsed() < Duration::from_secs(5),
            "the child of a cancelled job must be killed, not left to finish its 20 s run"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("cancel: the child was gone {:?} after its job was cancelled", cancelled.elapsed());

    // ---- phase 7: a file NEVER built runs on its FIRST request: the hub asks the builder and waits ----
    // The builder here is the production build function behind the hub's builder door (the deployed one
    // is the same function behind the builder service's socket, `vike_strategy_builder::client::build_file`).
    // Installed only now: phase 5 proved a hub WITHOUT a builder refuses an unbuilt file.
    let builds = vike_backtesthub::studio_run::strategy_files_dir();
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&asked);
    vike_backtesthub::strategy_sandbox::use_builder(Box::new(move |path, text, _sdk| {
        counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let artifact = strategy_file::build_text(path, text)?;
        strategy_file::stage(&artifact, &builds);
        // The builder's answer: the artifact's path under the builds directory (decision 0296).
        let parts: Vec<String> =
            artifact.iter().rev().take(3).map(|part| part.to_string_lossy().into_owned()).collect();
        let relative = parts.into_iter().rev().collect::<Vec<_>>().join("/");
        Ok(vike_backtesthub::strategy_sandbox::BuiltFile {
            sha256: sha256_hex(text.as_bytes()),
            artifact: relative,
            cpu_ms: 0,
        })
    }));
    let fresh = "other/fresh.rs";
    let fresh_text = format!("{SOURCE}\n// fresh: a text no build has seen\n");
    std::fs::write(strategies.join(fresh), &fresh_text).expect("write a never-built file");
    match ask(address, &run_file(fresh, "every = 5\n")) {
        Response::RunSummary(r) => {
            assert!(r.n_trades > 0, "the never-built file ran on its first request");
            assert_eq!(r.strategy_sha256, sha256_hex(fresh_text.as_bytes()));
        }
        other => panic!("a never-built file must be built, then run: {other:?}"),
    }
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "the hub asked the builder once"
    );
    // A file that does not compile: the builder's diagnostics are the run's answer, and no child starts.
    let broken = "other/broken.rs";
    std::fs::write(strategies.join(broken), format!("{SOURCE}\nfn broken( {{\n"))
        .expect("write a broken file");
    match ask(address, &run_file(broken, "")) {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: m, .. }) => {
            assert!(m.contains("could not be built"), "{m}")
        }
        other => panic!("a file that does not build must not run: {other:?}"),
    }
    assert!(sandbox_children().is_empty(), "no child started for the broken file");
    // A file whose own `refuse` refuses its params: the run answers the refusal in the file's words, built
    // and loaded but never created, so nothing is planned or read (a file needing a series with no source).
    let refusing = "other/refusing.rs";
    let reason = "needs a series no source carries";
    let refusing_text = format!(
        "{SOURCE}\npub fn refuse(_params: &vike_model::params::Params) -> Option<String> {{\n    \
         Some(\"{reason}\".to_string())\n}}\n"
    );
    std::fs::write(strategies.join(refusing), &refusing_text).expect("write a refusing file");
    match ask(address, &run_file(refusing, "")) {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: m, .. }) => {
            assert!(m.contains(reason), "{m}")
        }
        other => panic!("a file that refuses its params must not run: {other:?}"),
    }

    // ---- phase 8: what a run COST, read off its child where it is reaped (u26), is its job's ------------------
    let costed = submit(address, Request::RunBacktest(file_profile(5, 0, "")));
    let seen = Instant::now();
    // Wait for the END and for its child's REAP: a job's CPU is shown while it runs too (compute-units PR-1), and an
    // answered run's child is reaped after the answer (`strategy_sandbox::relay`'s `reap_later`), so with no cgroup of
    // its own the child's peak is charged a moment after `Done`.
    let cost = loop {
        let now = status(address, &costed);
        if now.state.ended() && now.peak_rss_bytes.is_some_and(|bytes| bytes > 0) {
            break now;
        }
        assert!(seen.elapsed() < Duration::from_secs(60), "its child never charged: {now:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(cost.state, JobStateWire::Done);
    assert!(cost.cpu_ms.is_some(), "the run's cost, read off its child: {cost:?}");
    assert!(cost.peak_rss_bytes.is_some_and(|bytes| bytes > 1 << 20), "its child's peak: {cost:?}");
    println!("cost: {:?} ms of CPU, {:?} bytes at peak", cost.cpu_ms, cost.peak_rss_bytes);

    // ---- phase 9: a LIMITED hub: one run at a time, 4 GiB of address space a child, 5 s a run -------------------
    let limits = RunLimits {
        runs_at_once: 1,
        child_address_space_bytes: Some(4 << 30),
        deadline: Duration::from_secs(5),
    };
    let limited = vike_backtesthub::test_support::spawn_hub_limited(
        seeded_store(400),
        strategies.clone(),
        limits,
    );
    // A run of 20 s holds the one slot; the job behind it WAITS, first in the queue.
    let started = Instant::now();
    let slow = submit(limited, Request::RunBacktest(file_profile(5, 50, "")));
    let behind = submit(limited, Request::RunBacktest(file_profile(40, 0, "")));
    let waiting = status(limited, &behind);
    assert_eq!((waiting.state, waiting.queue_position), (JobStateWire::Queued, Some(1)));
    // Past its deadline the slow run's child is KILLED and its job answers the deadline; the one behind then runs.
    match result_of(limited, &slow) {
        Response::Refused(f) => assert_eq!(f.id, "backtest.job.deadline", "{f:?}"),
        other => panic!("a run past its deadline answers it: {other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(15), "killed at its deadline, not run out");
    assert_eq!(status(limited, &slow).state, JobStateWire::Failed);
    match result_of(limited, &behind) {
        Response::Report(report) => {
            let json = report.whole_text().expect("its document");
            assert!(json.contains("\"n_trades\""), "the waiting job ran: {json}")
        }
        other => panic!("the job behind a stopped one runs: {other:?}"),
    }
    assert!(sandbox_children_once_reaped().is_empty(), "no child outlives its job");
    // A file that asks for more memory than its run's cap: its child's allocation is refused and it dies; the job
    // answers the cap, and the hub goes on. Built first, so the build is not the run's.
    let hog = "other/hog.rs";
    let hog_text = SOURCE.replace(
        "self.seen += 1;",
        "self.seen += 1;\n        std::hint::black_box(vec![0u8; 6usize << 30]);",
    );
    assert_ne!(hog_text, SOURCE, "the hog allocates on its first bar");
    std::fs::write(strategies.join(hog), &hog_text).expect("write the hog");
    strategy_file::build_text(hog, &hog_text).expect("the hog builds");
    let hog_run = Request::RunBacktest(file_profile(5, 0, "").replace(FILE, hog));
    match ask(limited, &hog_run) {
        Response::Refused(f) => assert_eq!(f.id, "backtest.job.memory", "{f:?}"),
        other => panic!("a child past its memory cap fails its job: {other:?}"),
    }
    match ask(limited, &Request::RunBacktest(file_profile(5, 0, ""))) {
        Response::Report(report) => {
            let json = report.whole_text().expect("its document");
            assert!(json.contains("\"n_trades\""), "a run's report: {json}");
        }
        other => panic!("the hub goes on after a child hit its cap: {other:?}"),
    }

    std::env::set_current_dir(restore).expect("restore the working directory");
}

/// Submit `run` to the backtesthub at `address`: its job's id.
fn submit(address: SocketAddr, run: Request) -> String {
    match ask(address, &Request::SubmitJob(Box::new(run))) {
        Response::Job(job) => job.job,
        other => panic!("a submit answers its job: {other:?}"),
    }
}

/// The job `job` as `JobStatus` states it.
fn status(address: SocketAddr, job: &str) -> JobWire {
    match ask(address, &Request::JobStatus { job: job.to_string() }) {
        Response::Job(status) => status,
        other => panic!("a status answers its job: {other:?}"),
    }
}

/// The job `job`'s answer, `JobResult`'s last frame after its progress frames.
fn result_of(address: SocketAddr, job: &str) -> Response {
    let mut stream = TcpStream::connect(address).expect("dial the backtesthub");
    write_frame(&mut stream, &Request::JobResult { job: job.to_string() }).expect("ask its result");
    loop {
        let body = read_frame_raw(&mut stream).expect("a frame");
        match serde_json::from_slice(&body).expect("decode the frame") {
            Response::Progress(_) => {}
            answer => return answer,
        }
    }
}

/// **The structural property this file rests on, GATED rather than claimed**: nothing here (or in the
/// support module it shares) loads a strategy file or installs one by hand, so the only route to a
/// running file is the production one. It reads its own source and the support module's through
/// `include_str!`; comment lines are dropped, because the header NAMES what it forbids.
#[test]
fn this_file_reaches_the_strategy_file_only_through_the_production_route() {
    // Each needle is ASSEMBLED FROM HALVES: spelled whole, it would sit in this file's own code region.
    let banned: Vec<String> = [
        ("vike_rust", "_strategy"),
        ("StrategyFile", "Host"),
        ("Strategy", "VTableAbi"),
        ("loader", "::load"),
        ("loaded_file", "_builder"),
        ("answer_in_this", "_process"),
    ]
    .iter()
    .map(|(a, b)| format!("{a}{b}"))
    .collect();
    // Each file's floor witness is a call its code really makes, assembled from halves like the needles.
    for (file, src, witness) in [
        (
            "strategy_file_run.rs",
            include_str!("strategy_file_run.rs"),
            format!("{}{}", "spawn_hub", "_over("),
        ),
        (
            "support/strategy_file.rs",
            include_str!("support/strategy_file.rs"),
            format!("{}{}", "CargoHomePin", "::disabled()"),
        ),
    ] {
        let code: String = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in &banned {
            assert!(
                !code.contains(needle.as_str()),
                "`{file}` names `{needle}` in CODE: its proof is that the only route to a running \
                 strategy file is the hub's sandbox route (docs/decisions/0082)"
            );
        }
        // The floor: the scan sees code.
        assert!(code.contains(&witness), "`{file}`: the scan found no code");
    }
    let comment_only = format!("{}{}", "THE ONE STEP THIS FILE", " CANNOT EXERCISE");
    assert!(
        !include_str!("strategy_file_run.rs")
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .any(|l| l.contains(&comment_only)),
        "the comment filter kept the doc header"
    );
}
