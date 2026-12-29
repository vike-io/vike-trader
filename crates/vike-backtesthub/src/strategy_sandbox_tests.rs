//! The route's predicate, the backtest's mount facts, and the history channel end to end in one process
//! (a `PipeHistStore` on one end of two pipes, the parent's `answer` on the other).

use vike_backtesthub_client::proto::Request;

use super::{facts_of, rust_files_of};
use crate::studio_run::StrategyFiles;

/// The ONE `.rs` table `request` routes to a child ([`rust_files_of`], a run of one mount): its path, its text and
/// sha256, and its SDK.
fn one_rust_file_of(
    request: &Request,
    files: &StrategyFiles,
) -> Option<(String, vike_backtest::run::StrategySource, Option<u32>)> {
    let mut tables = rust_files_of(request, files)?.expect("no script's refused read here");
    assert_eq!(tables.len(), 1, "one mount");
    let (table, source) = tables.pop()?;
    Some((table.file, source, table.sdk))
}

/// A process with no builder runs the artifact already built from the text, named by its path under the
/// builds directory (`sdk-N/<folder>/<sha256>.so`, decision 0296): never one of the layout before SDKs,
/// and nothing when none is built.
#[test]
fn with_no_builder_the_artifact_already_built_is_run() {
    let builds = tempfile::tempdir().expect("builds");
    let sha = "ab".repeat(32);
    let plant = |relative: &str| {
        let path = builds.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        std::fs::write(path, b"so").expect("the artifact");
    };
    assert_eq!(super::already_built(builds.path(), &sha), None, "nothing built");
    plant(&format!("0123abcd/{sha}.so"));
    assert_eq!(super::already_built(builds.path(), &sha), None, "the layout before SDKs");
    plant(&format!("sdk-dev/0123abcd/{sha}.so"));
    let found = super::already_built(builds.path(), &sha);
    assert_eq!(found, Some(format!("sdk-dev/0123abcd/{sha}.so")));
}

/// A sandboxed child's run of a file built against SDK 7 (an override: the child read 7 off its artifact's
/// path, `vike_strategy_sandbox::artifact_of`) records 7 in its report, `TradingResults::strategy_sdk`; a run
/// of a file with none records none and writes no key. In process: the child's own dispatch over the loaded
/// file (`loaded_strategy_files`), a do-nothing strategy, an hour of bars.
#[test]
fn the_sdk_a_loaded_file_was_built_against_is_what_its_report_records() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use vike_backtesthub_client::proto::Response;
    use vike_data::{HistoryStore, HistoryStoreMemory};
    use vike_marketdata::Bar;

    use super::loaded_strategy_files;
    use crate::backtesthub_server::StudyDirs;
    use crate::studio_run::StrategyFileBuild;

    struct Idle;
    impl vike_model::Strategy<vike_simulator::OrderBrokerSimulator> for Idle {}

    let memory = HistoryStoreMemory::new();
    let bars: Vec<Bar> = (0..60i64)
        .map(|i| Bar {
            timestamp: i * 60_000,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.0 + (i % 3) as f64,
            volume: 1.0,
            symbol: Some("BTCUSDT".into()),
        })
        .collect();
    memory
        .append_bars(
            vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
            "BTCUSDT",
            vike_marketdata::interval::BarInterval::Time {
                count: 1,
                unit: vike_marketdata::interval::TimeUnit::Minute,
            },
            &bars,
            None,
        )
        .expect("seed bars");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(memory);
    let text = "//! A.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! ```\npub fn x() {}\n";
    let profile = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1m\"\nkind = \"bar\"\n\
                   from = \"0\"\nto = \"100000000\"\n[account]\ninitial_capital = 1000.0\n[strategy]\nfile = \"other/a.rs\"\n";
    for sdk in [Some(7), None] {
        let request = Request::RunBacktest(profile.to_string());
        let build: StrategyFileBuild = Box::new(|_params, _facts| Ok(Box::new(Idle)));
        let strategies = loaded_strategy_files(
            &request,
            vec![(Ok((build, None, None)), sdk)],
            vec![(text.to_string(), BTreeMap::new())],
        );
        let study = StudyDirs { strategies, ..StudyDirs::working_directory() };
        let answer =
            crate::backtesthub_server::dispatch::handle_request_here(request, &store, &study, None);
        let Response::Report(report) = answer else { panic!("a report, got {answer:?}") };
        let json = report.whole_text().expect("its document");
        let compact = json.replace([' ', '\n'], "");
        match sdk {
            Some(_) => assert!(compact.contains("\"strategy_sdk\":7"), "{json}"),
            None => assert!(!json.contains("strategy_sdk"), "no key without an SDK: {json}"),
        }
    }
}

/// A backtest profile (`RunBacktest`) of the file `path` over binance `BTCUSDT` 1m bars, `params_toml` its
/// `[strategy.params]` table: what every client sends since the Studio verbs were retired.
fn file(path: &str, params_toml: &str) -> Request {
    Request::RunBacktest(format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1m\"\nkind = \"bar\"\n\
         from = \"0\"\nto = \"100000000\"\n[account]\ninitial_capital = 1000.0\n[strategy]\nfile = \"{path}\"\n\
         [strategy.params]\n{params_toml}\n"
    ))
}

/// A `.rs` FILE on a hub goes to a child, read as the run reads it (its text and sha256); a `.rhai` file (an
/// editor buffer's draft among them), a process that builds `.rs` files itself, and a file the read refuses all
/// stay in this process, where the run answers them in their own words.
#[test]
fn only_a_readable_rs_file_on_a_hub_goes_to_a_child() {
    let dir = tempfile::tempdir().expect("strategies folder");
    let text = "//! A.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! [params.every]\n//! type = \"integer\"\n//! ```\npub fn x() {}\n";
    std::fs::create_dir_all(dir.path().join("other")).expect("folder");
    std::fs::write(dir.path().join("other/a.rs"), text).expect("a.rs");
    std::fs::write(dir.path().join("other/b.rhai"), text).expect("b.rhai");
    let hub = StrategyFiles::hub(vike_strategy::file::scan::StrategyRoots::mine_only(
        dir.path().to_path_buf(),
    ));

    let (path, source, sdk) =
        one_rust_file_of(&file("other/a.rs", "every = 3"), &hub).expect("routed");
    assert_eq!(path, "other/a.rs");
    assert_eq!(sdk, None, "a profile naming no SDK: the file's own pin builds");
    assert_eq!(*source.text, *text);
    assert_eq!(source.sha256, vike_hub_protocol::hash::sha256_hex(text.as_bytes()));

    assert!(one_rust_file_of(&file("other/b.rhai", ""), &hub).is_none(), "Rhai runs here");
    assert!(one_rust_file_of(&file("other/missing.rs", ""), &hub).is_none(), "the read refuses it");
    assert!(one_rust_file_of(&file("other/a.rs", "fast = 1"), &hub).is_none(), "undeclared key");
    assert!(
        one_rust_file_of(
            &file("other/a.rs", ""),
            &StrategyFiles::stand_in(vike_strategy_lab::stand_in)
        )
        .is_none()
    );
    assert!(one_rust_file_of(&Request::Ping, &hub).is_none());
}

/// A backtest profile's `[strategy] sdk = N` is what the hub hands the builder for its `.rs` file
/// (decision 0296's override), on every profile verb; a profile without the key hands `None`.
#[test]
fn a_profiles_sdk_override_reaches_the_build() {
    let dir = tempfile::tempdir().expect("strategies folder");
    let text = "//! A.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! ```\npub fn x() {}\n";
    std::fs::create_dir_all(dir.path().join("other")).expect("folder");
    std::fs::write(dir.path().join("other/a.rs"), text).expect("a.rs");
    let hub = StrategyFiles::hub(vike_strategy::file::scan::StrategyRoots::mine_only(
        dir.path().to_path_buf(),
    ));
    let profile = |sdk_line: &str| {
        format!(
            "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1h\"\nkind = \"bar\"\n\
             from = \"2026-01-01T00\"\nto = \"2026-01-02T00\"\n[account]\ninitial_capital = 1000.0\n\
             [strategy]\nfile = \"other/a.rs\"\n{sdk_line}"
        )
    };
    let pinned = profile("sdk = 7\n");
    for request in [
        Request::RunBacktest(pinned.clone()),
        Request::Summarized(Box::new(Request::RunBacktest(pinned.clone()))),
        Request::RunWalkforwardProfile { profile_toml: pinned.clone() },
    ] {
        let (_, _, sdk) = one_rust_file_of(&request, &hub).expect("routed");
        assert_eq!(sdk, Some(7));
    }
    let (_, _, sdk) = one_rust_file_of(&Request::RunBacktest(profile("")), &hub).expect("routed");
    assert_eq!(sdk, None);
}

/// A `type = "model"` key: the hub reads the named run's `model.txt` (and only a run of its own runs root),
/// the child's builder hands the file that TEXT where the request wrote the run id, and a run id the hub
/// did not read (a sweep axis) or cannot read refuses by name.
#[test]
fn a_model_key_crosses_as_the_runs_text_and_the_request_keeps_the_id() {
    use std::sync::{Arc, Mutex};

    use vike_backtest::run::profile::ProfileStrategy;
    use vike_model::params::{ParamValue, Params};

    use super::{loaded_strategy_files, model_texts_of};
    use crate::studio_run::{RustFileBuild, StrategyFileBuild};

    const MODEL: &str = "tree\nversion=v4\nend of trees\n";
    let dir = tempfile::tempdir().expect("strategies folder");
    let runs = crate::scratch_runs::ScratchRuns::new();
    let text = "//! M.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! [params.model]\n//! type = \"model\"\n//! [params.every]\n//! type = \"integer\"\n//! ```\npub fn x() {}\n";
    std::fs::create_dir_all(dir.path().join("other")).expect("folder");
    std::fs::write(dir.path().join("other/m.rs"), text).expect("m.rs");
    let run = runs.path().join("1763251200-study-0");
    let manifest = "{\"run_id\":\"1763251200-study-0\",\"kind\":\"study\",\"produced_by\":\"study\",\
                    \"started_at\":\"2026-11-16T00:00:00Z\",\"finished_at\":\"2026-11-16T00:00:01Z\",\
                    \"git_sha\":null,\"config\":{},\"detail\":{}}";
    let mut parts = vike_runs::RunWriter::create_in(&run).expect("a run");
    parts.file(vike_runs::MODEL_ARTIFACT, MODEL.as_bytes()).expect("model");
    parts.finish_run(&serde_json::from_str(manifest).expect("a manifest")).expect("saved");
    let hub = StrategyFiles::hub(vike_strategy::file::scan::StrategyRoots::mine_only(
        dir.path().to_path_buf(),
    ));

    let request = file("other/m.rs", "model = \"1763251200-study-0\"\nevery = 3\n");
    let Some(Ok(mut tables)) = rust_files_of(&request, &hub) else { panic!("routed") };
    let (table, source) = tables.remove(0);
    let models = model_texts_of(&table.params, &source, runs.path()).expect("the run reads");
    assert_eq!(models.get("1763251200-study-0").map(String::as_str), Some(MODEL));
    assert_eq!(models.len(), 1);

    let seen = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&seen);
    let build: StrategyFileBuild = Box::new(move |params_toml: &str, _facts: &str| {
        *kept.lock().expect("lock") = params_toml.to_string();
        Err("seen".to_string())
    });
    let loaded = loaded_strategy_files(
        &request,
        vec![(Ok((build, None, None)), None)],
        vec![(source.text.to_string(), models)],
    );
    let RustFileBuild::Loaded(mounts) = loaded.rust else {
        panic!("a loaded file");
    };
    let params = |toml_text: &str| -> Params { toml::from_str(toml_text).expect("params") };
    let mut config = ProfileStrategy::new("other/m.rs", params("model = \"1763251200-study-0\""));
    config.builder = mounts[0].builder.clone();
    assert!(config.build().is_err(), "the stand-in build stops after it saw the params");
    let crossed = params(&seen.lock().expect("lock"));
    assert_eq!(crossed.get("model").and_then(ParamValue::as_str), Some(MODEL));
    assert_eq!(
        config.params.get("model").and_then(ParamValue::as_str),
        Some("1763251200-study-0"),
        "the run's own params keep the id"
    );

    config.params = params("model = \"1763251200-other-0\"");
    let refused = config.build().err().expect("an id the hub did not read").to_string();
    assert!(refused.contains("the hub read no model for it"), "{refused}");

    let gone = params("model = \"1763251200-gone-0\"\n");
    let why = model_texts_of(&gone, &source, runs.path()).expect_err("no such run");
    assert!(why.starts_with("`model` names model run \"1763251200-gone-0\": no "), "{why}");
    let plain = params("every = 3\n");
    assert!(model_texts_of(&plain, &source, runs.path()).expect("nothing").is_empty());
}

/// **A child that loaded several mounts' files builds each by its mount** (decision 0281's portfolio, one child): the
/// mount's own builder and the mount's own text (its header judges the mount's params), a mount past the files it was
/// handed refused by name, and the one-table entry (`StrategyFiles::prepare`) refused rather than building every table
/// with the first mount's file. A `[strategy]` profile is one mount: a second mount states no symbol.
#[test]
fn each_loaded_mount_builds_by_its_own_index() {
    use std::collections::BTreeMap;

    use vike_backtest::run::profile::ProfileStrategy;
    use vike_model::params::Params;

    use super::loaded_strategy_files;
    use crate::studio_run::StrategyFileBuild;

    let header = |key: &str| {
        format!(
            "//! A.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! [params.{key}]\n//! \
             type = \"integer\"\n//! ```\npub fn x() {{}}\n"
        )
    };
    let refusing = |word: &'static str| -> StrategyFileBuild {
        Box::new(move |_params, _facts| Err(format!("built by mount {word}")))
    };
    let request = file("other/a.rs", "");
    let files = loaded_strategy_files(
        &request,
        vec![
            (Ok((refusing("zero"), None, None)), None),
            (Ok((refusing("one"), None, None)), Some(3)),
        ],
        vec![(header("every"), BTreeMap::new()), (header("fast"), BTreeMap::new())],
    );
    let table = |key: &str| {
        let params: Params = toml::from_str(&format!("{key} = 1")).expect("params");
        ProfileStrategy::new("other/a.rs", params)
    };
    let built = |mount: usize, key: &str| -> String {
        let mut strategy = table(key);
        match files.prepare_mount(mount, &mut strategy) {
            Ok(()) => strategy.build().err().expect("the stand-in refuses").to_string(),
            Err(e) => format!("not prepared: {e}"),
        }
    };
    assert!(built(0, "every").contains("built by mount zero"), "{}", built(0, "every"));
    assert!(built(1, "fast").contains("built by mount one"), "{}", built(1, "fast"));
    assert!(
        built(1, "every").starts_with("not prepared"),
        "mount 1's own header judges its params"
    );
    let mut second = table("fast");
    files.prepare_mount(1, &mut second).expect("mount 1");
    assert_eq!(second.source.as_ref().and_then(|source| source.sdk), Some(3), "its own SDK");
    let past = built(2, "every");
    assert!(past.contains("is mount 2") && past.contains("loaded 2 mount file(s)"), "{past}");
    let one_table = files.prepare(&mut table("every")).expect_err("ambiguous").to_string();
    assert!(one_table.contains("prepare_mount"), "{one_table}");

    let profile = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\", \"ETHUSDT\"]\ninterval = \"1h\"\n\
                   kind = \"bar\"\nfrom = \"2026-01-01T00\"\nto = \"2026-01-02T00\"\n[account]\ninitial_capital = 1000.0\n\
                   [strategy]\nfile = \"other/a.rs\"\n";
    let request = Request::RunBacktest(profile.to_string());
    let symbol = |mount| {
        serde_json::from_str::<vike_model::params::MountFacts>(&facts_of(&request, mount))
            .expect("facts JSON")
            .symbol
    };
    assert_eq!((symbol(0), symbol(1)), (Some(vike_marketdata::Symbol::new("BTCUSDT")), None));
}

/// **A child runs exactly the mounts it loaded** (decision 0281's portfolio, one child): a start message naming another
/// count of mounts than the artifacts it was named is refused before anything runs (exit 3, its own build the only
/// frame it wrote); two and two run, and a `[strategy]` profile over two loaded mounts (one table) is refused by the
/// one-table entry, never built with the first mount's file.
#[test]
fn a_child_runs_exactly_the_mounts_it_loaded() {
    use std::collections::BTreeMap;
    use std::io::Read;
    use std::process::ExitCode;

    use vike_backtesthub_client::proto::Response;
    use vike_hub_protocol::child_pipe::{
        check_build, read_message, send_build, write_message_named,
    };

    use super::wire::{ChildFrame, ChildRequest};

    const BUILD: &str = "the build";
    let profile = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1h\"\nkind = \"bar\"\n\
                   from = \"2026-01-01T00\"\nto = \"2026-01-02T00\"\n[account]\ninitial_capital = 1000.0\n\
                   [strategy]\nfile = \"other/a.rs\"\n";
    let request = Request::RunBacktest(profile.to_string());
    let no_models = BTreeMap::<String, String>::new();
    let answered = |mounts: usize| {
        let mut input = Vec::new();
        send_build(&mut input, BUILD).expect("the hub's build");
        let first = ChildRequest {
            request: &request,
            paramscan_threads: 1,
            mounts: vec![("", &no_models); mounts],
            indicators: Vec::new(),
        };
        write_message_named(&mut input, &first).expect("the start message");
        let (mut said, output) = std::io::pipe().expect("pipe");
        let builds = vec![(Err("not loaded".into()), None), (Err("not loaded".into()), None)];
        let code = super::serve_child(
            Box::new(std::io::Cursor::new(input)),
            Box::new(output),
            None,
            BUILD,
            builds,
        );
        let mut written = Vec::new();
        said.read_to_end(&mut written).expect("its output");
        (format!("{code:?}"), written)
    };

    let (code, written) = answered(1);
    assert_eq!(code, format!("{:?}", ExitCode::from(3)), "one mount for two artifacts");
    let mut own = Vec::new();
    send_build(&mut own, BUILD).expect("a build");
    assert_eq!(written, own, "nothing but its own build");

    let (code, written) = answered(2);
    assert_eq!(code, format!("{:?}", ExitCode::SUCCESS));
    let mut frames = written.as_slice();
    check_build(&mut frames, BUILD, "the child").expect("its build");
    let ChildFrame::Answer(answer) = read_message(&mut frames).expect("a frame") else {
        panic!("the answer is its first frame after the build");
    };
    let Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: why, .. }) = &*answer
    else {
        panic!("a refusal, got {answer:?}")
    };
    assert!(why.contains("prepare_mount"), "{why}");
}

/// A backtest states its symbol and interval alone, and a request with no profile states nothing.
#[test]
fn a_backtest_states_its_symbol_and_interval_alone() {
    let facts: vike_model::params::MountFacts =
        serde_json::from_str(&facts_of(&file("drafts/0123456789abcdef.rhai", ""), 0))
            .expect("facts JSON");
    assert_eq!(
        facts,
        vike_model::params::MountFacts {
            symbol: Some(vike_marketdata::Symbol::new("BTCUSDT")),
            interval: vike_marketdata::interval::BarInterval::from_word("1m"),
            ..Default::default()
        }
    );
    let none = vike_model::params::MountFacts::default();
    assert_eq!(facts_of(&Request::Ping, 0), serde_json::to_string(&none).expect("json"));
}

/// Only a child that serves ONE run (a profile's single backtest, summarized or not) keeps no bar frame; a scan, a
/// walk, a permutation test and a profile that does not parse keep them, as every child did.
#[test]
fn only_a_single_runs_child_reads_each_series_once() {
    use super::pipe_store::reads_again;
    let profile = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
                   interval = \"1m\"\nfrom = \"0\"\nto = \"100000000\"\n\n[account]\ninitial_capital = 1000.0\n\n\
                   [strategy]\nfile = \"other/a.rs\"\n";
    let single = Request::RunBacktest(profile.to_string());
    let permutation =
        Request::RunBacktest(format!("{profile}\n[permutation]\npermutations = 5\nseed = 3\n"));
    let summarized = |request: &Request| Request::Summarized(Box::new(request.clone()));
    for once in [&single, &summarized(&single)] {
        assert!(!reads_again(once), "{once:?}");
    }
    let walk = Request::RunWalkforwardProfile { profile_toml: profile.to_string() };
    let scan = Request::RunParamscanProfile {
        profile_toml: profile.to_string(),
        rank_by: None,
        search: None,
    };
    let broken = Request::RunBacktest("not a profile".to_string());
    for again in [&permutation, &walk, &scan, &summarized(&permutation), &broken] {
        assert!(reads_again(again), "{again:?}");
    }
}

mod channel {
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use vike_backtesthub_client::proto::Request;
    use vike_data::{HistoryStore, HistoryStoreError, HistoryStoreMemory, TimestampRange};
    use vike_datahub_client::proto::BAR_COLUMNS;
    use vike_hub_protocol::child_pipe::{read_message, write_message};
    use vike_marketdata::Bar;

    use super::super::pipe_store::PipeHistStore;
    use super::super::relay;
    use super::super::wire::{
        BARS_PER_FRAME, ChildFrame, ReadAnswerFrame, StoreRead, bar_part_into, push_bar_part,
        row_count,
    };

    /// `n` bars, the sixth with a NaN close and the seventh an infinite volume: every price bit crosses, where
    /// JSON would have written `null` and refused to read it back.
    fn bars(n: usize) -> Vec<Bar> {
        (0..n)
            .map(|i| Bar {
                timestamp: 60_000 * i as i64,
                open: 100.0 + i as f64 / 7.0,
                high: 101.0 + i as f64 / 7.0,
                low: 99.0 + i as f64 / 7.0,
                close: if i == 5 { f64::NAN } else { 100.5 + i as f64 / 3.0 },
                volume: if i == 6 { f64::INFINITY } else { 1.0 / (i as f64 + 3.0) },
                // Runs of a symbol and of none, so the symbol column's run-length coding is crossed.
                symbol: (i % 7 < 4).then(|| "BTCUSDT".into()),
            })
            .collect()
    }

    /// A bar's every field, floats by their bits: what a bar part carries of it.
    fn bits(b: &Bar) -> (i64, [u64; 5], Option<String>) {
        let f = [b.open, b.high, b.low, b.close, b.volume];
        (b.timestamp, f.map(f64::to_bits), b.symbol.map(String::from))
    }

    /// The child's store on one end, the parent's answers on the other: what `relay` does for every
    /// `ChildFrame::Read`, counted. The store keeps every answer ([`PipeHistStore::new`]).
    fn serve(store: HistoryStoreMemory) -> (Arc<PipeHistStore>, Arc<AtomicUsize>) {
        serve_as(store, PipeHistStore::new)
    }

    /// [`serve`] over any parent `store`, the child's store opened by `open`.
    fn serve_as(
        store: impl HistoryStore + Send + Sync + 'static,
        open: impl FnOnce(Box<dyn std::io::Read + Send>, Box<dyn Write + Send>) -> PipeHistStore,
    ) -> (Arc<PipeHistStore>, Arc<AtomicUsize>) {
        let (mut from_child, child_out) = std::io::pipe().expect("pipe up");
        let (child_in, mut to_child) = std::io::pipe().expect("pipe down");
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        std::thread::spawn(move || {
            while let Ok(ChildFrame::Read(read)) = read_message(&mut from_child) {
                counted.fetch_add(1, Ordering::Relaxed);
                relay::answer(&mut to_child, &store, read, None).expect("answer");
            }
        });
        let pipe = open(Box::new(child_in), Box::new(child_out));
        (Arc::new(pipe), reads)
    }

    /// **A child that serves ONE run keeps no bar frame** (`pipe_store::reads_again`): its bars are a keeping
    /// child's bit for bit, read into one buffer, and a repeat read crosses the channel again because nothing of the
    /// answer was kept; every other answer is still kept. A scan's child keeps its bars, and a repeat stays in it.
    #[test]
    fn a_single_runs_child_keeps_no_bar_frame_and_a_scans_child_does() {
        let rows = bars(BARS_PER_FRAME * 2 + 17);
        let seeded = || {
            let store = HistoryStoreMemory::new();
            store
                .append_bars(
                    vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                    "BTCUSDT",
                    vike_marketdata::interval::BarInterval::Time {
                        count: 1,
                        unit: vike_marketdata::interval::TimeUnit::Minute,
                    },
                    &rows,
                    None,
                )
                .expect("seed");
            store
        };
        let read = |pipe: &PipeHistStore| {
            pipe.load_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                TimestampRange::all(),
            )
            .expect("piped read")
        };
        let single = super::file("other/a.rs", "");
        let Request::RunBacktest(profile_toml) = single.clone() else { unreachable!("a profile") };
        let scan = Request::RunParamscanProfile { profile_toml, rank_by: None, search: None };
        let (once, once_reads) =
            serve_as(seeded(), |i, o| PipeHistStore::serving(&single, i, o, None));
        let (kept, kept_reads) =
            serve_as(seeded(), |i, o| PipeHistStore::serving(&scan, i, o, None));

        let (first, keeping) = (read(&once), read(&kept));
        assert!(first.iter().map(bits).eq(keeping.iter().map(bits)), "the same bars, bit for bit");
        assert_eq!(first.capacity(), first.len(), "sized once, from the count the parent sent");
        let again = read(&once);
        assert!(again.iter().map(bits).eq(first.iter().map(bits)));
        assert_eq!(once_reads.load(Ordering::Relaxed), 2, "a single run's child kept no bar frame");
        read(&kept);
        assert_eq!(kept_reads.load(Ordering::Relaxed), 1, "a scan's child keeps its bars");

        once.list_series().expect("a row answer");
        once.list_series().expect("the same answer, kept");
        assert_eq!(once_reads.load(Ordering::Relaxed), 3, "every other answer is still kept");
    }

    /// **The child asks its parent for the kept rows of the venues it reads** (they are not in the start message): one
    /// read answers those venues' rows and splits as the parent's store gives them, a repeat stays in the child, and
    /// an ask of every venue answers the whole lists.
    #[test]
    fn the_kept_rows_of_named_venues_cross_on_demand() {
        let contract = || vike_model::Contract::Fx(vike_model::ContractFx::default());
        use vike_model::Venue;
        let rows = vec![
            vike_model::Instrument::new(Venue::Binance, "BTCUSDT", "BTC", "USDT", contract()),
            vike_model::Instrument::new(Venue::Okx, "BTC-USDT", "BTC", "USDT", contract()),
            vike_model::Instrument::new(Venue::Binance, "ETHUSDT", "ETH", "USDT", contract()),
        ];
        let store = HistoryStoreMemory::new();
        store.serve_kept_instruments(rows.clone());
        let binance = [vike_model::SeriesOrigin::venue(vike_model::Venue::Binance)];
        let expected = store.kept_instruments_and_splits_of(&binance);
        let (pipe, reads) = serve(store);

        let (got, splits) = pipe.kept_instruments_and_splits_of(&binance);
        assert_eq!(got.expect("rows"), expected.0.expect("rows"));
        assert_eq!(splits.expect("splits"), expected.1.expect("splits"));
        let again = pipe.kept_instruments_and_splits_of(&binance).0.expect("cached").expect("rows");
        let symbols: Vec<&str> = again.iter().map(|r| r.raw_symbol.as_str()).collect();
        assert_eq!(symbols, ["BTCUSDT", "ETHUSDT"]);
        assert_eq!(reads.load(Ordering::Relaxed), 1, "the repeat read must not cross the channel");
        assert_eq!(pipe.kept_instruments().expect("every venue's"), Some(rows));
    }

    /// **A run is handed the kept rows its names read, not its venue's whole list** (the owner's yes of 2026-12-29:
    /// the datahub, holding the list parsed, answers those rows alone, so neither the hub nor its child decodes the
    /// venue's 2 211): over a served datahub keeping binance's list of many coins, `read_kept_rows` at the door
    /// (`HistoryStoreDatahub`) and in the child (its `PipeHistStore`, relayed to the same datahub) holds BTCUSDT's
    /// row alone and reads the typed name to its store name. Another venue's list is not asked.
    #[test]
    fn a_run_is_handed_the_kept_rows_its_names_read_alone() {
        use vike_model::Venue;
        let instruments = tempfile::tempdir().expect("a project's kept lists");
        for (venue, coins) in [(Venue::Binance, 40), (Venue::Okx, 3)] {
            let row = |symbol: String, base: String| {
                vike_model::Instrument::new(
                    venue,
                    symbol,
                    base,
                    "USDT",
                    vike_model::Contract::CryptoSpot,
                )
            };
            let mut rows: Vec<_> =
                (0..coins).map(|i| row(format!("S{i}USDT"), format!("S{i}"))).collect();
            rows.push(row("BTCUSDT".into(), "BTC".into()));
            let list = vike_catalog::VenueInstrumentList {
                venue: venue.word().into(),
                refreshed_ms: Some(1_794_124_800_000),
                truncated: false,
                last_error: None,
                last_try_ms: Some(1_794_124_800_000),
                instruments: rows,
                added_by_operator: Vec::new(),
            };
            vike_datahub::instrument_lists::write_list(instruments.path(), &list).expect("a list");
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
        let addr = listener.local_addr().expect("the bound address").to_string();
        let held: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
        let lanes = vike_datahub::server::ServerLanes {
            instruments: Some(instruments.path().to_path_buf()),
            ..vike_datahub::server::ServerLanes::default()
        };
        std::thread::spawn(move || {
            let timings = vike_datahub::server::ServerTimings::PRODUCTION;
            let _ = vike_datahub::server::serve_with_lanes(
                listener, held, None, None, None, None, lanes, None, timings,
            );
        });
        let held_by = |store: &dyn HistoryStore| {
            let profile_toml = "[data]\nvenue = \"binance\"\nsymbols = [\"btcusdt\"]\nkind = \"bar\"\n\
                interval = \"1m\"\nfrom = \"0\"\nto = \"100000000\"\n\n[account]\ninitial_capital = 1000000.0\n\n\
                [strategy]\nfile = \"other/a.rs\"\n";
            let mut profile =
                vike_backtest::run::profile::ProfileBacktest::from_toml_str(profile_toml)
                    .expect("a profile");
            profile.read_kept_rows(store).expect("resolved");
            let lists = profile.kept.lists.as_deref().expect("the lists served");
            let rows: Vec<String> =
                lists.iter().map(|r| format!("{} {}", r.venue.word(), r.raw_symbol)).collect();
            (profile.data.symbols, rows)
        };
        let alone = (vec!["BTCUSDT".to_string()], vec!["binance BTCUSDT".to_string()]);
        let door = vike_datahub_client::HistoryStoreDatahub::new(addr.clone());
        assert_eq!(held_by(&door), alone, "the door holds its name's row alone");
        let (child, _) =
            serve_as(vike_datahub_client::HistoryStoreDatahub::new(addr), PipeHistStore::new);
        assert_eq!(held_by(child.as_ref()), alone, "the child holds its name's row alone");
    }

    /// More rows than one part carries cross bit for bit, the second read of the same series comes from
    /// the cache, and the parent store's error and an unserved verb keep their words.
    #[test]
    fn the_parent_stores_answers_cross_whole_and_a_repeat_read_stays_in_the_child() {
        let rows = bars(BARS_PER_FRAME * 2 + 17);
        let store = HistoryStoreMemory::new();
        store
            .append_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                &rows,
                None,
            )
            .expect("seed");
        let expected = store
            .load_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                TimestampRange::all(),
            )
            .expect("read");
        let (pipe, reads) = serve(store);

        let got = pipe
            .load_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                TimestampRange::all(),
            )
            .expect("piped read");
        assert_eq!(got.len(), rows.len());
        assert_eq!(got.capacity(), got.len(), "sized once, from the count the parent sent first");
        assert!(expected.iter().any(|b| b.close.is_nan()), "the NaN row is in the store");
        assert!(
            got.iter().map(bits).eq(expected.iter().map(bits)),
            "every bar must cross bit for bit, NaN and infinity included"
        );
        let again = pipe
            .load_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                TimestampRange::all(),
            )
            .expect("cached");
        assert!(again.iter().map(bits).eq(got.iter().map(bits)));
        assert_eq!(again.capacity(), again.len(), "a repeat read replays the count");
        assert_eq!(reads.load(Ordering::Relaxed), 1, "the repeat read must not cross the channel");

        let empty = pipe
            .load_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "ETHUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                TimestampRange::all(),
            )
            .expect("empty");
        assert!(empty.is_empty());

        match pipe.append_bars(
            vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
            "BTCUSDT",
            vike_marketdata::interval::BarInterval::Time {
                count: 1,
                unit: vike_marketdata::interval::TimeUnit::Minute,
            },
            &rows,
            None,
        ) {
            Err(HistoryStoreError::Unsupported(m)) => {
                assert!(m.contains("strategy sandbox"), "{m}")
            }
            other => panic!("a write must be refused inside the child: {other:?}"),
        }
    }

    /// A part the child cannot decode fails its read, and the rest of that answer is still read through
    /// `Done`: the next read gets its own answer (the failed one was not cached), not the last one's tail.
    /// The parts are what an OLDER parent wrote (msgpack `Rows`, where a bar part is a bar-columns body) and
    /// a bar-columns part cut short.
    #[test]
    fn a_part_the_child_cannot_decode_fails_its_read_and_keeps_the_channel_in_step() {
        let store = HistoryStoreMemory::new();
        store
            .append_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                &bars(10),
                None,
            )
            .expect("seed");
        let (mut from_child, child_out) = std::io::pipe().expect("pipe up");
        let (child_in, mut to_child) = std::io::pipe().expect("pipe down");
        std::thread::spawn(move || {
            let mut first = true;
            while let Ok(ChildFrame::Read(read)) = read_message(&mut from_child) {
                if std::mem::take(&mut first) {
                    for garbage in ["not a bar part", "nor this"] {
                        write_message(&mut to_child, &ReadAnswerFrame::Rows(garbage))
                            .expect("part");
                    }
                    let mut part = Vec::new();
                    bar_part_into(&mut part, &bars(3)).expect("part");
                    let cut = &part[4..part.len() - 8];
                    to_child.write_all(&(cut.len() as u32).to_be_bytes()).expect("length");
                    to_child.write_all(cut).expect("cut part");
                    write_message(&mut to_child, &ReadAnswerFrame::<()>::Done).expect("done");
                } else {
                    relay::answer(&mut to_child, &store, read, None).expect("answer");
                }
            }
        });
        let pipe = PipeHistStore::new(Box::new(child_in), Box::new(child_out));
        match pipe.load_bars(
            vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
            "BTCUSDT",
            vike_marketdata::interval::BarInterval::Time {
                count: 1,
                unit: vike_marketdata::interval::TimeUnit::Minute,
            },
            TimestampRange::all(),
        ) {
            Err(HistoryStoreError::Io(m)) => assert!(m.contains("cannot decode"), "{m}"),
            other => panic!("a garbled part must fail its read: {other:?}"),
        }
        let again = pipe
            .load_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                TimestampRange::all(),
            )
            .expect("next read");
        assert_eq!(again.len(), 10);
    }

    /// Every answer frame body written into `buffer`, in order.
    fn bodies(buffer: &[u8]) -> Vec<Vec<u8>> {
        let mut cursor = std::io::Cursor::new(buffer);
        std::iter::from_fn(|| vike_hub_protocol::frame::read_frame_raw(&mut cursor).ok()).collect()
    }

    /// **The msgpack columns the bar relay sent until 2026-11-18** (`wire.rs`'s `BarColumns` as it stood
    /// on `e8e9577402`, its docs left out), kept as the reference the bar-columns part is held to: the same bars
    /// bit for bit (`every_read_crosses_bit_for_bit_in_the_parts_of_the_old_paging`) and the cost it
    /// replaced, measured in the same process (`measure_the_bar_relay`).
    mod msgpack_columns {
        use std::borrow::Cow;
        use std::io::Write;

        use serde::{Deserialize, Serialize};
        use vike_data::HistoryStoreError;
        use vike_hub_protocol::child_pipe::write_message;
        use vike_marketdata::Bar;

        use super::super::super::wire::{BARS_PER_FRAME, ReadAnswerFrame};

        /// The old relay's `send_bars`: every part through ONE `BarColumns` and ONE frame, then `Done`.
        pub(super) fn send(out: &mut Vec<u8>, rows: Vec<Bar>) {
            let (mut columns, mut frame) = (BarColumns::default(), Vec::new());
            for part in rows.chunks(BARS_PER_FRAME) {
                columns.fill(part);
                frame.clear();
                frame.extend_from_slice(&[0; 4]);
                rmp_serde::encode::write_named(&mut frame, &ReadAnswerFrame::Rows(&columns))
                    .expect("msgpack");
                let len = u32::try_from(frame.len() - 4).expect("a part under the cap");
                frame[..4].copy_from_slice(&len.to_be_bytes());
                out.write_all(&frame).expect("write");
            }
            let _ = std::thread::Builder::new().spawn(move || drop(rows));
            write_message(out, &ReadAnswerFrame::<()>::Done).expect("done");
        }

        /// The old child's decode of one part's body, appended to `out`.
        pub(super) fn push(body: &[u8], out: &mut Vec<Bar>) {
            match rmp_serde::from_slice::<ReadAnswerFrame<BarColumns<'_>>>(body) {
                Ok(ReadAnswerFrame::Rows(part)) => part.push_into(out).expect("columns"),
                other => panic!("not a column part: {other:?}"),
            }
        }

        #[derive(Debug, Default)]
        struct Bin<'a>(Cow<'a, [u8]>);

        impl Bin<'_> {
            fn put(&mut self, bits: u64) {
                self.0.to_mut().extend_from_slice(&bits.to_le_bytes());
            }

            fn word(&self, i: usize) -> u64 {
                let mut word = [0u8; 8];
                word.copy_from_slice(&self.0[i * 8..i * 8 + 8]);
                u64::from_le_bytes(word)
            }
        }

        impl Serialize for Bin<'_> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_bytes(&self.0)
            }
        }

        impl<'de: 'a, 'a> Deserialize<'de> for Bin<'a> {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Bytes;
                impl<'de> serde::de::Visitor<'de> for Bytes {
                    type Value = Bin<'de>;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("a column of bytes")
                    }
                    fn visit_borrowed_bytes<E: serde::de::Error>(
                        self,
                        bytes: &'de [u8],
                    ) -> Result<Bin<'de>, E> {
                        Ok(Bin(Cow::Borrowed(bytes)))
                    }
                    fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Bin<'de>, E> {
                        Ok(Bin(Cow::Owned(bytes.to_vec())))
                    }
                }
                d.deserialize_bytes(Bytes)
            }
        }

        #[derive(Debug, Default, Serialize, Deserialize)]
        pub(super) struct BarColumns<'a> {
            rows: usize,
            #[serde(borrow)]
            timestamp: Bin<'a>,
            #[serde(borrow)]
            open: Bin<'a>,
            #[serde(borrow)]
            high: Bin<'a>,
            #[serde(borrow)]
            low: Bin<'a>,
            #[serde(borrow)]
            close: Bin<'a>,
            #[serde(borrow)]
            volume: Bin<'a>,
            symbol: Vec<(usize, Option<String>)>,
        }

        impl BarColumns<'_> {
            pub(super) fn fill(&mut self, rows: &[Bar]) {
                let c = self;
                c.rows = rows.len();
                let words = [
                    &mut c.timestamp,
                    &mut c.open,
                    &mut c.high,
                    &mut c.low,
                    &mut c.close,
                    &mut c.volume,
                ];
                for column in words {
                    column.0.to_mut().clear();
                }
                c.symbol.clear();
                for b in rows {
                    c.timestamp.put(b.timestamp as u64);
                    c.open.put(b.open.to_bits());
                    c.high.put(b.high.to_bits());
                    c.low.put(b.low.to_bits());
                    c.close.put(b.close.to_bits());
                    c.volume.put(b.volume.to_bits());
                    match c.symbol.last_mut() {
                        Some((count, symbol)) if symbol.as_deref() == b.symbol.as_deref() => {
                            *count += 1
                        }
                        _ => c.symbol.push((1, b.symbol.map(String::from))),
                    }
                }
            }

            pub(super) fn push_into(self, out: &mut Vec<Bar>) -> Result<(), HistoryStoreError> {
                let n = self.rows;
                let runs: usize = self.symbol.iter().map(|(count, _)| count).sum();
                let words =
                    [&self.timestamp, &self.open, &self.high, &self.low, &self.close, &self.volume];
                if words.iter().any(|c| c.0.len() != n * 8) || runs != n {
                    return Err(HistoryStoreError::Io(
                        "the strategy sandbox read a bar part whose columns disagree".into(),
                    ));
                }
                out.reserve(n);
                let mut symbols =
                    self.symbol.iter().flat_map(|(count, s)| std::iter::repeat_n(s, *count));
                for i in 0..n {
                    out.push(Bar {
                        timestamp: self.timestamp.word(i) as i64,
                        open: f64::from_bits(self.open.word(i)),
                        high: f64::from_bits(self.high.word(i)),
                        low: f64::from_bits(self.low.word(i)),
                        close: f64::from_bits(self.close.word(i)),
                        volume: f64::from_bits(self.volume.word(i)),
                        symbol: symbols.next().cloned().flatten().map(Into::into),
                    });
                }
                Ok(())
            }
        }
    }

    /// **The child sees the store's own answer, its paging included**, over a long series and every
    /// length around a part's edge: each range read through the pipe is the parent store's answer for
    /// that range bit for bit (a NaN price, infinity and the symbol runs), and the same bars the msgpack columns
    /// it replaced give, in parts of
    /// exactly [`BARS_PER_FRAME`] but the last (the old paging), then `Done`.
    #[test]
    fn every_read_crosses_bit_for_bit_in_the_parts_of_the_old_paging() {
        let rows = bars(BARS_PER_FRAME * 4 + 3);
        let store = HistoryStoreMemory::new();
        store
            .append_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                &rows,
                None,
            )
            .expect("seed");
        let at = |i: usize| rows[i].timestamp;
        let last = rows.len() - 1;
        let edges = [
            (0, 0),
            (0, BARS_PER_FRAME - 2),
            (0, BARS_PER_FRAME - 1),
            (0, BARS_PER_FRAME),
            (1, BARS_PER_FRAME * 2),
            (BARS_PER_FRAME - 1, BARS_PER_FRAME * 3 + 1),
            (BARS_PER_FRAME * 3, last),
            (0, last),
        ];
        let reference = HistoryStoreMemory::new();
        reference
            .append_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                &rows,
                None,
            )
            .expect("seed");
        let (pipe, _) = serve(store);
        for (from, to) in edges {
            let range = TimestampRange::of(at(from), at(to));
            let expected = reference
                .load_bars(
                    vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                    "BTCUSDT",
                    vike_marketdata::interval::BarInterval::Time {
                        count: 1,
                        unit: vike_marketdata::interval::TimeUnit::Minute,
                    },
                    range,
                )
                .expect("read");
            assert_eq!(expected.len(), to - from + 1);
            let got = pipe
                .load_bars(
                    vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                    "BTCUSDT",
                    vike_marketdata::interval::BarInterval::Time {
                        count: 1,
                        unit: vike_marketdata::interval::TimeUnit::Minute,
                    },
                    range,
                )
                .expect("piped");
            assert!(got.iter().map(bits).eq(expected.iter().map(bits)), "{from}..={to}");
            let mut old = Vec::new();
            msgpack_columns::send(&mut old, expected.clone());
            let mut old_frames = bodies(&old);
            old_frames.pop();
            let mut via_old = Vec::new();
            old_frames.iter().for_each(|body| msgpack_columns::push(body, &mut via_old));
            assert!(
                got.iter().map(bits).eq(via_old.iter().map(bits)),
                "the bar columns and the msgpack columns they replaced cross the same bars, {from}..={to}"
            );

            let mut sent = Vec::new();
            relay::send_columns(&mut sent, &BAR_COLUMNS, BARS_PER_FRAME, None, None, || {
                Ok(expected.clone())
            })
            .expect("encode");
            let frames = bodies(&sent);
            let (count, frames) = frames.split_first().expect("the count");
            assert_eq!(row_count(count), Some(expected.len()), "the count first, {from}..={to}");
            let (done, parts) = frames.split_last().expect("Done");
            let done = rmp_serde::from_slice::<ReadAnswerFrame<()>>(done);
            assert!(matches!(done, Ok(ReadAnswerFrame::Done)), "the answer ends with Done");
            let mut sizes = Vec::new();
            for part in parts {
                let mut decoded = Vec::new();
                push_bar_part(part, &mut decoded).expect("a bar part");
                sizes.push(decoded.len());
            }
            let paging: Vec<usize> = (0..expected.len())
                .step_by(BARS_PER_FRAME)
                .map(|at| (expected.len() - at).min(BARS_PER_FRAME))
                .collect();
            assert_eq!(sizes, paging, "{from}..={to}");
            assert_eq!(parts.len(), old_frames.len(), "the old paging, {from}..={to}");
        }
        assert!(rows.iter().any(|b| b.close.is_nan()), "a NaN price is crossed");
    }

    /// **A malformed bar part is refused, never read short**: cut anywhere, with bytes after it, two bodies in
    /// one, a presence byte with a bit no field has, symbol runs that do not cover the rows, or the msgpack part
    /// an older parent wrote.
    #[test]
    fn a_malformed_bar_part_is_refused() {
        let decode = |body: &[u8]| {
            let mut out = Vec::new();
            push_bar_part(body, &mut out).map(|()| out.len())
        };
        let mut frame = Vec::new();
        bar_part_into(&mut frame, &bars(100)).expect("encode");
        let body = &frame[4..];
        assert_eq!(decode(body).expect("a whole part"), 100);

        let refused = |bytes: &[u8], what: &str| match decode(bytes) {
            Err(HistoryStoreError::Io(m)) => assert!(m.contains("cannot decode"), "{what}: {m}"),
            other => panic!("{what} must be refused: {other:?}"),
        };
        for cut in [1, 4, 8, 64, body.len() / 3, body.len() / 2, body.len() - 9, body.len() - 1] {
            refused(&body[..cut], &format!("a part cut at {cut} of {}", body.len()));
        }
        refused(&[body, &b"tail"[..]].concat(), "a part with bytes after it");
        refused(&[body, body].concat(), "two bodies in one part");
        // After the magic and the row count come six columns of eight-byte words, the presence bytes, the run
        // count, then the first run's count.
        let presence = 8 + 6 * 8 * 100;
        let mut garbled = body.to_vec();
        garbled[presence] = 0b1000;
        refused(&garbled, "a presence bit no field has");
        let mut uncovered = body.to_vec();
        uncovered[presence + 100 + 4] ^= 1;
        refused(&uncovered, "symbol runs that do not cover the rows");
        let old = rmp_serde::to_vec_named(&ReadAnswerFrame::Rows("columns")).expect("msgpack");
        refused(&old, "an older parent's msgpack part");
    }

    /// **What handing 1.4 M one-minute bars to the child costs** (32 months, the reference run of decision
    /// 0281's amendment of 2026-11-18): the msgpack columns this replaced and the bar-columns body in the SAME
    /// process, taken in turn for seven rounds (a loaded box moves both alike) and printed as median / best:
    /// each codec's encode of every part (the parent) and decode of them (the child); then the relay as the
    /// child meets it through two pipes (the parent's store read and encode, the pipe, the child's decode) and
    /// a repeat read (the child's decode and drop, from the bodies it cached), and the parent's store read (paid
    /// in-process too). Run in release, alone.
    #[test]
    #[ignore = "a measurement: cargo test --release -p vike-backtesthub --lib measure_the_bar_relay -- --ignored --nocapture"]
    fn measure_the_bar_relay() {
        use std::time::{Duration, Instant};

        let time = |f: &mut dyn FnMut()| {
            let t = Instant::now();
            f();
            t.elapsed()
        };
        let spread = |mut times: Vec<Duration>| {
            times.sort();
            format!("{:?} / {:?}", times[times.len() / 2], times[0])
        };
        let mut rows = bars(1_400_000);
        for b in &mut rows {
            b.symbol = Some("BTCUSDT".into());
        }
        let seeded = || {
            let store = HistoryStoreMemory::new();
            store
                .append_bars(
                    vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                    "BTCUSDT",
                    vike_marketdata::interval::BarInterval::Time {
                        count: 1,
                        unit: vike_marketdata::interval::TimeUnit::Minute,
                    },
                    &rows,
                    None,
                )
                .expect("seed");
            store
        };
        let store = seeded();
        let read = store
            .load_bars(
                vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                "BTCUSDT",
                vike_marketdata::interval::BarInterval::Time {
                    count: 1,
                    unit: vike_marketdata::interval::TimeUnit::Minute,
                },
                TimestampRange::all(),
            )
            .expect("read");
        let old_send: fn(&mut Vec<u8>, Vec<Bar>) = msgpack_columns::send;
        let new_send: fn(&mut Vec<u8>, Vec<Bar>) = |out, rows| {
            relay::send_columns(out, &BAR_COLUMNS, BARS_PER_FRAME, None, None, || Ok(rows))
                .expect("encode")
        };
        // The relay owns the store's answer, so the copy handed to an encoder is made untimed.
        let encode = |send: fn(&mut Vec<u8>, Vec<Bar>), out: &mut Vec<u8>| {
            let mut rows = Some(read.clone());
            out.clear();
            time(&mut || send(out, rows.take().expect("once")))
        };
        let (mut old_out, mut new_out) = (Vec::new(), Vec::new());
        encode(old_send, &mut old_out);
        encode(new_send, &mut new_out);
        // Every part, the bar relay's count frame and `Done` left out.
        let parts = |out: &[u8]| {
            let mut parts = bodies(out);
            parts.pop();
            parts.retain(|body| row_count(body).is_none());
            parts
        };
        let (old_parts, new_parts) = (parts(&old_out), parts(&new_out));
        let old_decode = |rows: &mut Vec<Bar>| {
            old_parts.iter().for_each(|body| msgpack_columns::push(body, rows));
        };
        let new_decode = |rows: &mut Vec<Bar>| {
            new_parts.iter().for_each(|body| push_bar_part(body, rows).expect("a bar part"));
        };
        let decode = |each: &dyn Fn(&mut Vec<Bar>), rows: &mut Vec<Bar>| {
            rows.clear();
            time(&mut || each(rows))
        };
        let mut taken: [Vec<Duration>; 5] = Default::default();
        let mut decoded = Vec::new();
        for _ in 0..7 {
            taken[0].push(encode(old_send, &mut old_out));
            taken[1].push(encode(new_send, &mut new_out));
            taken[2].push(decode(&old_decode, &mut decoded));
            assert!(
                decoded.iter().map(bits).eq(read.iter().map(bits)),
                "the old part crosses whole"
            );
            taken[3].push(decode(&new_decode, &mut decoded));
            assert!(decoded.iter().map(bits).eq(read.iter().map(bits)), "the bar columns too");
            taken[4].push(time(&mut || {
                drop(store.load_bars(
                    vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                    "BTCUSDT",
                    vike_marketdata::interval::BarInterval::Time {
                        count: 1,
                        unit: vike_marketdata::interval::TimeUnit::Minute,
                    },
                    TimestampRange::all(),
                ))
            }));
        }
        // A first read crosses the pipe once per child (a repeat comes from its cache): a fresh child each.
        let relayed: Vec<Duration> = (0..3)
            .map(|_| {
                let (pipe, _) = serve(seeded());
                let mut piped = Vec::new();
                let t = time(&mut || {
                    piped = pipe
                        .load_bars(
                            vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                            "BTCUSDT",
                            vike_marketdata::interval::BarInterval::Time {
                                count: 1,
                                unit: vike_marketdata::interval::TimeUnit::Minute,
                            },
                            TimestampRange::all(),
                        )
                        .expect("piped");
                });
                assert!(
                    piped.iter().map(bits).eq(read.iter().map(bits)),
                    "the relay crosses whole"
                );
                t
            })
            .collect();
        let (pipe, _) = serve(seeded());
        pipe.load_bars(
            vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
            "BTCUSDT",
            vike_marketdata::interval::BarInterval::Time {
                count: 1,
                unit: vike_marketdata::interval::TimeUnit::Minute,
            },
            TimestampRange::all(),
        )
        .expect("first read");
        let repeat: Vec<Duration> = (0..3)
            .map(|_| {
                time(&mut || {
                    let again = pipe
                        .load_bars(
                            vike_model::SeriesOrigin::venue(vike_model::Venue::Binance),
                            "BTCUSDT",
                            vike_marketdata::interval::BarInterval::Time {
                                count: 1,
                                unit: vike_marketdata::interval::TimeUnit::Minute,
                            },
                            TimestampRange::all(),
                        )
                        .expect("cached");
                    assert_eq!(again.len(), read.len());
                })
            })
            .collect();
        let [old_enc, new_enc, old_dec, new_dec, store_read] = taken.map(spread);
        println!(
            "relay of {} bars, median / best:\n  msgpack columns: {} bytes in {} parts, encode \
             {old_enc}, decode {old_dec}\n  bar columns:     {} bytes in {} parts, encode \
             {new_enc}, decode {new_dec}\n  the relay through the pipes, store read included: {}; a \
             repeat read (the child's decode and drop): {}; the store read itself: {store_read}",
            read.len(),
            old_out.len(),
            old_parts.len(),
            new_out.len(),
            new_parts.len(),
            spread(relayed),
            spread(repeat),
        );
    }

    /// A summarized SINGLE run's child writes its trades, then its whole equity curve in parts of at most
    /// `ROWS_PER_FRAME` steps (decision 0078's amendment of 2026-11-18), and finishes with the summary: the parts,
    /// joined, are the curve to the bit, so a curve of any length crosses the pipe.
    #[test]
    fn a_summarized_single_run_crosses_its_whole_curve_in_parts() {
        use super::super::wire::ROWS_PER_FRAME;
        use crate::run_summary::Summary;
        let steps = ROWS_PER_FRAME * 2 + 3;
        let curve = vike_runs::RunEquityCurve {
            equity: (0..steps).map(|i| 1000.0 + (i as f64).sqrt() / 7.0).collect(),
            timestamp: (0..steps as i64).map(|i| i * 60_000).collect(),
        };
        let (mut from_child, child_out) = std::io::pipe().expect("pipe up");
        let (child_in, _to_child) = std::io::pipe().expect("pipe down");
        let pipe = PipeHistStore::new(Box::new(child_in), Box::new(child_out));
        let reader = std::thread::spawn(move || {
            let mut parts = Vec::new();
            loop {
                match read_message::<_, ChildFrame>(&mut from_child).expect("a frame") {
                    ChildFrame::HeldCurve(part) => parts.push(part),
                    ChildFrame::Summary(_) => return parts,
                    ChildFrame::HeldTrades(trades) => assert!(trades.is_empty(), "no trades"),
                    other => panic!("a single run's summary streams its curve: {other:?}"),
                }
            }
        });
        let single = Summary::Run(Box::default(), Some(Vec::new()), curve.clone(), None);
        let last = pipe.send_summary(single).expect("streamed");
        assert!(matches!(last, ChildFrame::Summary(_)), "{last:?}");
        pipe.send_last(last).expect("answered");
        let parts = reader.join().expect("read every frame");
        let sizes: Vec<usize> = parts.iter().map(|p| p.equity.len()).collect();
        assert_eq!(sizes, vec![ROWS_PER_FRAME, ROWS_PER_FRAME, 3]);
        let equity: Vec<u64> = parts.iter().flat_map(|p| &p.equity).map(|v| v.to_bits()).collect();
        let timestamp: Vec<i64> = parts.iter().flat_map(|p| p.timestamp.clone()).collect();
        assert_eq!(equity, curve.equity.iter().map(|v| v.to_bits()).collect::<Vec<_>>());
        assert_eq!(timestamp, curve.timestamp);
    }

    /// The saved run a Studio single run leaves crosses the child's pipe whole, in its own frame ahead of the answer.
    #[test]
    fn a_studio_run_crosses_whole_ahead_of_the_answer() {
        use crate::backtesthub_server::saved_run::StudioRun;
        use vike_backtesthub_client::proto::Response;
        let (mut from_child, child_out) = std::io::pipe().expect("pipe up");
        let (child_in, _to_child) = std::io::pipe().expect("pipe down");
        let pipe = PipeHistStore::new(Box::new(child_in), Box::new(child_out));
        let table = vike_analytics::paramscan::ParamscanReport {
            rows: Vec::new(),
            rank_by: vike_analytics::paramscan::RankBy::Objective("multi".to_string()),
            summary: None,
            account_currency: None,
            engine: Default::default(),
            strategy_file: "trend/momentum.rs".to_string(),
            strategy_sha256: String::new(),
            strategy_sdk: None,
            overfit: None,
        };
        let table = vike_backtesthub_client::report::ReportKindWire::Paramscan(Box::new(table))
            .into_report();
        let run = StudioRun {
            profile_toml: "[strategy]\nfile = \"trend/momentum.rs\"\n".to_string(),
            answer: Response::ParamscanReport(table.clone()),
            equity_log: None,
        };
        let reader = std::thread::spawn(move || {
            let first = read_message::<_, ChildFrame>(&mut from_child).expect("a frame");
            let last = read_message::<_, ChildFrame>(&mut from_child).expect("a frame");
            (first, last)
        });
        assert_eq!(pipe.send_studio_run(run).expect("sent"), None, "under the cap");
        pipe.send_answer(Response::Pong).expect("answered");
        match reader.join().expect("read both frames") {
            (ChildFrame::StudioRun(run, bulk), ChildFrame::Answer(answer)) => {
                assert!(
                    bulk.closed.is_empty() && bulk.ledger.is_none(),
                    "a search carries no bulk"
                );
                assert_eq!(run.profile_toml, "[strategy]\nfile = \"trend/momentum.rs\"\n");
                assert!(
                    matches!(run.answer, Response::ParamscanReport(ref report) if *report == table)
                );
                assert!(matches!(*answer, Response::Pong));
            }
            other => panic!("the saved run, then the answer: {other:?}"),
        }
    }

    /// **A saved run past the frame cap writes nothing and says its size** (`PipeHistStore::send_studio_run`), which
    /// the child answers in the run's place as `backtest.run.saved_run_too_large`, naming that size and the cap
    /// (`super::super::serve_child`), where it once answered with no saved run and a line on stderr.
    #[test]
    fn a_saved_run_past_the_cap_writes_nothing_and_says_its_size() {
        use std::sync::Mutex;

        use crate::backtesthub_server::saved_run::StudioRun;
        use vike_backtesthub_client::proto::Response;
        use vike_backtesthub_client::refusals::RefusalBacktesthubRun;
        use vike_hub_protocol::frame::MAX_FRAME_LEN;

        /// Every byte written, kept.
        struct Kept(Arc<Mutex<Vec<u8>>>);
        impl Write for Kept {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("kept").extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let written = Arc::new(Mutex::new(Vec::new()));
        let output = Box::new(Kept(Arc::clone(&written)));
        let pipe = PipeHistStore::new(Box::new(std::io::empty()), output);
        let cap = u64::from(MAX_FRAME_LEN);
        let run = StudioRun::of("x".repeat(MAX_FRAME_LEN as usize), Response::Pong);
        let over = pipe.send_studio_run(run).expect("no fault of the pipe");
        let Some(bytes) = over.filter(|bytes| *bytes > cap) else {
            panic!("a saved run past the cap names its size: {over:?}");
        };
        assert!(written.lock().expect("kept").is_empty(), "nothing of it was written");
        let words = RefusalBacktesthubRun::SavedRunTooLarge { bytes, limit: cap }.rendered();
        assert!(
            words.contains(&format!("is {bytes} bytes, more than the {cap} one frame")),
            "{words}"
        );
        let small = StudioRun::of("x".to_string(), Response::Pong);
        assert_eq!(
            pipe.send_studio_run(small).expect("written"),
            None,
            "one under the cap is written"
        );
        assert!(!written.lock().expect("kept").is_empty());
    }

    /// `msg` written positional (or named), read back as `T`: its `Debug` text (a NaN prints as `NaN` either
    /// way), or the read's refusal, and its bytes.
    fn crossed<M, T>(msg: &M, positional: bool) -> (Result<String, String>, usize)
    where
        M: serde::Serialize,
        T: serde::de::DeserializeOwned + std::fmt::Debug,
    {
        let mut bytes = Vec::new();
        let written = if positional {
            write_message(&mut bytes, msg)
        } else {
            vike_hub_protocol::child_pipe::write_message_named(&mut bytes, msg)
        };
        written.expect("a frame");
        SITES.with_borrow_mut(|sites| {
            sites.extend(vike_hub_protocol::test_support::wire_text::text_sites(msg));
        });
        let read = read_message::<_, T>(&mut bytes.as_slice());
        (read.map(|t| format!("{t:?}")).map_err(|e| e.to_string()), bytes.len())
    }

    thread_local! {
        /// The text sites of every message [`crossed`] wrote on this thread: what
        /// [`every_frame_crosses_positional_as_it_crosses_named`] holds to [`BACKTEST_PIPE_TEXT`] at its end.
        static SITES: std::cell::RefCell<std::collections::BTreeSet<String>> =
            const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
    }

    /// **The text the backtest sandbox pipe writes, each row with its reason** (`vike_hub_protocol`'s `wire_text`).
    /// A `DEBT` or a `PERSON` row is a word of ours the refusal frame still owes a number for
    /// (`crates/vike-ops/tests/hygiene/hub_frame_words_gate.rs` holds each on its ledger with the PR that takes it);
    /// the other reasons are another party's or a setting's words, which no number replaces.
    const BACKTEST_PIPE_TEXT: &[(&str, &str)] = {
        use vike_hub_protocol::test_support::wire_text::{DEBT, PERSON, SETTINGS, USER, VENUE};
        const ID: &str = "an id or a hash this side minted (a run's, a job's, an order's, a file's): a key, never words";
        &[
            ("(root): ChildFrame variant", DEBT),
            ("(root): ReadAnswerFrame variant", DEBT),
            ("ChainRow.instrument: text", VENUE),
            ("ChainRow.kind: OptionKind variant", DEBT),
            ("ChainRow.underlying: text", VENUE),
            ("ChildFrame::Answer.0: Response variant", DEBT),
            ("ChildFrame::Read.0: StoreRead variant", DEBT),
            ("ChildRequest.mounts: text", SETTINGS),
            ("ChildRequest.request: Request variant", DEBT),
            ("CohortRow.asset: text", VENUE),
            ("CohortRow.axis: text", DEBT),
            ("CohortRow.cohort: text", DEBT),
            ("CohortRow.grading: text", DEBT),
            ("CohortRow.label_basis: text", DEBT),
            ("ContractValue.kind: NotionalKind variant", DEBT),
            ("EquityLogRecipe.currency: text", DEBT),
            ("EquityLogRecipe.curve_fnv: text", ID),
            ("EquityLogRecipe.decide: text", DEBT),
            ("EquityLogRecipe.symbols: text", VENUE),
            ("EquityLogSeries.closes_fnv: text", ID),
            ("EquityLogSeries.interval: text", DEBT),
            ("EquityLogSeries.source: text", DEBT),
            ("EquityLogSeries.symbol: text", VENUE),
            ("EquityLogSeries.venue: text", DEBT),
            ("HeldLog.profile_toml: text", SETTINGS),
            ("HistoryStoreError::Io.0: text", PERSON),
            ("HistoryStoreError::Query.0: text", PERSON),
            ("HistoryStoreError::Unsupported.0: text", PERSON),
            ("Instrument.base: text", VENUE),
            ("Instrument.description: text", VENUE),
            ("Instrument.quote: text", VENUE),
            ("Instrument.raw_symbol: text", VENUE),
            ("Instrument.venue_figures key: text", DEBT),
            // a kept-rows read by names: the venue a word of ours, as every venue field here; the names instruments'
            ("KeptNames.names: text", VENUE),
            ("KeptNames.venue: text", DEBT),
            ("L2BookUpdate.kind: L2BookUpdateKind variant", DEBT),
            ("L2BookUpdate.symbol: text", VENUE),
            ("ReadAnswerFrame::Failed.0: HistoryStoreError variant", DEBT),
            ("ReadAnswerFrame::Rows.0: Result variant", DEBT),
            ("ReportWire.answered_from_saved_run: text", ID),
            ("ReportWire.kind: ReportKindWire variant", DEBT),
            ("Request::ReadTrades.run: text", USER),
            ("SeriesId.interval: text", DEBT),
            ("SeriesId.kind: StoreKindId variant", DEBT),
            ("SeriesId.source: text", DEBT),
            ("SeriesId.symbol: text", VENUE),
            ("SeriesId.venue: text", DEBT),
            ("StockSplit.date: text", DEBT),
            ("StockSplit.symbol: text", VENUE),
            ("StockSplit.venue: text", DEBT),
            ("StoreRead::BarDays.interval: text", DEBT),
            ("StoreRead::BarDays.symbol: text", VENUE),
            ("StoreRead::BarDays.venue: text", DEBT),
            ("StoreRead::InventoryOf.kinds: StoreKindId variant", DEBT),
            ("StoreRead::InventoryOf.venues: text", DEBT),
            ("StoreRead::KeptInstruments.venues: text", DEBT),
            ("StoreRead::LoadBars.interval: text", DEBT),
            ("StoreRead::LoadBars.symbol: text", VENUE),
            ("StoreRead::LoadBars.venue: text", DEBT),
            ("StoreRead::LoadBarsSourcedCapped.interval: text", DEBT),
            ("StoreRead::LoadBarsSourcedCapped.source: text", DEBT),
            ("StoreRead::LoadBarsSourcedCapped.symbol: text", VENUE),
            ("StoreRead::LoadBarsSourcedCapped.venue: text", DEBT),
            ("StoreRead::PropertiesAsOf.symbol: text", VENUE),
            ("StoreRead::PropertiesAsOf.venue: text", DEBT),
            ("StoreRead::ScanBookUpdates.symbol: text", VENUE),
            ("StoreRead::ScanBookUpdates.venue: text", DEBT),
            ("StoreRead::ScanChain.underlying: text", VENUE),
            ("StoreRead::ScanChain.venue: text", DEBT),
            ("StoreRead::ScanCohort.asset: text", VENUE),
            ("StoreRead::ScanCohort.venue: text", DEBT),
            ("StoreRead::ScanDepth.symbol: text", VENUE),
            ("StoreRead::ScanDepth.venue: text", DEBT),
            ("StoreRead::ScanPerpMetrics.symbol: text", VENUE),
            ("StoreRead::ScanPerpMetrics.venue: text", DEBT),
            ("StoreRead::ScanProperties.symbol: text", VENUE),
            ("StoreRead::ScanProperties.venue: text", DEBT),
            ("StoreRead::ScanQuotes.symbol: text", VENUE),
            ("StoreRead::ScanQuotes.venue: text", DEBT),
            ("StoreRead::ScanTrades.symbol: text", VENUE),
            ("StoreRead::ScanTrades.venue: text", DEBT),
            ("StudioRun.answer: Response variant", DEBT),
            ("StudioRun.profile_toml: text", SETTINGS),
            ("TickQuote.symbol: text", VENUE),
            ("TickTrade.symbol: text", VENUE),
        ]
    };

    /// A frame the pipe writes POSITIONAL: read back positional and named it is the message, field for
    /// field, and positional is never the larger. Its two sizes.
    fn positional<M>(msg: &M) -> (usize, usize)
    where
        M: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug,
    {
        let want = format!("{msg:?}");
        let ((by_position, small), (by_name, large)) =
            (crossed::<M, M>(msg, true), crossed::<M, M>(msg, false));
        assert_eq!(by_position.as_deref(), Ok(want.as_str()), "positional");
        assert_eq!(by_name.as_deref(), Ok(want.as_str()), "named");
        assert!(small <= large, "positional is never the larger: {small} > {large}");
        (small, large)
    }

    /// A payload the pipe writes NAMED: positional does not bring it back (its type leaves a field out
    /// before its last one), named does.
    fn needs_names<M>(msg: &M)
    where
        M: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug,
    {
        let want = format!("{msg:?}");
        assert_ne!(crossed::<M, M>(msg, true).0.as_deref(), Ok(want.as_str()), "{want}");
        assert_eq!(crossed::<M, M>(msg, false).0.as_deref(), Ok(want.as_str()), "named");
    }

    fn json<T: serde::de::DeserializeOwned>(text: &str) -> T {
        serde_json::from_str(text).expect("a sample")
    }

    /// A pinned run's event log as its child sends it in its curve's place: a stamp past `i64`'s range, a lane and a
    /// split, so every field of the recipe crosses.
    fn held_log() -> crate::run_summary::HeldLog {
        use vike_backtest::run::equity_log::{EquityLog, EquityLogRecipe, EquityLogSeries};
        let series = EquityLogSeries {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            source: Some("user-x".into()),
            interval: "1m".into(),
            from: Some(0),
            to: None,
            splits: vec![
                vike_model::StockSplit::new("binance", "BTCUSDT", "2020-08-31", 4.0)
                    .expect("split"),
            ],
            first_bar: 0,
            last_bar: 120_000,
            closes_fnv: "00000000000000ff".into(),
            days: Some(vec![vike_data::BarDay { day: 0, stamp: u64::MAX, provisional: false }]),
        };
        let recipe = EquityLogRecipe {
            format: 1,
            build: None,
            steps: 3,
            curve_fnv: "0123456789abcdef".into(),
            cash: 1000.0,
            currency: "USD".into(),
            decide: "sequential".into(),
            symbols: vec!["BTCUSDT".into()],
            values: vec![vike_model::ContractValue::linear(1.0)],
            series: vec![series],
        };
        let log = EquityLog { recipe, events: b"vikeelg1\0\0\0\0\0\0\0\0".to_vec() };
        crate::run_summary::HeldLog::new("[data]\nvenue = \"binance\"\n".into(), log)
    }

    /// **Every frame the pipe writes positional reads back as it reads named** (the pipe before 2026-11-19),
    /// field for field, NaN included, and in fewer bytes: every history read, every row type a read answers,
    /// the counts, the ends and the refusals, a run's trades and its curve. **Every payload it writes NAMED
    /// shows why**: positional, a type that leaves a field out before its last one reads into the wrong slots
    /// (`super::super::wire`'s module doc).
    #[test]
    fn every_frame_crosses_positional_as_it_crosses_named() {
        use std::collections::BTreeMap;

        use vike_backtesthub_client::proto::{Request, Response};
        use vike_backtesthub_client::summary::{CurvePageWire, RunSummaryWire};
        use vike_data::{ChainRow, CohortRow, SeriesCoverage, SeriesId};
        use vike_marketdata::PerpMetric;
        use vike_marketdata::interval::{BarInterval, TimeUnit};
        use vike_marketdata::{L2BookUpdate, TickQuote, TickTrade};
        use vike_model::{SeriesOrigin, Venue};

        use super::super::wire::{ChildRequest, KeptAnswer, StoreRead};

        let range = TimestampRange { start: Some(1_700_000_000_000), end: None };
        let (venue, symbol) = (|| SeriesOrigin::venue(Venue::Binance), || "BTCUSDT".to_string());
        let id: SeriesId = json(
            r#"{"kind":"bar","venue":"binance","symbol":"BTCUSDT","interval":"1m","group":null,"source":"klines"}"#,
        );
        let reads = [
            StoreRead::LoadBars {
                venue: venue(),
                symbol: symbol(),
                interval: BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                range,
            },
            StoreRead::LoadBarsSourcedCapped {
                venue: venue(),
                source: "klines".into(),
                symbol: symbol(),
                interval: BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                range,
                budget: None,
            },
            StoreRead::ScanQuotes { venue: venue(), symbol: symbol(), range },
            StoreRead::ScanTrades { venue: venue(), symbol: symbol(), range },
            StoreRead::ScanBookUpdates { venue: venue(), symbol: symbol(), range },
            StoreRead::ScanDepth { venue: venue(), symbol: symbol(), range },
            StoreRead::ScanCohort { venue: venue(), asset: "BTC".into(), range },
            StoreRead::ScanPerpMetrics { venue: venue(), symbol: symbol(), range },
            StoreRead::PropertiesAsOf { venue: venue(), symbol: symbol(), timestamp: 7 },
            StoreRead::ListSeries,
            StoreRead::Inventory,
            StoreRead::InventoryOf {
                kinds: vec![vike_model::StoreKindId::Bar],
                venues: vec![venue()],
            },
            StoreRead::ScanProperties { venue: venue(), symbol: symbol(), range },
            StoreRead::SeriesGaps(id.clone()),
            StoreRead::SeriesFacts(id.clone()),
            StoreRead::ScanChain {
                venue: SeriesOrigin::venue(Venue::Deribit),
                underlying: "BTC".into(),
                range,
            },
            StoreRead::KeptInstruments { venues: Some(vec![venue()]), names: Vec::new() },
            StoreRead::KeptInstruments { venues: None, names: Vec::new() },
            StoreRead::KeptInstruments {
                venues: Some(vec![venue()]),
                names: vec![vike_data::KeptNames { venue: venue(), names: vec![symbol()] }],
            },
            StoreRead::BarDays {
                venue: venue(),
                source: None,
                symbol: symbol(),
                interval: BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                range,
            },
        ];
        let mut sizes: Vec<(usize, usize)> =
            reads.into_iter().map(|read| positional(&ChildFrame::Read(read))).collect();

        let quote: TickQuote =
            json(r#"{"timestamp":1,"bid":100.5,"ask":100.75,"bid_size":2.0,"symbol":"BTCUSDT"}"#);
        let quotes =
            vec![quote.clone(), TickQuote { bid: f64::NAN, symbol: Default::default(), ..quote }];
        sizes.push(positional(&ReadAnswerFrame::Rows(quotes)));
        let trade: TickTrade =
            json(r#"{"timestamp":2,"price":100.5,"size":0.25,"is_buyer_maker":true}"#);
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![trade.clone(), trade])));
        let book: L2BookUpdate = json(
            r#"{"timestamp":3,"sequence":9,"kind":"Snapshot","tick_size":0.5,"bids":[[100.0,1.5]],"asks":[[100.5,2.0]]}"#,
        );
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![book])));
        let cohort: CohortRow = json(
            r#"{"ts":4,"asset":"BTC","axis":"size","cohort":"4xWhale","grading":"g","label_basis":"b","long_usd":1.5,"total_usd":3.0}"#,
        );
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![cohort])));
        let perp: PerpMetric = json(r#"{"ts":5,"premium":-0.0001,"open_interest":null}"#);
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![perp])));
        let chain: ChainRow = json(
            r#"{"ts":6,"underlying":"BTC","instrument":"BTC-27JUN26-100000-C","expiry_ms":7,"strike":100000.0,
               "kind":"call","bid":null,"ask":12.5,"mark":12.0,"iv":0.5,"open_interest":null,"volume":null,
               "delta":0.5,"gamma":null,"theta":null,"vega":null}"#,
        );
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![chain])));
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![id.clone()])));
        let coverage = SeriesCoverage {
            first_timestamp: 1,
            last_timestamp: 2,
            rows: 3,
            bytes: 4,
            parts: 5,
            dates: 6,
        };
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![(id, coverage)])));
        sizes.push(positional(&ReadAnswerFrame::Rows(vec![(1_i64, 2_i64)])));
        sizes.push(positional(&ReadAnswerFrame::<()>::Count(263_521)));
        sizes.push(positional(&ReadAnswerFrame::<()>::Done));
        for refusal in [
            HistoryStoreError::Query("q".into()),
            HistoryStoreError::Io("i".into()),
            HistoryStoreError::Unsupported("u".into()),
        ] {
            sizes.push(positional(&ReadAnswerFrame::<()>::Failed(refusal)));
        }
        let held = |i: i64| vike_model::Trade {
            entry_price: 100.0,
            exit_price: f64::NAN,
            size: 1.0,
            pnl: -0.5,
            commissions: 0.0,
            entry_timestamp: i,
            exit_timestamp: i + 1,
            symbol: String::new(),
            mae: 0.0,
            mfe: 0.25,
            is_long: false,
        };
        sizes.push(positional(&ChildFrame::HeldTrades(vec![held(1), held(2)])));
        let page =
            CurvePageWire::of(&[1000.0, f64::NAN, 1001.5], &[60_000, 120_000, 180_000], 0, 0);
        sizes.push(positional(&ChildFrame::HeldCurve(page)));
        sizes.push(positional(&ChildFrame::HeldLog(Box::new(held_log()))));
        sizes.push(positional(&ReadAnswerFrame::<()>::InRegion { at: 256 << 20, len: 5_200_016 }));
        sizes.push(positional(&ChildFrame::InRegion(4_048_642)));
        let (small, large) = sizes.iter().fold((0, 0), |(s, l), (a, b)| (s + a, l + b));
        assert!(small < large, "{small} B positional, {large} B named");

        needs_names(&ChildFrame::Answer(Box::new(Response::RunSummary(
            Box::<RunSummaryWire>::default(),
        ))));
        // A report leaves its axes out before the id of the run it was answered from; its bulk is two `bin`s.
        let report = || vike_backtesthub_client::report::ReportWire {
            answered_from_saved_run: "r".into(),
            ..Default::default()
        };
        let bulk = super::super::wire::report_bulk::ReportBulk::default;
        needs_names(&ChildFrame::Report(Box::new(report()), bulk()));
        let run = crate::backtesthub_server::saved_run::StudioRun::of(
            String::new(),
            Response::Report(Box::new(report())),
        );
        needs_names(&ChildFrame::StudioRun(Box::new(run), bulk()));
        needs_names(&ChildFrame::Summary(Box::default()));
        let properties = vike_model::SymbolProperties { taker_hold_ms: 250, ..Default::default() };
        needs_names(&ReadAnswerFrame::Rows(Some(properties)));
        needs_names(&ReadAnswerFrame::Rows(Some(vec![(1_i64, properties)])));
        let mut row = vike_model::Instrument::new(
            vike_model::Venue::Ig,
            "CS.D.EURUSD.MINI.IP",
            "EUR",
            "USD",
            vike_model::Contract::CryptoSpot,
        );
        row.venue_figures.insert("lotSize".into(), 1.0);
        let kept: KeptAnswer = (Ok(Some(vec![row])), Ok(None));
        needs_names(&ReadAnswerFrame::Rows(kept));
        let read_trades =
            Request::ReadTrades { run: "r".into(), point: None, page: 0, page_size: 50 };
        let first = ChildRequest {
            request: read_trades,
            paramscan_threads: 2,
            mounts: vec![(String::new(), BTreeMap::<String, String>::new())],
            indicators: Vec::new(),
        };
        needs_names(&first);

        // Every text those frames wrote is pinned, both ways.
        vike_hub_protocol::test_support::wire_text::assert_pinned(
            "backtest sandbox pipe",
            &SITES.take(),
            BACKTEST_PIPE_TEXT,
        );
    }

    /// **A read's range and a store's refusal cross in the bytes they always had**, positional and named, pinned
    /// byte for byte (each frame's body, after its length): a range is its two optional bounds, `[start, end]` or
    /// `{start, end}`, and a refusal its variant's name over its sentence. Pinned while the sandbox carried its own
    /// copies of `vike_data::TimestampRange` and `vike_data::HistoryStoreError` (B5), and held unchanged when the
    /// types themselves replaced them.
    #[test]
    fn a_range_and_a_refusal_cross_in_their_pinned_bytes() {
        use super::super::wire::StoreRead;

        fn body<M: serde::Serialize>(msg: &M, named: bool) -> Vec<u8> {
            let mut frame = Vec::new();
            let written = if named {
                vike_hub_protocol::child_pipe::write_message_named(&mut frame, msg)
            } else {
                write_message(&mut frame, msg)
            };
            written.expect("a frame");
            frame.split_off(4)
        }
        let read = ChildFrame::Read(StoreRead::ScanTrades {
            venue: vike_model::SeriesOrigin::venue(vike_model::Venue::Ig),
            symbol: "s".into(),
            range: TimestampRange { start: Some(1), end: None },
        });
        assert_eq!(
            body(&read, false),
            b"\x81\xa4Read\x81\xaaScanTrades\x93\xa2ig\xa1s\x92\x01\xc0"
        );
        assert_eq!(
            body(&read, true),
            b"\x81\xa4Read\x81\xaaScanTrades\x83\xa5venue\xa2ig\xa6symbol\xa1s\xa5range\x82\xa5start\x01\xa3end\xc0"
        );
        let refusal = ReadAnswerFrame::<()>::Failed(HistoryStoreError::Io("i".into()));
        for named in [false, true] {
            assert_eq!(body(&refusal, named), b"\x81\xa6Failed\x81\xa2Io\xa1i", "named: {named}");
        }
    }

    /// **A read's typed origin and interval cross in the bytes their words did**: each `StoreRead` whose fields were
    /// `String` writes, positional and named, the frame a twin with the old text fields writes, and the same JSON (the
    /// child's cache key, `pipe_store`'s `key_of`), and reads back to the same read. A provider's origin, a lane, a
    /// trade-count and the funding interval included.
    #[test]
    fn the_typed_read_writes_the_bytes_the_text_did() {
        use vike_marketdata::interval::{BarInterval, TimeUnit};
        use vike_model::{DataProvider, SeriesOrigin, Venue};

        use super::super::wire::StoreRead;

        /// `StoreRead`'s variants as they were, venue and interval as text: same names, same field order.
        #[derive(serde::Serialize)]
        enum TextRead {
            LoadBars {
                venue: String,
                symbol: String,
                interval: String,
                range: TimestampRange,
            },
            LoadBarsSourcedCapped {
                venue: String,
                source: String,
                symbol: String,
                interval: String,
                range: TimestampRange,
                budget: Option<usize>,
            },
            ScanTrades {
                venue: String,
                symbol: String,
                range: TimestampRange,
            },
            PropertiesAsOf {
                venue: String,
                symbol: String,
                timestamp: i64,
            },
            BarDays {
                venue: String,
                source: Option<String>,
                symbol: String,
                interval: String,
                range: TimestampRange,
            },
            KeptInstruments {
                venues: Option<Vec<String>>,
            },
        }
        fn frame<M: serde::Serialize>(msg: &M, named: bool) -> Vec<u8> {
            let mut frame = Vec::new();
            let written = if named {
                vike_hub_protocol::child_pipe::write_message_named(&mut frame, msg)
            } else {
                write_message(&mut frame, msg)
            };
            written.expect("a frame");
            frame
        }
        let range = TimestampRange { start: Some(1_700_000_000_000), end: Some(1_700_000_060_000) };
        let text = |w: &str| w.to_string();
        let pairs = [
            (
                StoreRead::LoadBars {
                    venue: SeriesOrigin::venue(Venue::Binance),
                    symbol: text("BTCUSDT"),
                    interval: BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                    range,
                },
                TextRead::LoadBars {
                    venue: text("binance"),
                    symbol: text("BTCUSDT"),
                    interval: text("1m"),
                    range,
                },
            ),
            (
                StoreRead::LoadBarsSourcedCapped {
                    venue: SeriesOrigin::Data(DataProvider::Yahoo),
                    source: text("user-hourly"),
                    symbol: text("SPY"),
                    interval: BarInterval::Trades(60),
                    range,
                    budget: Some(7),
                },
                TextRead::LoadBarsSourcedCapped {
                    venue: text("yahoo"),
                    source: text("user-hourly"),
                    symbol: text("SPY"),
                    interval: text("60t"),
                    range,
                    budget: Some(7),
                },
            ),
            (
                StoreRead::ScanTrades {
                    venue: SeriesOrigin::Data(DataProvider::Tardis),
                    symbol: text("BTCUSDT"),
                    range,
                },
                TextRead::ScanTrades { venue: text("tardis"), symbol: text("BTCUSDT"), range },
            ),
            (
                StoreRead::PropertiesAsOf {
                    venue: SeriesOrigin::venue(Venue::Polymarket),
                    symbol: text("tok"),
                    timestamp: 7,
                },
                TextRead::PropertiesAsOf {
                    venue: text("polymarket"),
                    symbol: text("tok"),
                    timestamp: 7,
                },
            ),
            (
                StoreRead::BarDays {
                    venue: SeriesOrigin::venue(Venue::Bybit),
                    source: None,
                    symbol: text("BTCUSDT"),
                    interval: BarInterval::Funding,
                    range,
                },
                TextRead::BarDays {
                    venue: text("bybit"),
                    source: None,
                    symbol: text("BTCUSDT"),
                    interval: text("funding"),
                    range,
                },
            ),
            (
                StoreRead::KeptInstruments {
                    names: Vec::new(),
                    venues: Some(vec![
                        SeriesOrigin::venue(Venue::Hyperliquid),
                        SeriesOrigin::Data(DataProvider::Yahoo),
                    ]),
                },
                TextRead::KeptInstruments {
                    venues: Some(vec![text("hyperliquid"), text("yahoo")]),
                },
            ),
            (
                StoreRead::KeptInstruments { venues: None, names: Vec::new() },
                TextRead::KeptInstruments { venues: None },
            ),
        ];
        for (typed, was) in &pairs {
            for named in [false, true] {
                let bytes = frame(typed, named);
                assert_eq!(bytes, frame(was, named), "{typed:?}, named: {named}");
                let back: StoreRead = read_message(&mut bytes.as_slice()).expect("it reads back");
                assert_eq!(frame(&back, named), bytes, "{typed:?} read back, named: {named}");
            }
            let key = serde_json::to_string(typed).expect("json");
            assert_eq!(key, serde_json::to_string(was).expect("json"), "{typed:?}: the cache key");
        }
    }

    /// **The bulk frames positional against named**: one part of quote rows (a tick read's answer) and one of
    /// a run's trades (a summarized run's `HeldTrades`), each `ROWS_PER_FRAME` rows: bytes, and the median
    /// encode and decode of each form. Run in release, alone.
    #[test]
    #[ignore = "a measurement: cargo test --release -p vike-backtesthub --lib measure_the_positional_frames -- --ignored --nocapture"]
    fn measure_the_positional_frames() {
        use std::time::{Duration, Instant};

        use vike_marketdata::TickQuote;

        use super::super::wire::ROWS_PER_FRAME;

        fn measure<M>(what: &str, msg: &M)
        where
            M: serde::Serialize + serde::de::DeserializeOwned,
        {
            let median = |mut runs: Vec<Duration>| {
                runs.sort();
                runs[runs.len() / 2]
            };
            for positional in [false, true] {
                let (mut encode, mut decode, mut bytes) = (Vec::new(), Vec::new(), Vec::new());
                for _ in 0..9 {
                    bytes.clear();
                    let started = Instant::now();
                    if positional {
                        write_message(&mut bytes, msg).expect("a frame");
                    } else {
                        vike_hub_protocol::child_pipe::write_message_named(&mut bytes, msg)
                            .expect("a frame");
                    }
                    encode.push(started.elapsed());
                    let started = Instant::now();
                    std::hint::black_box(
                        read_message::<_, M>(&mut bytes.as_slice()).expect("reads"),
                    );
                    decode.push(started.elapsed());
                }
                println!(
                    "{what}, {}: {} B, encode {:?}, decode {:?}",
                    if positional { "positional" } else { "named" },
                    bytes.len(),
                    median(encode),
                    median(decode),
                );
            }
        }
        let quotes: Vec<TickQuote> = (0..ROWS_PER_FRAME as i64)
            .map(|i| TickQuote {
                timestamp: 1_763_000_000_000 + i * 100,
                local_timestamp: 1_763_000_000_000 + i * 100 + 3,
                bid: 90_000.0 + (i % 977) as f64 / 10.0,
                ask: 90_000.1 + (i % 977) as f64 / 10.0,
                bid_size: 1.0 + (i % 7) as f64,
                ask_size: 2.0 + (i % 5) as f64,
                symbol: "BTCUSDT".into(),
            })
            .collect();
        measure("quote rows", &ReadAnswerFrame::Rows(quotes));
        let trades: Vec<vike_model::Trade> = (0..ROWS_PER_FRAME as i64)
            .map(|i| vike_model::Trade {
                entry_price: 90_000.0 + (i % 977) as f64,
                exit_price: 90_010.0 + (i % 911) as f64,
                size: 0.01,
                pnl: (i % 13) as f64 - 6.0,
                commissions: 0.036,
                entry_timestamp: 1_763_000_000_000 + i * 60_000,
                exit_timestamp: 1_763_000_000_000 + i * 60_000 + 300_000,
                symbol: "BTCUSDT".into(),
                mae: 0.001,
                mfe: 0.002,
                is_long: i % 2 == 0,
            })
            .collect();
        measure("held trades", &ChildFrame::HeldTrades(trades));
    }

    /// **Another build is refused in words at both ends**: the hub's relay stops a child that states another
    /// build (naming both, the child killed), and a child whose parent states another build, or opens with no
    /// build at all (a hub from before the check), answers nothing but its own build and exits 3.
    #[test]
    fn another_build_is_refused_in_words_at_both_ends() {
        use std::collections::BTreeMap;
        use std::io::Read;

        use vike_backtesthub_client::proto::Request;
        use vike_hub_protocol::child_pipe::send_build;

        let other = "git 0123abcd clean, built 2026-01-01T00:00:00Z, rustc 1.0.0, nowhere";
        let ours = "git 4567cdef clean, built 2026-11-19T00:00:00Z, rustc 1.0.0, here";
        let (mut from_child, mut child_out) = std::io::pipe().expect("pipe up");
        let (mut child_in, mut to_child) = std::io::pipe().expect("pipe down");
        let child = std::thread::spawn(move || {
            send_build(&mut child_out, other).expect("its build");
            std::io::copy(&mut child_in, &mut std::io::sink()).expect("drained")
        });
        let store = HistoryStoreMemory::new();
        let stopped = relay::relay(
            &mut to_child,
            &mut from_child,
            ours,
            &Request::Ping,
            "",
            &BTreeMap::new(),
            &store,
            &|| {},
            None,
        )
        .map(|_| ())
        .expect_err("another build is stopped");
        assert!(stopped.why.contains(other) && stopped.why.contains(ours), "{}", stopped.why);
        drop(to_child);
        child.join().expect("the child half");

        for first in [Some(other), None] {
            let mut input = Vec::new();
            match first {
                Some(build) => send_build(&mut input, build).expect("a build"),
                None => {
                    let no_models = BTreeMap::<String, String>::new();
                    let request = super::super::wire::ChildRequest {
                        request: &Request::Ping,
                        paramscan_threads: 1,
                        mounts: vec![("", &no_models)],
                        indicators: Vec::new(),
                    };
                    vike_hub_protocol::child_pipe::write_message_named(&mut input, &request)
                        .expect("an older hub's request")
                }
            }
            let (mut said, output) = std::io::pipe().expect("pipe");
            let code = super::super::serve_child(
                Box::new(std::io::Cursor::new(input)),
                Box::new(output),
                None,
                ours,
                vec![(Err("not loaded".into()), None)],
            );
            assert_eq!(format!("{code:?}"), format!("{:?}", std::process::ExitCode::from(3)));
            let mut written = Vec::new();
            said.read_to_end(&mut written).expect("its output");
            let mut own = Vec::new();
            send_build(&mut own, ours).expect("a build");
            assert_eq!(written, own, "nothing but its own build");
        }
    }

    /// A store whose kept rows and splits of `binance` are `rows` and `splits`, held ENCODED (as the datahub handle's
    /// stamped cache holds them) when `encoded`, or failing with `fails`.
    struct KeptStore {
        rows: Vec<vike_model::Instrument>,
        splits: Vec<vike_model::StockSplit>,
        encoded: bool,
        fails: Option<HistoryStoreError>,
    }

    impl HistoryStore for KeptStore {
        fn kept_instruments_and_splits_of(
            &self,
            _venues: &[vike_model::SeriesOrigin],
        ) -> (
            Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
            Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
        ) {
            match &self.fails {
                Some(e) => (Err(e.clone()), Err(e.clone())),
                None => (Ok(Some(self.rows.clone())), Ok(Some(self.splits.clone()))),
            }
        }
        fn kept_instruments_and_splits_encoded_of(
            &self,
            _venues: &[vike_model::SeriesOrigin],
        ) -> Option<Result<vike_data::EncodedKept, HistoryStoreError>> {
            use vike_datahub_client::proto::kept_msgpack;
            self.encoded.then(|| match &self.fails {
                Some(e) => Err(e.clone()),
                None => Ok(vike_data::EncodedKept {
                    rows: kept_msgpack(&self.rows).expect("msgpack"),
                    splits: kept_msgpack(&self.splits).expect("msgpack"),
                }),
            })
        }
        vike_data::hist_store_stubs!(inert: all);
    }

    /// **The child reads the very bytes it read before** (the owner's "yes both" of 2026-11-19): a kept-rows answer
    /// relayed from the store's ENCODED rows (`wire::write_kept_frame`, no row decoded or encoded in the parent) is
    /// byte for byte the frames the typed answer writes, rows with floats a text form would round and a split
    /// included, and a store's refusal crosses in the same words either way.
    ///
    /// MUTATION PROOF: write `0x93` for the tuple's header in `write_kept_frame`; the frames then differ.
    #[test]
    fn a_kept_answer_relayed_from_encoded_rows_is_the_typed_answers_bytes() {
        let mut row = vike_model::Instrument::new(
            vike_model::Venue::Binance,
            "BTCUSDT",
            "BTC",
            "USDT",
            vike_model::Contract::CryptoSpot,
        );
        row.properties.tick_size = 0.1 + 0.2;
        row.venue_figures.insert("tiny".into(), 5e-324);
        let rows = vec![row.clone(), row];
        let splits = vec![
            vike_model::StockSplit::new("binance", "BTCUSDT", "2020-08-31", 4.0).expect("split"),
        ];
        let frames = |encoded: bool, fails: Option<HistoryStoreError>| {
            let store = KeptStore { rows: rows.clone(), splits: splits.clone(), encoded, fails };
            let mut out = Vec::new();
            let binance = vike_model::SeriesOrigin::venue(vike_model::Venue::Binance);
            let read =
                StoreRead::KeptInstruments { venues: Some(vec![binance]), names: Vec::new() };
            relay::answer(&mut out, &store, read, None).expect("answered");
            out
        };
        assert_eq!(frames(true, None), frames(false, None), "the rows' frames");
        let refused = HistoryStoreError::Query("the datahub refused".into());
        assert_eq!(frames(true, Some(refused.clone())), frames(false, Some(refused)), "a refusal");

        let (child_in, mut to_child) = std::io::pipe().expect("pipe down");
        to_child.write_all(&frames(true, None)).expect("the frames");
        let (_from_child, child_out) = std::io::pipe().expect("pipe up");
        let pipe = PipeHistStore::new(Box::new(child_in), Box::new(child_out));
        let binance = [vike_model::SeriesOrigin::venue(vike_model::Venue::Binance)];
        let (got, got_splits) = pipe.kept_instruments_and_splits_of(&binance);
        assert_eq!(got.expect("rows"), Some(rows));
        assert_eq!(got_splits.expect("splits"), Some(splits));
    }
}

/// **Only the library's OWN text of a file is untouched** (decision 0078's amendment of 2026-12-11): a run whose file
/// was read from the library, still as read, is; the user's copy of it (identical or edited), a library file changed
/// since it was read, and a process with no library are not, so nothing of theirs is ever shared.
#[test]
fn only_the_librarys_own_unchanged_text_is_an_untouched_library_file() {
    use vike_strategy::file::scan::StrategyRoots;
    let project = tempfile::tempdir().expect("project");
    let (mine, library) = (project.path().join("mine"), project.path().join("library"));
    let roots = StrategyRoots { mine: mine.clone(), library: Some(library.clone()) };
    let text = "fn on_bar() {}\n";
    let plant = |root: &std::path::Path, body: &str| {
        std::fs::create_dir_all(root.join("lib")).expect("folder");
        std::fs::write(root.join("lib/pulse.rs"), body).expect("file");
    };
    let read = |body: &str| vike_backtest::run::StrategySource::of(body.to_string());
    plant(&library, text);
    assert!(super::untouched_library(&roots, "lib/pulse.rs", &read(text)), "the library's own");
    let no_library = StrategyRoots::mine_only(mine.clone());
    assert!(!super::untouched_library(&no_library, "lib/pulse.rs", &read(text)), "no library");
    // The library file changed since it was read: the text run is no longer its.
    assert!(!super::untouched_library(&roots, "lib/pulse.rs", &read("fn on_bar() { }\n")));
    // The user's copy, identical or edited, is the user's own.
    plant(&mine, text);
    assert!(!super::untouched_library(&roots, "lib/pulse.rs", &read(text)), "an identical copy");
    let edited = "fn on_bar() { /* mine */ }\n";
    plant(&mine, edited);
    assert!(!super::untouched_library(&roots, "lib/pulse.rs", &read(edited)), "an edited copy");
}
