//! The parts of the answer from a saved run that need no child (`super`'s module doc): the key's `name` rule, the
//! nondeterminism rule, which saved run a lookup finds, what the saver keeps, and how an answer says where it came
//! from. The answer itself, through a real sandboxed child, is `crates/vike-backend/tests/strategy_file_from_saved.rs`'s.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;
use vike_backtest::run::StrategySource;
use vike_backtesthub_client::document::RunSummaryDocument;
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::report::{ANSWERED_FROM_KEY, ReportKindWire};
use vike_backtesthub_client::summary::{MetricWord, RunSummaryWire};
use vike_backtesthub_client::test_support::explained_data_plan;
use vike_config::tariffs::{QuotaPeriod, Tariff};
use vike_data::HistoryStore;
use vike_datahub_client::proto::build_feature;
use vike_runs::{INPUT_KEY, InputKey, Sha256};

use super::{
    AnswersFromSaved, Capped, KEPT_ANSWER_KEY, KEPT_ANSWER_MAX_BYTES, Kept, KeptForm, KeptReply,
    KeptStored, Reusable, Shared, datahub_identity, keep_into, kept_answer, marked, newest_keyed,
    nondeterministic, parsed_profile,
};
use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::jobs::{Job, running_as};
use crate::backtesthub_server::quota::{Quota, UNITS_FILE};
use crate::backtesthub_server::saved_run::MintedRun;
use crate::scratch_runs::ScratchRuns;
use crate::strategy_sandbox::RustRun;
use crate::strategy_sandbox::witness::ReadWitnesses;

const PROFILE: &str = "# a run\nname = \"momentum, 5\"\n\n[data]\nvenue = \"binance\"\n\n[strategy]\n\
                       file = \"trend/momentum.rs\"\nname = \"a table's own name\"\n";

/// `profile`'s request as the key holds it ([`parsed_profile`]), encoded as the key encodes it, and its name.
fn keyed(profile: &str) -> (String, Option<Option<String>>) {
    let mut request = Request::RunBacktest(profile.to_string());
    let name = parsed_profile(&mut request);
    (serde_json::to_string(&request).expect("a request encodes"), name)
}

/// **The key holds the PARSED profile, not the text** (u20 of the research-cloud plan): its top-level `name` is taken
/// out and nothing else, and two texts that parse to one profile (another spacing, key order, comments, name) key
/// alike, whoever wrote them; any other value keys apart.
#[test]
fn two_texts_that_parse_to_one_profile_are_one_key_and_only_the_top_level_name_is_left_out() {
    let (request, name) = keyed(PROFILE);
    assert_eq!(name, Some(Some("momentum, 5".to_string())));
    assert!(request.contains("a table's own name"), "a table's key is the profile's: {request}");
    assert!(!request.contains("momentum, 5"), "the top-level name is not keyed: {request}");
    // The same profile as another writer sends it: its tables and keys in another order, spaced and commented
    // otherwise, the name quoted, renamed or absent.
    for same in [
        "[strategy]\nname = \"a table's own name\"\nfile = \"trend/momentum.rs\"\n[data]\nvenue=\"binance\"\n",
        "\"name\" = \"another\"\n[data] # the venue\n  venue = 'binance'\n[strategy]\n\
         file = \"trend/momentum.rs\"   \nname = \"a table's own name\"\n",
        "data = { venue = \"binance\" }\nstrategy = { file = \"trend/momentum.rs\", name = \"a table's own name\" }\n",
    ] {
        assert_eq!(keyed(same).0, request, "{same}");
    }
    assert_ne!(keyed(&PROFILE.replace("binance", "bybit")).0, request);
    assert_ne!(keyed(&PROFILE.replace("a table's own name", "x")).0, request);
    // Values JSON would write alike stay apart: a NaN and an infinity, an integer and a float.
    assert_ne!(keyed("[account]\nx = nan\n").0, keyed("[account]\nx = inf\n").0);
    assert_ne!(keyed("[account]\nx = 1\n").0, keyed("[account]\nx = 1.0\n").0);
    // A name that is no string stays keyed, as a key it is; an unnamed profile names none.
    assert_eq!(keyed("name = 5\n[data]\n").1, Some(None));
    assert_ne!(keyed("name = 5\n[data]\n").0, keyed("name = 6\n[data]\n").0);
    assert_eq!(keyed("[data]\n").1, Some(None));
    // A text that does not parse is keyed as sent, and a request with no profile has none.
    let unparsed = Request::RunBacktest("[data\n".to_string());
    assert_eq!(keyed("[data\n"), (serde_json::to_string(&unparsed).unwrap(), Some(None)));
    assert_eq!(parsed_profile(&mut Request::Ping), None);
    // A summarized run keys the profile it wraps.
    let mut summarized = Request::Summarized(Box::new(Request::RunBacktest(PROFILE.to_string())));
    assert_eq!(parsed_profile(&mut summarized), name);
    let Request::Summarized(inner) = summarized else { panic!("still summarized") };
    assert_eq!(serde_json::to_string(&inner).unwrap(), request);
}

#[test]
fn a_strategy_naming_the_clock_randomness_a_hash_map_or_a_thread_is_never_answered_from_saved() {
    let file =
        |code: &str| format!("//! A strategy: random walks and HashMaps in its docs.\n{code}\n");
    assert_eq!(
        nondeterministic(&file("let x = bar.close * 2.0;")),
        None,
        "its comments are not code"
    );
    for (code, named) in [
        ("let t = std::time::SystemTime::now();", "SystemTime"),
        ("let started = Instant::now();", "Instant"),
        ("use std::collections::HashMap;", "HashMap"),
        ("let pick = rand::random::<f64>();", "rand"),
        ("std::thread::spawn(|| {});", "spawn"),
    ] {
        assert_eq!(nondeterministic(&file(code)), Some(named), "{code}");
    }
    // Whole identifiers only: a word that holds one is not it.
    assert_eq!(nondeterministic(&file("let random_walk = randomness_free(); spawned();")), None);
    // A sleep moves nothing an answer holds.
    assert_eq!(nondeterministic(&file("std::thread::sleep(pause);")), None);
    // The SDK's own clock, its order-id generator and its threads, as a strategy names them.
    for (code, named) in [
        ("let t = vike_model::now_ms();", "now_ms"),
        ("let t = now_ns();", "now_ns"),
        ("let t = vike_model::time::clock::now_unix_secs();", "now_unix_secs"),
        ("let clock = ClockLive;", "ClockLive"),
        ("let ids = OrderClientIdGenerator::new(None);", "OrderClientIdGenerator"),
        ("scope.spawn_scoped(|| {});", "spawn_scoped"),
        ("let n = std::thread::available_parallelism();", "available_parallelism"),
        ("let h = builder.spawn_unchecked(work);", "spawn_unchecked"),
        ("let pid = std::process::id();", "process"),
        ("let at = (&bar as *const Bar).addr();", "addr"),
        ("let at = ptr.expose_provenance();", "expose_provenance"),
        ("let c = core::arch::x86_64::_rdtsc();", "_rdtsc"),
        ("let ok = _rdrand64_step(&mut x);", "_rdrand"),
        ("let ok = _rdseed32_step(&mut x);", "_rdseed"),
    ] {
        assert_eq!(nondeterministic(&file(code)), Some(named), "{code}");
    }
    // Every wall-clock reader the SDK has, whatever is added there later (E6).
    for name in vike_model::time::clock::WALL_CLOCK_READERS {
        assert_eq!(nondeterministic(&file(&format!("let t = {name}();"))), Some(name), "{name}");
    }
}

/// The key moves with everything that decides an answer, a tick report's curve sampling and `returns_interval_ms`
/// among them (decision 0078's amendment of 2026-11-20 on the curve kept by time: the build's rule and the profile's
/// `report.equity_sample_every` / `run.seed_bar_interval_ms`), and with nothing else: not a profile's name.
#[test]
fn the_key_moves_with_the_build_the_texts_the_artifact_and_the_profile_and_not_with_a_name() {
    let tick = "[data]\nkind = \"tick\"\n\n[account]\ninitial_capital = 1000.0\n\n[run]\nseed_bar_interval_ms = 60000\n";
    let run = |profile: &str| {
        vike_backtesthub_client::proto::Request::Summarized(Box::new(
            vike_backtesthub_client::proto::Request::RunBacktest(profile.to_string()),
        ))
    };
    let models = std::collections::BTreeMap::new();
    let key = |build: &str, sha: &str, artifact: &[u8], profile: &str| {
        super::input_key(build, sha, artifact, &models, &run(profile)).expect("a key").0
    };
    let base = key("git a clean,", "s", b"so", tick);
    assert_eq!(key("git a clean,", "s", b"so", &format!("name = \"x\"\n{tick}")), base);
    for other in [
        key("git b clean,", "s", b"so", tick),
        key("git a clean,", "t", b"so", tick),
        key("git a clean,", "s", b"so2", tick),
        key("git a clean,", "s", b"so", &tick.replace("60000", "300000")),
        key("git a clean,", "s", b"so", &format!("{tick}[report]\nequity_sample_every = 1\n")),
    ] {
        assert_ne!(other, base);
    }
    let with_model: std::collections::BTreeMap<String, String> =
        [("run-1".to_string(), "weights".to_string())].into_iter().collect();
    let modelled =
        super::input_key("git a clean,", "s", b"so", &with_model, &run(tick)).expect("a key").0;
    assert_ne!(modelled, base);
}

/// **Two requests that differ only in `[run] engine` never share a saved answer** (the vector door's decision 5): the
/// key holds the whole parsed profile, `[run]` in it, so an event run's answer cannot answer the vector run of the
/// same profile, nor the other way round, at every verb that carries a profile.
#[test]
fn two_requests_that_differ_only_in_run_engine_never_share_a_saved_answer() {
    use vike_backtesthub_client::proto::Request;
    let events = "[data]\nsymbols = [\"BTCUSDT\"]\n\n[account]\ninitial_capital = 1000.0\n";
    let vector = format!("{events}\n[run]\nengine = \"vector\"\n");
    let stated = format!("{events}\n[run]\nengine = \"events\"\n");
    let models = std::collections::BTreeMap::new();
    let key = |request: Request| {
        super::input_key("git a clean,", "s", b"so", &models, &request).expect("a key").0
    };
    let verbs: [fn(&str) -> Request; 2] = [
        |profile| Request::RunBacktest(profile.to_string()),
        |profile| Request::RunWalkforwardProfile { profile_toml: profile.to_string() },
    ];
    for verb in verbs {
        for wrap in [false, true] {
            let ask = |profile: &str| match wrap {
                true => Request::Summarized(Box::new(verb(profile))),
                false => verb(profile),
            };
            assert_ne!(
                key(ask(events)),
                key(ask(&vector)),
                "an event run's answer is not the vector's"
            );
            assert_ne!(key(ask(&stated)), key(ask(&vector)));
        }
    }
}

/// A finished run of the runs database `runs`, named `id`, its manifest's `detail` `detail`, holding no section.
fn plant(runs: &std::path::Path, id: &str, manifest_id: &str, detail: serde_json::Value) {
    plant_holding(runs, id, manifest_id, detail, &[]);
}

/// [`plant`] with `sections` (`vike_runs::RunWriter`, the manifest with them).
fn plant_holding(
    runs: &std::path::Path,
    id: &str,
    manifest_id: &str,
    detail: serde_json::Value,
    sections: &[(&str, Vec<u8>)],
) {
    let dir = runs.join(id);
    let mut results = vike_runs::RunWriter::create_in(&dir).unwrap();
    for (name, bytes) in sections {
        results.section(name, bytes).unwrap();
    }
    let manifest = vike_runs::RunManifest {
        schema: vike_runs::MANIFEST_SCHEMA,
        run_id: manifest_id.to_string(),
        kind: vike_runs::BACKTEST_RUN_KIND.to_string(),
        produced_by: "test".to_string(),
        started_at: "2026-11-20T00:00:00Z".to_string(),
        finished_at: "2026-11-20T00:00:01Z".to_string(),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: vike_runs::RunConfig { path: None, name: None },
        detail,
        kept_rows: Vec::new(),
        cost: None,
    };
    results.finish_run(&manifest).unwrap();
}

/// The kept section of a summarized single run (its form: its point 0) with no read, and the detail naming it under
/// `key`.
fn kept_summary(key: &str) -> (Vec<u8>, serde_json::Value) {
    let stored = KeptStored { reads: Vec::new(), answer: KeptForm::RunSummary };
    let bytes = rmp_serde::to_vec_named(&stored).unwrap();
    let named = json!({ "fnv": vike_utility::fnv::fnv1a64_hex(&bytes), "bytes": bytes.len() });
    (bytes, json!({ "protocol": "single", INPUT_KEY: key, KEPT_ANSWER_KEY: named }))
}

/// The sections a summarized single run's `points` are kept in: their documents and point 0's trades, where it kept
/// its list.
fn point_sections(points: &[crate::run_summary::HeldPoint]) -> Vec<(&'static str, Vec<u8>)> {
    let saved = crate::run_summary::points_saved(points).unwrap().expect("a point");
    let mut sections = vec![(vike_runs::POINTS_SECTION, saved.points)];
    if let Some(trades) = &saved.trades {
        sections.push((vike_runs::TRADES_SECTION, serde_json::to_vec(trades).unwrap()));
    }
    sections
}

/// A whole curve's section.
fn curve_section() -> (&'static str, Vec<u8>) {
    let curve = vike_runs::RunEquityCurve { equity: vec![1.0, 2.0], timestamp: vec![0, 60_000] };
    (vike_runs::EQUITY_CURVE_SECTION, curve.to_bytes())
}

/// **The lookup reads the runs database's input-key index** (the review's point 4; `vike_runs::keyed_runs_indexed`):
/// the newest with the key is found by its one manifest, a run saved with no key (before this change) never is, a run
/// written after the first lookup is found at the next one, and a candidate removed or whose manifest went another way
/// is passed over.
#[test]
fn the_newest_finished_run_with_the_key_is_found_through_the_index_and_a_run_with_none_never_is() {
    let runs = ScratchRuns::new();
    let root = runs.path();
    plant(root, "1763600000-aa-0", "1763600000-aa-0", json!({ "protocol": "single" }));
    plant(
        root,
        "1763600001-aa-0",
        "1763600001-aa-0",
        json!({ "protocol": "single", INPUT_KEY: "k" }),
    );
    plant(
        root,
        "1763600002-aa-0",
        "1763600002-aa-0",
        json!({ "protocol": "single", INPUT_KEY: "k" }),
    );
    plant(
        root,
        "1763600003-aa-0",
        "1763600003-aa-0",
        json!({ "protocol": "single", INPUT_KEY: "o" }),
    );
    // A directory whose manifest names another run is no entry, nor an unfinished run (no manifest).
    plant(
        root,
        "1763600008-aa-0",
        "1763600002-aa-0",
        json!({ "protocol": "single", INPUT_KEY: "k" }),
    );
    vike_runs::create_run_dir(root, 1_763_600_009, Some("aa")).unwrap();
    assert_eq!(super::warm(root), 3, "the three keyed runs");
    let newest =
        |key: &str| newest_keyed(root, &InputKey::parse(key)).map(|(found, _)| found.run_id);
    assert_eq!(newest("k").as_deref(), Some("1763600002-aa-0"));
    assert_eq!(newest("none"), None, "an old run has no key");
    // A run written NOW (a save of this process or of any other) is found at the next lookup.
    plant(
        root,
        "1763600005-aa-0",
        "1763600005-aa-0",
        json!({ "protocol": "single", INPUT_KEY: "k" }),
    );
    assert_eq!(newest("k").as_deref(), Some("1763600005-aa-0"), "a run written since is seen");
    vike_runs::remove_run(root, "1763600005-aa-0").unwrap();
    assert_eq!(newest("k").as_deref(), Some("1763600002-aa-0"), "a removed run is gone");
    // The newest removed, the next one with the key answers (never the run whose manifest names it).
    vike_runs::remove_run(root, "1763600002-aa-0").unwrap();
    assert_eq!(newest("k").as_deref(), Some("1763600001-aa-0"));
    // A candidate whose manifest no longer keeps the key is no answer either.
    plant(
        root,
        "1763600001-aa-0",
        "1763600001-aa-0",
        json!({ "protocol": "single", INPUT_KEY: "x" }),
    );
    assert_eq!(newest("k"), None);
}

/// **The lookup, `ListRuns` and the retention read ONE database** (row 3.5 of the research-cloud plan): they see the
/// same runs; a run written since is listed, found and counted at their next read, and what the retention removes is
/// gone from all three.
#[test]
fn the_lookup_the_listing_and_the_retention_read_one_index() {
    let scratch = tempfile::tempdir().unwrap();
    let root = &scratch.path().join("runs").join("runs.db");
    let keyed = json!({ "protocol": "single", "strategy_file": "a.rs", INPUT_KEY: "k" });
    for id in ["1763600001-aa-0", "1763600002-aa-0"] {
        plant(root, id, id, keyed.clone());
    }
    assert_eq!(super::warm(root), 2);
    let listed = || -> Vec<String> {
        let all = vike_runs::RunFilter::default();
        crate::study_files::runs_page(root, &all, Default::default(), 0, 0, false, |_| None)
            .runs
            .into_iter()
            .map(|row| row.run_id)
            .collect()
    };
    let newest = || newest_keyed(root, &InputKey::parse("k")).map(|(found, _)| found.run_id);
    assert_eq!(listed(), ["1763600002-aa-0", "1763600001-aa-0"], "newest first");
    assert_eq!(newest().as_deref(), Some("1763600002-aa-0"));
    plant(root, "1763600003-aa-0", "1763600003-aa-0", keyed);
    assert_eq!(listed(), ["1763600003-aa-0", "1763600002-aa-0", "1763600001-aa-0"]);
    assert_eq!(newest().as_deref(), Some("1763600003-aa-0"));
    let retention =
        vike_runs::RunRetention { keep_per_strategy: 1, marks_root: scratch.path().join("marks") };
    assert_eq!(retention.prune(root).unwrap(), ["1763600001-aa-0", "1763600002-aa-0"]);
    assert_eq!(listed(), ["1763600003-aa-0"]);
    assert_eq!(newest().as_deref(), Some("1763600003-aa-0"));
    vike_runs::remove_run(root, "1763600003-aa-0").unwrap();
    assert!(listed().is_empty());
    assert_eq!(newest(), None);
}

/// **The daemon's own construction keys a request** (the review's point 1: the `--addr` arm hands its BARE commit as
/// `build`, which an older rule refused to key). `crate::backtest_cli::serve::serving_study`, what `run_serve` builds
/// its study with, carries the answer-from-saved identity, and that identity names the program by its bytes, the
/// commit as a plain input; once the program changes on disk (a deploy, a rebuild) it keys nothing more.
#[test]
fn the_serving_daemons_study_keys_on_its_programs_bytes_until_the_program_changes() {
    let scratch = tempfile::tempdir().unwrap();
    let program = scratch.path().join("vike-backend");
    std::fs::write(&program, b"the program's bytes").unwrap();
    let vars = [("VIKE_USER_DATA_DIR".to_string(), scratch.path().display().to_string())]
        .into_iter()
        .collect();
    let answers = AnswersFromSaved::of_program(&program, None);
    let study = crate::backtest_cli::serve::serving_study(
        &vars,
        None,
        &vike_config::Settings::default(),
        Some("e32ef713dc"),
        answers,
    );
    assert_eq!(study.build.as_deref(), Some("e32ef713dc"), "the build stays the bare commit");
    assert!(study.save_backtest_runs);
    let answers =
        study.answers_from_saved.as_ref().expect("a serving daemon answers from saved runs");
    let sha = vike_hub_protocol::hash::sha256_hex(b"the program's bytes");
    let identity = answers.identity(study.build.as_deref()).expect("its identity keys");
    assert!(identity.contains(&sha) && identity.contains("build e32ef713dc"), "{identity}");
    // Another program under the same name (the rebuild a build line does not show): nothing more is keyed.
    std::fs::write(&program, b"the program's other bytes, longer").unwrap();
    assert_eq!(answers.identity(study.build.as_deref()), None);
}

/// A program file under a scratch directory, and the scratch it lives in.
fn a_program() -> (tempfile::TempDir, std::path::PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let program = scratch.path().join("vike-backend");
    std::fs::write(&program, b"the program's bytes").unwrap();
    (scratch, program)
}

/// A summarized profile run of `trend/x.rs` over bars up to `to`.
fn profile_run(to: &str) -> Request {
    Request::Summarized(Box::new(Request::RunBacktest(format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\ninterval = \"1m\"\n\
         from = \"0\"\nto = \"{to}\"\n\n[account]\ninitial_capital = 100000.0\n\n[strategy]\nfile = \"trend/x.rs\"\n"
    ))))
}

/// **A request that may not be kept costs nothing** (the control review's point 4): asked fresh, over a window that
/// reaches today, or of a file that names the clock, it is refused before the datahub is dialled, and so before the
/// artifact is read and hashed (which comes after the dial); a request that may be kept dials it once.
#[test]
fn a_fresh_or_unkeepable_request_dials_no_datahub_and_hashes_no_artifact() {
    let (_scratch, program) = a_program();
    let dials = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&dials);
    let describe: Arc<dyn Fn() -> Option<String> + Send + Sync> = Arc::new(move || {
        counted.fetch_add(1, Ordering::Relaxed);
        Some(datahub_identity(&[build_feature("d1")]))
    });
    let study = StudyDirs {
        save_backtest_runs: true,
        answers_from_saved: AnswersFromSaved::of_program(&program, Some(describe)),
        ..StudyDirs::working_directory()
    };
    let run = |text: &str| {
        // A text with no header: its header words are all off.
        let mut source = StrategySource::of(text.to_string());
        source.sha256 = "s".to_string();
        let artifact = Some("sdk-1/absent/absent.so".to_string());
        RustRun { source, artifact, models: BTreeMap::new(), library: false }
    };
    // 2025-11-20: the past window closes in 1970, the open one in 2100.
    let now = 1_763_600_000_000;
    let (past, open) = (profile_run("4000000000"), profile_run("4102444800000"));
    let plain = run("let x = bar.close;");
    let today = now - now % 86_400_000;
    assert!(super::reaches_today(super::profile_of(&open).as_ref(), today));
    assert!(!super::reaches_today(super::profile_of(&past).as_ref(), today));
    assert!(super::reusable(&past, &study, &plain, now, true).is_none(), "fresh");
    assert!(super::reusable(&open, &study, &plain, now, false).is_none(), "reaches today");
    let clocked = run("let t = Instant::now();");
    assert!(super::reusable(&past, &study, &clocked, now, false).is_none(), "names the clock");
    assert_eq!(dials.load(Ordering::Relaxed), 0, "none of them dialled the datahub");
    // One that may be kept dials it (its artifact is absent here, so it is not keyed either).
    assert!(super::reusable(&past, &study, &plain, now, false).is_none());
    assert_eq!(dials.load(Ordering::Relaxed), 1);
}

/// **The datahub's BUILD is in the key** (the owner's yes of 2026-11-20 to stating it in the `Welcome`): another build
/// is another key, a datahub that states one is named by it alone, and one that states none (older than the entry) is
/// named by its advertised features and still keys.
#[test]
fn a_datahub_build_change_moves_the_key_and_an_older_datahub_still_keys() {
    let (_scratch, program) = a_program();
    let identity_with = |features: Vec<String>| {
        let describe: Arc<dyn Fn() -> Option<String> + Send + Sync> =
            Arc::new(move || Some(datahub_identity(&features)));
        let answers = AnswersFromSaved::of_program(&program, Some(describe)).expect("hashed");
        answers.identity(Some("e32ef713dc")).expect("it keys")
    };
    let one = identity_with(vec!["load_bars".to_string(), build_feature("aaa")]);
    let other = identity_with(vec!["load_bars".to_string(), build_feature("bbb")]);
    let older = identity_with(vec!["load_bars".to_string(), "series_days".to_string()]);
    assert!(one.contains("datahub build aaa"), "{one}");
    assert!(older.contains("datahub features load_bars series_days"), "{older}");
    let models = BTreeMap::new();
    let request = profile_run("4000000000");
    let key = |hub: &str| super::input_key(hub, "s", b"so", &models, &request).expect("a key").0;
    assert_ne!(key(&one), key(&other), "another datahub build is another key");
    assert_ne!(key(&one), key(&older));
    let reordered = identity_with(vec!["series_days".to_string(), build_feature("aaa")]);
    assert_eq!(key(&one), key(&reordered), "a datahub that states its build is named by it");
}

/// **A hit whose saved run is pruned under it is a miss** (the control review's point 3): a single run's answer holds its
/// whole curve, so a run whose curve is gone (the retention removed it on another connection after the lookup found the
/// run) answers nothing; with its curve it answers.
#[test]
fn a_single_run_whose_curve_is_gone_under_its_lookup_is_a_miss() {
    let runs = ScratchRuns::new();
    let root = runs.path();
    let id = "1763600010-aa-0";
    let (kept, detail) = kept_summary("race");
    let mut sections = point_sections(&[(kept_point(""), Some(Vec::new()))]);
    sections.push((vike_runs::KEPT_SECTION, kept));
    plant_holding(root, id, id, detail.clone(), &sections);
    let reusable = reusable_as("race", None);
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(vike_data::HistoryStoreMemory::new());
    let local = vike_hub_protocol::access::LOCAL_USER_ID;
    let study = StudyDirs { runs_root: root.to_path_buf(), ..StudyDirs::working_directory() };
    let ask = || super::answer(&reusable, &study, &store, local, &mut None, &vike_model::ClockLive);
    assert!(ask().is_none(), "its curve is gone: a miss");
    // The same run saved with its curve, newer: it answers.
    let id = "1763600011-aa-0";
    sections.push(curve_section());
    plant_holding(root, id, id, detail, &sections);
    let Some(Response::RunSummary(summary)) = ask() else {
        panic!("its curve held, it answers");
    };
    assert_eq!(summary.answered_from_saved_run, id);
    assert_eq!(
        (summary.run.as_str(), summary.saved_run.as_str()),
        (id, id),
        "held under the saved run's id"
    );
}

/// **A summary kept in its own words answers in them** (the owner's decision 3: saved summaries keep their form): its
/// saved point holds a summary as an older build wrote it, words and rendered rows with no id beside them (the
/// document form, `vike_backtesthub_client::document`'s byte-for-byte proof). The
/// hub answers the wire form, every note the legacy carrier of its words (never an id read off them), its metrics its
/// results'; an edge's document, through the screens' table, is the saved words again; and the reads page its
/// trades from the reads' document once memory lets the run go. A kept summary with no results table is no answer.
#[test]
fn a_run_saved_before_protocol_ten_answers_in_its_own_words() {
    use vike_analytics::zero_trade::{DenialDetail, DenialExample};
    use vike_backtesthub_client::document::CostModelStampDocument;
    use vike_backtesthub_client::refusals::RefusalBacktesthubLegacy;
    let runs = ScratchRuns::new();
    let root = runs.path();
    let label = "backtest trend/momentum.rs 2026-01-01 00:00 – 2026-01-02 00:00 UTC";
    let mut old = RunSummaryDocument {
        source_label: Some(label.to_string()),
        data_warnings: vec!["BTCUSDT: a gap".to_string()],
        refused: vec![("it has #, this sells #".to_string(), 2)],
        refused_detail: vec![DenialDetail {
            examples: vec![DenialExample {
                symbol: "BTCUSDT".to_string(),
                numbers: vec!["1".to_string(), "2".to_string()],
                ..DenialExample::default()
            }],
            ..DenialDetail::default()
        }],
        cost_model: Some(CostModelStampDocument {
            source: "none".to_string(),
            variant: "none".to_string(),
            not_modelled: vec!["impact — an older build's sentence".to_string()],
            ..CostModelStampDocument::default()
        }),
        ..kept_point("equity reached 0 on 2026-01-01: metrics are not meaningful")
    };
    let rendered = old.results.as_ref().expect("a table").rendered_rows();
    old.rows = rendered.into_iter().map(|(id, text)| (MetricWord::of(id), text)).collect();
    let trade = vike_model::Trade {
        entry_price: 100.0,
        exit_price: 110.5,
        size: 1.0,
        pnl: 10.5,
        commissions: 0.25,
        entry_timestamp: 0,
        exit_timestamp: 60_000,
        symbol: "BTCUSDT".to_string(),
        mae: 0.01,
        mfe: 0.02,
        is_long: true,
    };
    let plant_old = |id: &str, kept: &RunSummaryDocument| {
        let (stored, detail) = kept_summary(id);
        let mut sections = point_sections(&[(kept.clone(), Some(vec![trade.clone()]))]);
        sections.extend([(vike_runs::KEPT_SECTION, stored), curve_section()]);
        plant_holding(root, id, id, detail, &sections);
    };
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(vike_data::HistoryStoreMemory::new());
    let local = vike_hub_protocol::access::LOCAL_USER_ID;
    let study = StudyDirs { runs_root: root.to_path_buf(), ..StudyDirs::working_directory() };
    let ask = |key: &str| {
        let reusable = reusable_as(key, None);
        super::answer(&reusable, &study, &store, local, &mut None, &vike_model::ClockLive)
    };

    let id = "1763600012-aa-0";
    plant_old(id, &old);
    let Some(Response::RunSummary(wire)) = ask(id) else { panic!("the old run answers") };
    let carried = RefusalBacktesthubLegacy::words_of;
    assert_eq!(wire.source_label.as_ref().and_then(carried), Some(label));
    assert_eq!(wire.invalid.as_ref().and_then(carried), old.invalid.as_deref());
    assert_eq!(
        wire.data_warnings.iter().filter_map(carried).collect::<Vec<_>>(),
        ["BTCUSDT: a gap"]
    );
    let words = |note: &vike_errors::KeptError| {
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.code()))
    };
    let edge = wire.to_document(&words);
    assert_eq!((edge.source_label, edge.invalid), (old.source_label.clone(), old.invalid.clone()));
    assert_eq!(edge.data_warnings, old.data_warnings);
    assert_eq!(edge.rows, old.rows, "every metric, rendered from its results");
    let stamp = edge.cost_model.expect("its stamp");
    assert_eq!(stamp.not_modelled, ["impact — an older build's sentence"]);
    let said = |label: &str, detail: Option<&DenialDetail>| {
        vike_analytics::zero_trade::denial_row_sentence(label, detail, words)
    };
    assert_eq!(
        said(&edge.refused[0].0, edge.refused_detail.first()),
        said(&old.refused[0].0, old.refused_detail.first()),
        "its refused row says what it said"
    );
    let held =
        crate::run_summary::HeldAs { held: &study.held, runs_root: root, run: id, user: local };
    crate::run_summary::forget(held);
    let pages = crate::run_summary::trades_page(held, None, 0, 10);
    assert!(
        matches!(&pages, Response::TradesPage(page) if page.trades == [trade.clone()]),
        "{pages:?}"
    );

    let bare = "1763600013-aa-0";
    plant_old(bare, &RunSummaryDocument { results: None, ..old.clone() });
    assert!(ask(bare).is_none(), "a kept summary with no results table is answered again");
}

/// The saver keeps a run's key and answer only when its report names the text the key names.
#[test]
fn a_run_is_kept_only_when_its_report_names_the_keyed_strategy_text() {
    let kept = Kept {
        key: InputKey::parse("k"),
        strategy_sha256: Sha256::parse("abc"),
        bytes: vec![1, 2, 3],
        shared: None,
    };
    let mut other = json!({ "protocol": "single", "strategy_sha256": "def" });
    assert!(keep_into(Some(&kept), &mut other).is_none(), "the file changed under the run");
    assert!(other.get(INPUT_KEY).is_none());
    let mut detail = json!({ "protocol": "single", "strategy_sha256": "abc" });
    assert_eq!(keep_into(Some(&kept), &mut detail).map(Kept::bytes), Some(&[1u8, 2, 3][..]));
    assert_eq!(detail[INPUT_KEY], "k");
    assert_eq!(detail[KEPT_ANSWER_KEY]["bytes"], 3);
    assert!(
        keep_into(None, &mut json!({})).is_none(),
        "a run that may not answer again keeps nothing"
    );
}

/// A whole report is kept to answer again only up to [`KEPT_ANSWER_MAX_BYTES`] of text, and measuring it stops at the
/// cap instead of making the text past it.
#[test]
fn a_whole_report_is_kept_only_under_the_cap() {
    use std::io::Write as _;
    let mut count = Capped(0);
    count.write_all(&vec![b'x'; KEPT_ANSWER_MAX_BYTES]).expect("at the cap");
    assert!(count.write_all(b"x").is_err(), "one byte over the cap");
    assert_eq!(count.0, KEPT_ANSWER_MAX_BYTES, "nothing counted past it");
    let report = ReportKindWire::DataPlan(Box::new(explained_data_plan())).into_report();
    let kept = KeptForm::of(&Response::Report(report), &[]);
    assert!(matches!(kept, Ok(KeptForm::Report)), "a whole report is kept as the run's answer");
}

/// A summary says where it came from in its field; a whole report in its own, its document's LAST key, every byte
/// before it the saved one's.
#[test]
fn an_answer_from_a_saved_run_says_so() {
    let report = ReportKindWire::DataPlan(Box::new(explained_data_plan())).into_report();
    let text = report.whole_text().unwrap();
    let Response::Report(marked_report) = marked(Response::Report(report), "1763600002-aa-0")
    else {
        panic!("a report stays a report");
    };
    assert_eq!(marked_report.answered_from_saved_run, "1763600002-aa-0");
    assert_eq!(
        marked_report.whole_text().unwrap(),
        format!("{},\"{ANSWERED_FROM_KEY}\":\"1763600002-aa-0\"}}", &text[..text.len() - 1])
    );
    let summary = Response::RunSummary(Box::default());
    let Response::RunSummary(summary) = marked(summary, "1763600002-aa-0") else { panic!() };
    assert_eq!(summary.answered_from_saved_run, "1763600002-aa-0");
    assert_eq!(
        *summary,
        RunSummaryWire {
            answered_from_saved_run: summary.answered_from_saved_run.clone(),
            ..RunSummaryWire::default()
        }
    );
    // An answer that is neither (a refusal) goes back as it came.
    assert!(matches!(marked(Response::Error("no".to_string()), "x"), Response::Error(_)));
}

/// A summary document as a new run keeps it, its results table a bare record's, `invalid` its words with no id.
fn kept_point(invalid: &str) -> RunSummaryDocument {
    let record = vike_analytics::TradingRecord::default();
    RunSummaryDocument {
        invalid: (!invalid.is_empty()).then(|| invalid.to_string()),
        results: Some(vike_analytics::results::TradingResults::from_record(None, &record, 252.0)),
        ..RunSummaryDocument::default()
    }
}

/// A request keyed `key`, unnamed, its answer shared under `library` when one is given (an untouched library file's).
fn reusable_as(key: &str, library: Option<&std::path::Path>) -> Reusable {
    Reusable {
        key: InputKey::parse(key),
        name: None,
        strategy_sha256: Sha256::parse(""),
        shared: library.map(|root| Shared { root: root.to_path_buf(), retention: None }),
        reads: ReadWitnesses::new(0),
    }
}

/// A finished summarized single run `<second>-aa-0` of the runs database `runs` as a job of `user` saves one that may
/// answer again: its job's record (folded into its sections when it finishes), its profile (a comment and a name of the
/// user's), what its script printed, its plain answer (naming the user's run), its kept answer and its one point
/// (naming the run), its whole curve, and a manifest keying it `key` that names the profile and records what the run
/// cost. Its id.
fn plant_kept_run(runs: &std::path::Path, second: i64, key: &str, user: &str) -> String {
    let minted = vike_runs::create_run_dir(runs, second, Some("aa")).unwrap();
    let (id, dir) = (minted.run_id.as_str(), &minted.path);
    let job = format!("{{\"user\":\"{user}\"}}");
    vike_runs::write_run_file(dir, vike_runs::JOB_FILE, job.as_bytes()).unwrap();
    let profile =
        format!("# {user}'s notes\nname = \"{user}'s run\"\n[data]\nvenue = \"binance\"\n");
    let point =
        RunSummaryDocument { run: id.to_string(), saved_run: id.to_string(), ..kept_point("") };
    let (stored, mut detail) = kept_summary(key);
    detail["strategy_file"] = json!("lib/pulse.rs");
    let mut sections = point_sections(&[(point, Some(Vec::new()))]);
    sections.extend([
        (vike_runs::KEPT_SECTION, stored),
        curve_section(),
        (vike_runs::CONFIG_SECTION, profile.into_bytes()),
        (vike_runs::ANSWER_SECTION, format!("{{\"name\":\"{user}'s run\"}}").into_bytes()),
    ]);
    let mut results = vike_runs::RunWriter::create_in(dir).unwrap();
    for (name, bytes) in &sections {
        results.section(name, bytes).unwrap();
    }
    results.file(vike_runs::SCRIPT_OUTPUT_FILE, format!("{user} printed this").as_bytes()).unwrap();
    let manifest = vike_runs::RunManifest {
        schema: vike_runs::MANIFEST_SCHEMA,
        run_id: id.to_string(),
        kind: vike_runs::BACKTEST_RUN_KIND.to_string(),
        produced_by: "test".to_string(),
        started_at: "2026-11-20T00:00:00Z".to_string(),
        finished_at: "2026-11-20T00:00:01Z".to_string(),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: vike_runs::RunConfig { path: None, name: Some(format!("{user}'s run")) },
        detail,
        kept_rows: Vec::new(),
        cost: Some(vike_runs::RunCost { cpu_ms: 1234, peak_rss_bytes: 5678, events: 0 }),
    };
    results.listing(planted_listing());
    results.finish_run(&manifest).unwrap();
    minted.run_id
}

/// What the runs list shows of [`plant_kept_run`]'s run: its slice, the units its job cost and its numbers.
fn planted_listing() -> vike_runs::RunListing {
    vike_runs::RunListing {
        series: vec![vike_runs::RunDataSeries {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
        }],
        interval_ms: Some(60_000),
        from_ms: Some(1_763_000_000_000),
        to_ms: Some(1_763_600_000_000),
        units: Some(7),
        figures: vike_runs::RunFigures {
            total_return: Some(0.125),
            max_drawdown: Some(0.05),
            n_trades: Some(3),
            curve: vec![1_000.0, 1_125.0],
            ..vike_runs::RunFigures::default()
        },
    }
}

/// The ids of the finished runs of the runs database `runs`, in order.
fn finished_runs(runs: &std::path::Path) -> Vec<String> {
    vike_runs::scan_runs(runs).runs.iter().map(|run| run.run_id.clone()).collect()
}

/// Neither the manifest of the run in `dir`, nor a file it keeps, nor a section of it inflated, holds any of `words`
/// (msgpack and JSON keep text as UTF-8).
fn holds_none_of(dir: &std::path::Path, words: &[&str]) {
    let manifest = vike_runs::read_document(dir, vike_runs::MANIFEST_FILE).unwrap();
    let mut parts: Vec<(String, Vec<u8>)> = vec![(vike_runs::MANIFEST_FILE.to_string(), manifest)];
    for name in vike_runs::run_files(dir).unwrap().unwrap_or_default() {
        let bytes = vike_runs::read_run_file(dir, &name).unwrap();
        parts.push((name, bytes));
    }
    for section in vike_runs::run_sections(dir).unwrap().unwrap_or_default() {
        parts.push((section.clone(), vike_runs::read_section(dir, &section).unwrap()));
    }
    for (name, bytes) in parts {
        for word in words {
            let found = bytes.windows(word.len()).any(|w| w == word.as_bytes());
            assert!(!found, "{}'s {name} holds {word:?}", dir.display());
        }
    }
}

/// **An UNTOUCHED library file's answer is every named user's, and carries nothing of who ran it first** (decision
/// 0078's amendment of 2026-12-11, (э) of the research-cloud plan): Alice's run, just saved, is copied into the
/// library's runs under a fresh id, with no job record, script output, cost, profile name, comment or run id of hers;
/// Bob's identical run is answered from it at no cost, copied into the directory HIS job opened, so it is his own run
/// and his next identical run is answered from his own runs; a run with nothing to share (a user's own file, edited or
/// not, has no shared root) copies nothing and finds nothing there.
#[test]
fn a_library_files_answer_is_shared_with_nothing_of_who_ran_it_and_answers_another_user_at_no_cost()
{
    let project = tempfile::tempdir().unwrap();
    let users = project.path().join("users");
    let (alice_runs, bob_runs) = (
        users.join("alice").join("runs").join("runs.db"),
        users.join("bob").join("runs").join("runs.db"),
    );
    let library = users.join(".library").join("runs").join("runs.db");
    let alices = plant_kept_run(&alice_runs, 1_763_600_010, "lib-key", "alice");
    let alices = alices.as_str();
    let alices_dir = alice_runs.join(alices);
    let kept = |shared: Option<&std::path::Path>| Kept {
        key: InputKey::parse("lib-key"),
        strategy_sha256: Sha256::parse(""),
        bytes: Vec::new(),
        shared: shared.map(|root| Shared { root: root.to_path_buf(), retention: None }),
    };
    // A user's own file is shared nowhere.
    super::share(Some(&kept(None)), &alices_dir, 1_763_600_100);
    super::share(None, &alices_dir, 1_763_600_100);
    assert!(finished_runs(&library).is_empty());
    // An untouched library file's run is shared.
    super::share(Some(&kept(Some(&library))), &alices_dir, 1_763_600_100);
    let shared = finished_runs(&library);
    assert_eq!(shared.len(), 1, "ONE saved run answers everyone: {shared:?}");
    assert_ne!(shared[0], alices, "a fresh id");
    let shared_dir = library.join(&shared[0]);
    holds_none_of(&shared_dir, &["alice", alices]);
    assert!(vike_runs::read_job(&shared_dir).is_err(), "the library's copy holds no job record");
    let script_output = vike_runs::read_run_file(&shared_dir, vike_runs::SCRIPT_OUTPUT_FILE);
    assert!(script_output.is_err(), "nor what the script wrote");
    let report = vike_runs::run_document_bit(vike_runs::REPORT_FILE);
    assert_eq!(vike_runs::held_documents(&shared_dir) & report, 0, "nor a summary's report");
    let copy = vike_runs::read_manifest(&shared_dir).unwrap();
    assert_eq!((copy.run_id.as_str(), copy.input_key()), (shared[0].as_str(), Some("lib-key")));
    assert_eq!((copy.cost, copy.config.name), (None, None), "no cost and no name of hers");
    let profile: toml::Table =
        toml::from_str(&vike_runs::read_config_toml(&shared_dir).unwrap()).unwrap();
    assert_eq!(profile["data"]["venue"].as_str(), Some("binance"), "the profile, as parsed");
    // The runs list shows the copy with the run's slice and numbers, at no unit (decision 0331).
    let free = vike_runs::RunListing { units: Some(0), ..planted_listing() };
    assert_eq!(vike_runs::read_listing(&shared_dir).unwrap(), Some(free.clone()));
    let row = vike_runs::list_runs(&library, &Default::default(), Default::default(), 0, 10);
    assert_eq!(row.unwrap().runs[0].run_kind, Some(vike_runs::RunKind::Backtest), "as the run");
    // A keyed run is saved only after a miss (the library's answer no longer held): it is shared again, the newest.
    super::share(Some(&kept(Some(&library))), &alices_dir, 1_763_600_200);
    let shared = finished_runs(&library);
    assert_eq!(shared.len(), 2, "{shared:?}");
    let newest = newest_keyed(&library, &InputKey::parse("lib-key")).map(|(found, _)| found.run_id);
    assert_eq!(newest.as_deref(), Some(shared[1].as_str()));

    // Bob's identical run: answered from the library's run, copied into the directory his job opened, and his job
    // charged nothing of his tariff (decision 0330: a hit runs nothing).
    let study = StudyDirs { runs_root: bob_runs.clone(), ..StudyDirs::working_directory() };
    let opened = vike_runs::open_run(&bob_runs, 1_763_600_300, br#"{"user":"bob"}"#, None).unwrap();
    let bobs = opened.run_id.clone();
    let mut minted = Some(MintedRun::new(opened, 1_763_600_300));
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(vike_data::HistoryStoreMemory::new());
    let library_run = reusable_as("lib-key", Some(&library));
    let now = || 1_763_600_400_000_i64;
    let tariff = Tariff {
        name: "basic".to_string(),
        id: "basic".to_string(),
        units: 50,
        period: QuotaPeriod::Month,
        at_once: 1,
        cap: 60,
    };
    let quota = Quota { tariff, ledger: users.join("bob").join(UNITS_FILE) };
    let job = Job::metered("bob", quota.clone());
    let answered = running_as(Some(Arc::clone(&job)), || {
        super::answer(&library_run, &study, &store, "bob", &mut minted, &now)
    });
    let Some(Response::RunSummary(answer)) = answered else {
        panic!("Bob is answered from the library's run");
    };
    assert_eq!(job.units_now(), 0, "an answer from a saved run started no process: no unit");
    assert_eq!(job.settle_units(), 0, "a library answer is charged nothing");
    assert_eq!(quota.left(now()).0, 50, "his ledger is whole");
    assert!(minted.is_none(), "his job's run holds the answer");
    let named =
        (answer.run.as_str(), answer.saved_run.as_str(), answer.answered_from_saved_run.as_str());
    assert_eq!(named, (bobs.as_str(), bobs.as_str(), bobs.as_str()), "his own run's id");
    let bobs_dir = bob_runs.join(&bobs);
    let his = vike_runs::read_manifest(&bobs_dir).unwrap();
    assert_eq!(
        (his.run_id.as_str(), his.input_key(), his.cost),
        (bobs.as_str(), Some("lib-key"), None),
        "his run, keyed, and it cost nothing"
    );
    assert_eq!(
        his.finished_at,
        vike_model::time::utc_rfc3339(1_763_600_400),
        "finished as answered"
    );
    assert_eq!(vike_runs::read_job(&bobs_dir).unwrap(), br#"{"user":"bob"}"#, "his job's record");
    assert_eq!(vike_runs::read_listing(&bobs_dir).unwrap(), Some(free), "listed as the run, free");
    holds_none_of(&bobs_dir, &["alice", alices, shared[0].as_str(), shared[1].as_str()]);
    assert!(crate::run_summary::held_of_saved(&bobs_dir).0.is_some(), "it keeps the whole curve");
    // His next identical run is answered from his own run; a user whose run has no shared root finds nothing there.
    let Some(Response::RunSummary(again)) =
        super::answer(&library_run, &study, &store, "bob", &mut None, &now)
    else {
        panic!("answered from his own run");
    };
    assert_eq!(again.answered_from_saved_run, bobs);
    let carol_runs = users.join("carol").join("runs").join("runs.db");
    let carol = StudyDirs { runs_root: carol_runs, ..StudyDirs::working_directory() };
    let unshared = reusable_as("lib-key", None);
    assert!(super::answer(&unshared, &carol, &store, "carol", &mut None, &now).is_none());
    assert_eq!(finished_runs(&library), shared, "an answer copies nothing into the library");
}

/// **The marked document is what the `format!` splice wrote, byte for byte** (kept here as the oracle): a report
/// marked as answered from a saved run ([`marked`]), a data plan and a permutation test whose file's name holds `"}"`.
#[test]
fn a_marked_document_is_what_the_old_splice_wrote() {
    let run_id = "1800000000-a-0";
    let old = |json: &str, key: &str, value: &str| match json.strip_suffix('}') {
        Some(open) if open.len() > 1 => format!("{open},\"{key}\":{value}}}"),
        _ => json.to_string(),
    };
    let permutation = vike_analytics::permutation::PermutationTestReport {
        trained: false,
        seed: 7,
        real_score: 1.5,
        real_params: None,
        permuted_scores: vec![0.5],
        at_or_above: 1,
        p_value: 1.0,
        data_warnings: Vec::new(),
        strategy_file: "a \"}\".rhai".to_string(),
        strategy_sha256: String::new(),
    };
    for kind in [
        ReportKindWire::DataPlan(Box::new(explained_data_plan())),
        ReportKindWire::Permutation(Box::new(permutation)),
    ] {
        let report = kind.into_report();
        let json = report.whole_text().unwrap();
        let Response::Report(marked_report) = marked(Response::Report(report), run_id) else {
            panic!("a report stays a report");
        };
        let text = marked_report.whole_text().unwrap();
        assert_eq!(text, old(&json, ANSWERED_FROM_KEY, &json!(run_id).to_string()), "{json:?}");
    }
}

/// **A whole report is answered from its text and keeps that text**: a saved run's answer (the text of each kind of
/// whole report) answers the typed report whose document is that very text, a non-finite number's `null` included,
/// and that report is kept as the run's answer again. A text no report reads is no answer: the request runs again.
#[test]
fn a_kept_whole_report_is_its_document_text_both_ways() {
    use vike_analytics::results::TradingResults;
    // A run with no trade: its win rate and Sharpe measured nothing, `null` in its text.
    let flat = vike_analytics::TradingRecord {
        equity_curve: vec![1_000.0, 1_000.0],
        final_equity: 1_000.0,
        ..Default::default()
    };
    // NaN where a run that traded nothing measured nothing (`from_record` writes some of them as zero): a whole report's
    // text has always written them as `null`.
    let flat = TradingResults {
        sharpe: f64::NAN,
        win_rate: f64::NAN,
        ..TradingResults::from_record(Some("flat".to_string()), &flat, 252.0)
    };
    let single = serde_json::to_string(&flat).unwrap();
    assert!(
        single.contains("\"sharpe\":null"),
        "the premise: a null where a number was NaN: {single}"
    );
    let forecasts = vike_runs::RunForecasts { schema: 1, forecasts: Vec::new(), source_len: 0 };
    let with_forecasts = format!(
        "{},\"forecasts\":{}}}",
        &single[..single.len() - 1],
        serde_json::to_string(&forecasts).unwrap()
    );
    let walk = vike_analytics::walkforward::WalkforwardResults {
        steps: Vec::new(),
        overall: flat.clone(),
        equity_curve: vec![1_000.0, f64::NAN],
        equity_timestamp: Vec::new(),
        profitable_step_share: 0.0,
        account_currency: None,
        engine: Default::default(),
    };
    let walk_text = serde_json::to_string(&walk).unwrap();
    let combinatorial = format!(
        "{{\"groups\":4,\"test_groups\":2,\"embargo_bars\":0,\"splits\":6,\"equity_curve_stride\":1,\
         \"equity_curve_len\":2,\"paths\":[{walk_text}]}}"
    );
    let scan = format!(
        "{{\"rows\":[{{\"overrides\":[[\"fast\",5]],\"report\":{single},\"error\":null,\"score\":null}},\
         {{\"overrides\":[[\"fast\",9]],\"report\":null,\"error\":\"boom\"}}],\"rank_by\":\"multi\"}}"
    );
    let permutation = "{\"trained\":false,\"seed\":7,\"real_score\":null,\"real_params\":null,\
                       \"permuted_scores\":[0.5,null],\"at_or_above\":2,\"p_value\":1.0,\
                       \"data_warnings\":[\"a gap\"],\"strategy_file\":\"a.rhai\",\"strategy_sha256\":\"\"}";
    for (kept, text) in [
        (KeptReply::Report(single.as_str().into()), single.as_str()),
        (KeptReply::Report(with_forecasts.as_str().into()), with_forecasts.as_str()),
        (KeptReply::ParamscanReport(scan.as_str().into()), scan.as_str()),
        (KeptReply::WalkforwardReport(walk_text.as_str().into()), walk_text.as_str()),
        (
            KeptReply::CombinatorialWalkforwardReport(combinatorial.as_str().into()),
            combinatorial.as_str(),
        ),
        (KeptReply::PermutationReport(permutation.into()), permutation),
    ] {
        let response = kept.reply().unwrap_or_else(|| panic!("a typed report: {text}"));
        let (Response::Report(report)
        | Response::ParamscanReport(report)
        | Response::WalkforwardReport(report)
        | Response::CombinatorialWalkforwardReport(report)
        | Response::PermutationReport(report)) = &response
        else {
            panic!("a whole report: {response:?}")
        };
        assert_eq!(report.whole_text().unwrap(), text, "its very text");
        assert!(KeptForm::of(&response, &[]).is_ok(), "kept again as the run's answer");
    }
    assert!(
        KeptReply::Report("{}".into()).reply().is_none(),
        "no report reads: the request runs again"
    );
}

/// **A kept answer made from its saved run is byte for byte the kept answer a run kept before the results container**
/// (decision 0078's amendment of 2026-12-15): a whole single report with forecasts and a summarized single run (its
/// point and every trade), each saved through the one saver with what it keeps; the kept answer [`kept_answer`] makes
/// from the run's sections encodes to the bytes the kept answer encoded to when it held its parts itself.
#[test]
fn a_kept_answer_made_from_its_run_is_the_one_kept_before_byte_for_byte() {
    use crate::backtesthub_server::saved_run::{StudioRun, save, save_studio, start};
    use crate::strategy_sandbox::witness::WitnessedRead;
    use vike_backtesthub_client::document::ParamscanRowSummaryDocument;
    use vike_backtesthub_client::report::BacktestReportWire;
    /// The kept answer's document as it was written before, field for field.
    #[derive(serde::Serialize)]
    struct Before<'a> {
        reads: &'a [WitnessedRead],
        answer: &'a KeptReply<'a>,
        points: &'a [(RunSummaryDocument, Vec<vike_model::Trade>)],
        rows: &'a [ParamscanRowSummaryDocument],
    }
    let sha = "ab".repeat(32);
    let results = vike_analytics::results::TradingResults {
        strategy_sha256: sha.clone(),
        ..vike_analytics::results::TradingResults::from_record(
            Some("kept".to_string()),
            &vike_analytics::TradingRecord::default(),
            252.0,
        )
    };
    let forecast = vike_model::ForecastRow {
        timestamp: 60_000,
        symbol: "BTCUSDT".to_string(),
        forecast: vike_model::Forecast::new(0.25, 60_000, Some(0.5)).unwrap(),
    };
    let forecasts = vike_runs::RunForecasts::bounded(&[forecast]);
    let single = BacktestReportWire { results, forecasts, trade_ledger: None, series: None };
    let report = ReportKindWire::Backtest(Box::new(single)).into_report();
    let kept = |form: KeptForm| Kept {
        key: InputKey::parse("k"),
        strategy_sha256: Sha256::parse(&sha),
        bytes: rmp_serde::to_vec_named(&KeptStored { reads: Vec::new(), answer: form }).unwrap(),
        shared: None,
    };
    let made = |runs: &std::path::Path| {
        let scan = vike_runs::scan_runs(runs);
        assert_eq!(scan.runs.len(), 1, "{:?}", scan.diagnostics);
        let dir = &scan.runs[0].dir;
        let stored = vike_runs::read_section(dir, vike_runs::KEPT_SECTION).unwrap();
        let stored: KeptStored = rmp_serde::from_slice(&stored).unwrap();
        rmp_serde::to_vec_named(&kept_answer(dir, stored).unwrap()).unwrap()
    };
    let clock = || 1_800_000_000_000_i64;

    // A whole single report: its text, its forecasts LAST, made from its answer and its forecasts.
    let runs = ScratchRuns::new();
    let request = Request::RunBacktest("name = \"kept\"\n".to_string());
    let mut begun = start(&request, &clock).expect("a saved request");
    begun.kept = Some(kept(KeptForm::Report));
    save(Response::Report(report.clone()), None, None, Some(begun), runs.path(), &clock, None);
    let text = report.whole_text().unwrap();
    assert!(text.contains(",\"forecasts\":{"), "the forecasts ride the whole text: {text}");
    let answer = KeptReply::Report(text.as_str().into());
    let before = Before { reads: &[], answer: &answer, points: &[], rows: &[] };
    assert_eq!(made(runs.path()), rmp_serde::to_vec_named(&before).unwrap(), "a whole report");

    // A summarized single run: its point 0 with its held names blank, its points with every trade.
    let runs = ScratchRuns::new();
    let trade = vike_model::Trade {
        entry_price: 100.0,
        exit_price: 101.5,
        size: 2.0,
        pnl: 3.0,
        commissions: 0.1,
        entry_timestamp: 0,
        exit_timestamp: 60_000,
        symbol: "BTCUSDT".to_string(),
        mae: 0.01,
        mfe: 0.02,
        is_long: false,
    };
    let point = RunSummaryDocument { run: "job-1".to_string(), ..kept_point("") };
    let points = vec![(point.clone(), vec![trade.clone(), trade])];
    // Kept as a list, as every run kept one before 2026-12-28: `Some` encodes as the list it holds.
    let kept_points: Vec<_> =
        points.iter().map(|(point, trades)| (point.clone(), Some(trades.clone()))).collect();
    let summarized = Request::Summarized(Box::new(request));
    let mut begun = start(&summarized, &clock).expect("a saved request");
    begun.kept = Some(kept(KeptForm::RunSummary));
    let run = StudioRun::of("name = \"kept\"\n".to_string(), Response::Report(report));
    let curve = vike_runs::RunEquityCurve { equity: vec![1.0, 2.0], timestamp: vec![0, 60_000] };
    let saved = crate::run_summary::points_saved(&kept_points).unwrap();
    save_studio(run, Some(&curve), None, saved.as_ref(), Some(begun), runs.path(), &clock, None)
        .expect("saved");
    let answer = KeptReply::RunSummary(Box::new(RunSummaryDocument {
        run: String::new(),
        saved_run: String::new(),
        ..point
    }));
    let before = Before { reads: &[], answer: &answer, points: &points, rows: &[] };
    assert_eq!(made(runs.path()), rmp_serde::to_vec_named(&before).unwrap(), "a summary");
}

/// **A repeat that asks for the trade list runs again** (decision 0078's amendment of 2026-12-28): a saved run whose
/// profile kept no list (no trade section) answers a repeat of its own profile, its trades' read refused in words; the
/// same profile WITH `[report] closed_trades_list = true` is another key (the key holds the parsed profile,
/// [`parsed_profile`]), so its lookup misses the run that kept none and the run is made again.
#[test]
fn a_repeat_asking_for_the_trade_list_misses_the_saved_run_that_kept_none() {
    let Request::Summarized(inner) = profile_run("4000000000") else {
        unreachable!("a summarized run")
    };
    let Request::RunBacktest(no_list) = *inner else { unreachable!("a RunBacktest") };
    let with_list = format!("{no_list}\n[report]\nclosed_trades_list = true\n");
    let models = BTreeMap::new();
    let key = |profile: &str| {
        let request = Request::Summarized(Box::new(Request::RunBacktest(profile.to_string())));
        super::input_key("hub", "s", b"so", &models, &request).expect("a key").0
    };
    let (kept_none, asked_for_the_list) = (key(&no_list), key(&with_list));
    assert_ne!(kept_none, asked_for_the_list, "the key holds the key that keeps the list");
    let runs = ScratchRuns::new();
    let root = runs.path();
    let id = "1763600020-aa-0";
    let (stored, detail) = kept_summary(&kept_none);
    let mut sections = point_sections(&[(kept_point(""), None)]);
    assert!(
        !sections.iter().any(|(name, _)| *name == vike_runs::TRADES_SECTION),
        "it kept no list"
    );
    sections.extend([(vike_runs::KEPT_SECTION, stored), curve_section()]);
    plant_holding(root, id, id, detail, &sections);
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(vike_data::HistoryStoreMemory::new());
    let local = vike_hub_protocol::access::LOCAL_USER_ID;
    let study = StudyDirs { runs_root: root.to_path_buf(), ..StudyDirs::working_directory() };
    let ask = |key: &str| {
        let reusable = reusable_as(key, None);
        super::answer(&reusable, &study, &store, local, &mut None, &vike_model::ClockLive)
    };
    let Some(Response::RunSummary(summary)) = ask(&kept_none) else {
        panic!("a repeat of its own profile is answered from its saved run");
    };
    assert_eq!(summary.answered_from_saved_run, id);
    let held =
        crate::run_summary::HeldAs { held: &study.held, runs_root: root, run: id, user: local };
    match crate::run_summary::trades_page(held, None, 0, 10) {
        Response::Refused(refusal) => {
            assert_eq!(refusal.id, "backtest.read.no_trade_list", "{}", refusal.text);
            assert!(
                refusal.text.contains("[report] closed_trades_list = true"),
                "{}",
                refusal.text
            );
        }
        other => panic!("its trades' read is refused in words: {other:?}"),
    }
    assert!(ask(&asked_for_the_list).is_none(), "asked with the list, it runs again");
}
