use super::*;
use crate::scratch_runs::ScratchRuns;
use crate::test_support::{btcusdt_1m_profile, rhai_draft_profile};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};

/// The target the Rhai host logs a script's `print` under when no run holds its output. Spelled here, not imported:
/// the constant is that crate's `pub(crate)`.
const SCRIPT_TARGET: &str = "vike_rhai";

/// A store holding 60 one-minute BTCUSDT bars on binance, what `btcusdt_1m_profile` reads (keep the dir alive).
fn seeded() -> (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>) {
    let dir = tempfile::tempdir().expect("a store root");
    let store = vike_store::HistoryStoreDataFusion::open(dir.path()).expect("the store");
    let bars = vike_studio_core::test_support::walk::random_walk_bars(60, 60_000, Some("BTCUSDT"));
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    store
        .append_bars(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", minute, &bars, None)
        .expect("the store takes bars");
    (dir, Arc::new(store))
}

/// A Studio Run of an editor buffer that prints once at its top level and once a bar: its draft saved under
/// `strategies`, and the profile that runs it.
fn chatty_run(strategies: &std::path::Path) -> Request {
    let src = r#"print("top-level"); fn on_bar() { print("a bar"); }"#;
    Request::RunBacktest(rhai_draft_profile(strategies, src))
}

/// `dirs` reading its strategy files under `strategies`.
fn reading(strategies: &std::path::Path, dirs: StudyDirs) -> StudyDirs {
    let roots = vike_strategy::file::scan::StrategyRoots::mine_only(strategies.to_path_buf());
    StudyDirs { strategies: crate::studio_run::StrategyFiles::hub(roots), ..dirs }
}

/// **A saved run's `print` is the run's file and never a line of the daemon's log** (`vike_rhai::ScriptOutput`): the run a saving daemon keeps holds `vike_runs::SCRIPT_OUTPUT_FILE`, its top level's line first and then its
/// bars' lines, and this thread's capture of the run records no script event. The control is the same run on a daemon
/// that saves nothing: its `print` reaches the log as it always did, so the capture would have seen one.
#[test]
fn a_saved_runs_print_is_its_file_and_never_a_log_line() {
    let (_dir, store) = seeded();
    let files = tempfile::tempdir().expect("a strategies folder");
    let quiet = reading(files.path(), StudyDirs::working_directory());
    let (_, events) = vike_log::capture::captured(|| {
        handle_request(chatty_run(files.path()), &store, &quiet, None, None, None)
    });
    let printed =
        |message: &str| events.iter().any(|e| e.target == SCRIPT_TARGET && e.message == message);
    assert!(printed("top-level") && printed("a bar"), "the control logs the print: {events:?}");

    let runs = ScratchRuns::new();
    let saving = reading(
        files.path(),
        StudyDirs {
            runs_root: runs.path().to_path_buf(),
            save_backtest_runs: true,
            ..StudyDirs::working_directory()
        },
    );
    let ((response, _), events) = vike_log::capture::captured(|| {
        handle_request(chatty_run(files.path()), &store, &saving, None, None, None)
    });
    assert!(matches!(response, Response::Report(_)), "the run answers: {response:?}");
    let leaked: Vec<_> = events.iter().filter(|e| e.target == SCRIPT_TARGET).collect();
    assert!(leaked.is_empty(), "no line of the script reaches the log: {leaked:?}");

    let scan = vike_runs::scan_runs(runs.path());
    let [run] = &scan.runs[..] else { panic!("one saved run: {:?}", scan.diagnostics) };
    let file = vike_runs::read_run_file(&run.dir, vike_runs::SCRIPT_OUTPUT_FILE)
        .expect("the run keeps its script output");
    let file = String::from_utf8(file).expect("text");
    let lines: Vec<&str> = file.lines().collect();
    assert_eq!(lines.first(), Some(&"top-level"), "the top level runs first: {file}");
    assert!(lines.contains(&"a bar"), "then a line a bar: {file}");
    assert!(lines.iter().all(|l| ["top-level", "a bar"].contains(l)), "nothing else: {file}");
}

/// A run whose script writes nothing keeps no script output.
#[test]
fn a_quiet_saved_run_keeps_no_script_output_file() {
    let runs = ScratchRuns::new();
    let files = tempfile::tempdir().expect("a strategies folder");
    let saving = reading(
        files.path(),
        StudyDirs {
            runs_root: runs.path().to_path_buf(),
            save_backtest_runs: true,
            ..StudyDirs::working_directory()
        },
    );
    let quiet = Request::RunBacktest(rhai_draft_profile(files.path(), "fn on_bar() {}"));
    let (_dir, store) = seeded();
    let (response, _) = handle_request(quiet, &store, &saving, None, None, None);
    assert!(matches!(response, Response::Report(_)), "the run answers: {response:?}");
    let scan = vike_runs::scan_runs(runs.path());
    let [run] = &scan.runs[..] else { panic!("one saved run: {:?}", scan.diagnostics) };
    assert!(vike_runs::read_run_file(&run.dir, vike_runs::SCRIPT_OUTPUT_FILE).is_err());
}

/// **A run is estimated from its data plan before it runs** (decision 0330): the 60 minute bars the profile reads are
/// 60 event-passes on one instrument, counted from the store's facts with nothing run and no run saved, at the `.rhai`
/// reference rate (no run of it yet): one unit; a study with no run of it is the reference study's units; a verb that
/// is no run has no estimate.
#[test]
fn a_run_is_estimated_from_its_plan_and_a_ping_has_no_estimate() {
    use vike_backtesthub_client::price::{PriceBasis, ReferenceCase};
    let (_dir, store) = seeded();
    let files = tempfile::tempdir().expect("a strategies folder");
    let dirs = reading(files.path(), StudyDirs::working_directory());
    let run = Request::RunBacktest(rhai_draft_profile(files.path(), "fn on_bar() {}"));
    let asked = Request::PriceRun(Box::new(Request::Summarized(Box::new(run))));
    let Response::RunPrice(price) = handle_request_here(asked, &store, &dirs, None) else {
        panic!("a run has an estimate");
    };
    let [btc] = &price.per_instrument[..] else { panic!("one instrument: {price:?}") };
    assert_eq!(
        (price.units, price.passes, btc.symbol.as_str(), btc.events),
        (1, 60, "BTCUSDT", 60)
    );
    assert_eq!(price.basis, PriceBasis::Reference { case: ReferenceCase::RhaiBars });
    let study = Request::RunStudy(Box::new(vike_backtesthub_client::proto::StudyRunRequestWire {
        study: "never_run".to_string(),
        recipe_toml: String::new(),
        from: String::new(),
        to: String::new(),
        report_unsaved_result: false,
        tier: None,
        recipe: None,
    }));
    let Response::RunPrice(price) =
        handle_request_here(Request::PriceRun(Box::new(study)), &store, &dirs, None)
    else {
        panic!("a study has an estimate");
    };
    assert_eq!(
        (price.units, price.basis),
        (10, PriceBasis::Reference { case: ReferenceCase::Study })
    );
    let ping = handle_request_here(Request::PriceRun(Box::new(Request::Ping)), &store, &dirs, None);
    let Response::Refused(refusal) = &ping else { panic!("a ping has no estimate: {ping:?}") };
    assert_eq!(refusal.id, "backtest.price.not_a_run");
}

/// **A check of a text as the FILE a run reads refuses what that run refuses, under the run's id** (`CheckRhai`'s
/// `file`): a file with no header, one whose ```toml does not parse, and one whose `param()` its header does not
/// declare are each refused by `PriceRun` of a profile naming the file and handing the knob (as a page hands every
/// knob), and by the check under the same id, the run's words in the check's row, beside the knobs the compile alone
/// names. The same text with no `file` is the compile alone and passes (a desktop draft writes its header), a script
/// that does not compile names no knob, and every starter of the checkout's library passes.
#[test]
fn a_check_with_a_file_refuses_what_its_run_refuses_under_the_runs_id() {
    let (_dir, store) = seeded();
    let files = tempfile::tempdir().expect("a strategies folder");
    let dirs = reading(files.path(), StudyDirs::working_directory());
    let ask = |request: Request| handle_request_here(request, &store, &dirs, None);
    let body =
        "let len = param(\"len\", 20.0);\nfn on_bar(strategy) { let m = sma(len.to_int()); }\n";
    let cases = [
        ("bare.rhai", body.to_string(), "profile.strategy.file.header_refused"),
        (
            "broken.rhai",
            format!("// ```toml\n// [strategy\n// ```\n{body}"),
            "profile.strategy.file.header_refused",
        ),
        (
            "undeclared.rhai",
            format!("// ```toml\n// [strategy]\n// ```\n{body}"),
            "profile.strategy.params.refused",
        ),
    ];
    for (file, text, id) in cases {
        std::fs::write(files.path().join(file), &text).expect("the file");
        let profile = format!("{}\n[strategy.params]\nlen = 20.0\n", btcusdt_1m_profile(file));
        let price = ask(Request::PriceRun(Box::new(Request::RunBacktest(profile))));
        let Response::Refused(run) = &price else {
            panic!("{file}: the run is refused: {price:?}")
        };
        let check = ask(Request::CheckRhai { script: text.clone(), file: Some(file.to_string()) });
        let Response::RhaiChecked { params, error: Some(_), diagnostics } = &check else {
            panic!("{file}: the check refuses it: {check:?}")
        };
        let [row] = &diagnostics[..] else { panic!("{file}: one row: {diagnostics:?}") };
        assert_eq!(
            (row.code.as_deref(), row.file.as_deref()),
            (Some(id), Some(file)),
            "{file}: {row:?}"
        );
        assert_eq!(
            *params,
            [("len".to_string(), 20.0)],
            "{file}: a refused check still names its knobs"
        );
        assert!(
            run.text.contains(&format!("[{id}]: {}", row.message)),
            "{file}: the run's refusal ({}) is the check's ({})",
            run.text,
            row.message
        );
        let compiled = ask(Request::CheckRhai { script: text, file: None });
        let Response::RhaiChecked { params: knobs, error: None, .. } = &compiled else {
            panic!("{file}: the compile alone passes: {compiled:?}")
        };
        assert_eq!(params, knobs, "{file}: the refused check's knobs are the compile alone's");
    }
    let broken = ask(Request::CheckRhai {
        script: "fn on_bar(strategy) {".to_string(),
        file: Some("bare.rhai".to_string()),
    });
    let Response::RhaiChecked { params, error: Some(_), diagnostics } = &broken else {
        panic!("a script that does not compile is refused: {broken:?}")
    };
    assert!(params.is_empty(), "a script that does not compile names no knob: {broken:?}");
    assert_eq!(diagnostics.len(), 1, "its compile error is its one row: {broken:?}");
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let starters = vike_strategy::file::scan::starters(&library);
    assert!(!starters.is_empty(), "{} holds no starter", library.display());
    for (file, script) in starters {
        let check = ask(Request::CheckRhai { script, file: Some(file.clone()) });
        let Response::RhaiChecked { params, error: None, .. } = &check else {
            panic!("{file}: a starter passes: {check:?}")
        };
        assert!(!params.is_empty(), "{file}: a starter declares its knobs");
    }
}

/// **The catalog carries the language reference row for row** (`vike_rhai::reference::rows`, both languages' rows),
/// in the listing's order, each kind by its word and each spelling whole, so a page reads the surface from the build
/// that runs the strategy, a Rhai script's and a Rust rule's alike.
#[test]
fn the_catalog_carries_the_language_reference_row_for_row() {
    let files = tempfile::tempdir().expect("a strategies folder");
    let roots = vike_strategy::file::scan::StrategyRoots::mine_only(files.path().to_path_buf());
    let catalog = strategy_catalog(&roots, &vike_rhai::UserIndicators::default());
    let rows: Vec<_> = vike_rhai::reference::rows().collect();
    assert_eq!(catalog.reference.len(), rows.len());
    for (wire, row) in catalog.reference.iter().zip(rows) {
        assert_eq!((wire.name.as_str(), wire.kind.as_str()), (row.name, row.kind.word()));
        for (sent, spelling) in [(&wire.rhai, row.rhai), (&wire.rust, row.rust)] {
            let sent =
                sent.as_ref().map(|s| (s.call.as_str(), s.returns.as_str(), s.note.as_str()));
            assert_eq!(sent, spelling.map(|s| (s.call, s.returns, s.note)), "{}", row.name);
        }
    }
    assert!(catalog.reference.iter().any(|row| row.rhai.is_some() && row.rust.is_some()));
    assert!(catalog.reference.iter().any(|row| row.rhai.is_none()), "a Rust rule's own rows");
}

/// **Every trade-size refusal is a refused order of the run's answer and summary** (the owner's "N entries skipped:
/// the size was smaller than one lot", above all on a run with no trade): a Rhai file whose every entry its size
/// refuses, run as a summarized `RunBacktest` is (`answer_whole_here`: the draft read from the strategies folder, run
/// on the engine, then `crate::run_summary::summarize_answer`), trades nothing, and its whole answer's
/// `TradingRecordWire::refused_orders` and its summary's `RunSummaryWire::refused` each hold ONE row of the refusal's
/// own id, counted once a bar, its example saying it. The list every gate's drop takes: no second list.
#[test]
fn every_trade_size_refusal_is_a_refused_order_of_the_runs_answer_and_summary() {
    let (_dir, store) = seeded();
    let cases = [
        ("tactics.order.size_below_lot", "strategy.entry(Long).size(order_value(0.0001));"),
        ("tactics.order.size_needs_stop", "strategy.entry(Long).size(percent_risk(1));"),
        (
            "tactics.order.size_stop_wrong_side",
            "strategy.entry(Long).size(percent_risk(1)); strategy.exit(Long).stop(close() * 2.0);",
        ),
        ("tactics.order.size_needs_atr", "strategy.entry(Long).size(percent_risk_atr(1, 1000));"),
    ];
    for (id, body) in cases {
        let files = tempfile::tempdir().expect("a strategies folder");
        let src = format!("fn on_bar(strategy) {{ {body} }}");
        // a lot of 0.001, so 0.0001 of money at about 100 floors below one
        let profile =
            format!("{}\n[risk]\nlot_size = 0.001\n", rhai_draft_profile(files.path(), &src));
        let dirs = reading(files.path(), StudyDirs::working_directory());
        let (whole, _, held) =
            answer_whole_here(Request::RunBacktest(profile), &store, &dirs, None);
        let Response::RunResult(wire) = &whole else { panic!("{id}: the run answers: {whole:?}") };
        let want = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(id.as_bytes()));
        assert_eq!(wire.n_trades, 0, "{id}: no entry was sent");
        // a row per distinct drop: a price or a stop among its figures makes one a bar
        let rows: Vec<_> =
            wire.refused_orders.iter().filter(|(d, _)| d.reason.id() == want).collect();
        let refused: u64 = rows.iter().map(|(_, n)| n).sum();
        assert!(refused > 0, "{id}: refused: {:?}", wire.refused_orders);
        assert!(rows.iter().all(|(d, _)| d.symbol == "BTCUSDT"), "{id}: {rows:?}");

        let terms =
            crate::run_summary::SummaryTerms { periods_per_year: 525_600.0, trades_kept: false };
        let summary = match crate::run_summary::summarize_answer(whole, held, terms) {
            crate::run_summary::Summary::Run(document, ..) => document.to_wire(),
            crate::run_summary::Summary::Answer(answer) => panic!("{id}: a summary: {answer:?}"),
        };
        let says = |row: &vike_backtesthub_client::summary::RefusedRowWire| {
            row.detail.examples.first().and_then(|e| e.says.as_ref()).map(|says| says.id())
        };
        let rows: Vec<_> = summary.refused.iter().filter(|row| says(row) == Some(want)).collect();
        let [row] = rows[..] else { panic!("{id}: one summary row: {:?}", summary.refused) };
        assert_eq!(row.count, refused, "{id}: the summary counts what the answer refused");
    }
}
