use super::*;
use crate::document::StudyReportDocument;

/// An OLDER server's report (no `study`, no `artifacts`) still reads as a document, so it opens.
#[test]
fn an_older_servers_report_still_reads() {
    let old = r#"{"run_id":"1763424000-1","dir":"/srv/runs/1763424000-1","manifest":{"kind":"study"},"metrics":[{"name":"sharpe","value":null,"nonfinite":"NaN","text":"NaN"}]}"#;
    let report =
        serde_json::from_str::<StudyReportDocument>(old).expect("an old report reads").to_wire();
    assert_eq!(report.run_id.as_deref(), Some("1763424000-1"));
    assert!(report.not_saved.is_none() && report.artifacts.is_empty());
    assert_eq!(report.report.tree[0].value_text(&|_| None).as_deref(), Some("NaN"));
}

fn listed(run_id: &str, kind: vike_runs::RunKind, state: RunStateWire) -> WireListedRun {
    WireListedRun {
        run_id: run_id.to_string(),
        kind,
        produced_by: Some("vike-backend backtesthub".to_string()),
        state,
        started_ms: Some(1_763_510_400_000),
        duration_ms: None,
        strategy_file: None,
        series: Vec::new(),
        interval_ms: None,
        from_ms: None,
        to_ms: None,
        units: None,
        figures: vike_runs::RunFigures { sharpe: Some(1234.5), ..vike_runs::RunFigures::default() },
        tags: Vec::new(),
        baseline: false,
        has_report: true,
        has_source: false,
        manifest: None,
        documents: 0,
    }
}

/// A page asked 0 holds [`RUNS_PAGE_SIZE`], one asked past the maximum holds [`RUNS_PAGE_SIZE_MAX`].
#[test]
fn a_runs_page_size_is_held() {
    assert_eq!(held_page_size(0), RUNS_PAGE_SIZE);
    assert_eq!(held_page_size(7), 7);
    assert_eq!(held_page_size(99_999), RUNS_PAGE_SIZE_MAX);
}

/// **The desktop's page in protocol 11's shape** (`BacktesthubClient::list_runs`): the finished runs only, oldest first
/// (a protocol-12 page is newest first), each kind its manifest's word, and no number reaches a row (R6).
#[test]
fn a_protocol_twelve_page_reads_in_protocol_elevens_shape() {
    use vike_runs::RunKind;
    let list = WireRunList {
        root: "/srv/runs.db".to_string(),
        total: 9,
        page: 1,
        page_size: 4,
        runs: vec![
            listed("4-1", RunKind::Walkforward, RunStateWire::Finished),
            listed("3-1", RunKind::Backtest, RunStateWire::Running),
            listed("2-1", RunKind::Study, RunStateWire::Finished),
            listed("1-1", RunKind::Forward, RunStateWire::Trading),
            listed("0-1", RunKind::Other, RunStateWire::Finished),
        ],
        ..WireRunList::default()
    };
    let page = WireRunPage::from(list);
    assert_eq!((page.total, page.page, page.page_size), (9, 1, 4));
    let rows: Vec<(&str, &str)> =
        page.runs.iter().map(|r| (r.run_id.as_str(), r.kind.as_str())).collect();
    assert_eq!(
        rows,
        [("0-1", "other"), ("1-1", "forward"), ("2-1", "study"), ("4-1", "backtest")],
        "oldest first, the running one left out"
    );
    assert!(!format!("{page:?}").contains("1234"), "no number reaches a protocol-11 row");
}

/// A binary file crosses a msgpack body as its bytes (a `bin`, no base64) and a JSON body as base64 under `data`, and
/// both read back to its bytes.
#[test]
fn a_run_file_crosses_msgpack_as_bin_and_json_as_base64() {
    let bytes = [0u8, 159, 146, 150, b'\n'];
    let artifact = WireRunArtifact::of("1-1", "model.onnx", 0, 5, &bytes);
    let json = serde_json::to_string(&artifact).expect("encodes");
    assert!(json.ends_with(r#""data":"AJ+Slgo="}"#), "{json}");
    assert_eq!(serde_json::from_str::<WireRunArtifact>(&json).expect("decodes"), artifact);
    let msgpack = rmp_serde::to_vec_named(&artifact).expect("encodes");
    // `bin 8` of five bytes, then the bytes themselves.
    assert!(msgpack.windows(7).any(|w| w == [0xc4, 5, 0, 159, 146, 150, b'\n']), "{msgpack:?}");
    assert_eq!(rmp_serde::from_slice::<WireRunArtifact>(&msgpack).expect("decodes"), artifact);
}

/// An unsaved report writes no `run_id`, `dir` or `manifest` key at all, so no reader can take it for a
/// saved run, and its document (what `vike-trader research study --json` prints) is the text a protocol-9 server sent.
#[test]
fn an_unsaved_report_carries_no_run() {
    let report = WireStudyReport {
        not_saved: Some(crate::refusals::RefusalBacktesthubLegacy::carry("disk full")),
        study: "cohort".to_string(),
        ..WireStudyReport::default()
    };
    let json = serde_json::to_string(&report).expect("encodes");
    assert!(!["run_id", "dir", "manifest"].iter().any(|key| json.contains(key)), "{json}");
    let document = serde_json::to_string(&report.to_document(&|_| None)).expect("encodes");
    assert_eq!(
        document,
        r#"{"not_saved":"disk full","study":"cohort","metrics":[],"artifacts":[]}"#
    );
}

/// **A study report from before protocol 10 opens, and renders back to its very text** (the typed-plane spec's P3):
/// the JSON text a protocol-9 server sent (a saved run with a NaN, two ordinary metrics and a -inf, an unsaved one
/// with its reason) reads as its document, crosses as the typed body (its metrics a study's report tree, its reason
/// carried, never an id read off its words), and its document is byte for byte that text again. MUTATION PROOF:
/// drop the carrier, or print a metric's number another way than `crate::report::number_text`, and a line differs.
#[test]
fn a_study_report_from_before_protocol_ten_renders_back_to_its_very_text() {
    let saved = r#"{"run_id":"1763424000-1","dir":"/srv/runs/1763424000-1","manifest":{"kind":"study"},"study":"cohort","metrics":[{"name":"sharpe","value":null,"nonfinite":"NaN","text":"NaN"},{"name":"hit_rate","value":0.5,"nonfinite":null,"text":"0.500000"},{"name":"edge","value":-3.0,"nonfinite":null,"text":"-3.000000"},{"name":"tail","value":null,"nonfinite":"-inf","text":"-inf"}],"artifacts":[{"name":"a.csv","bytes":17}]}"#;
    let unsaved = r#"{"not_saved":"cannot write /srv/runs/1-1/a.csv: No space left on device","study":"cohort","metrics":[{"name":"sharpe","value":1.25,"nonfinite":null,"text":"1.250000"}],"artifacts":[{"name":"a.csv","bytes":17}]}"#;
    for text in [saved, unsaved] {
        let document: StudyReportDocument =
            serde_json::from_str(text).expect("an old report reads");
        let wire = document.to_wire();
        let back: WireStudyReport = rmp_serde::from_slice(&rmp_serde::to_vec_named(&wire).unwrap())
            .expect("the typed body crosses msgpack");
        assert_eq!(back, wire);
        let printed = serde_json::to_string(&back.to_document(&|_| None)).expect("encodes");
        assert_eq!(printed, text);
    }
    let wire = serde_json::from_str::<StudyReportDocument>(saved).unwrap().to_wire();
    assert_eq!(
        wire.report,
        ReportWire::study(&[
            ("sharpe".to_string(), f64::NAN),
            ("hit_rate".to_string(), 0.5),
            ("edge".to_string(), -3.0),
            ("tail".to_string(), f64::NEG_INFINITY),
        ]),
        "a study's report: its tree, typed, and nothing else"
    );
    let unsaved = serde_json::from_str::<StudyReportDocument>(unsaved).unwrap().to_wire();
    let why = unsaved.not_saved.expect("the reason");
    assert_eq!(
        crate::refusals::RefusalBacktesthubLegacy::words_of(&why),
        Some("cannot write /srv/runs/1-1/a.csv: No space left on device"),
        "carried, never an id read off the words"
    );
}

/// **A study's known part crosses typed, and its document keeps it** (protocol 10's step V8): a best and two top points
/// by axis, the report's own catalog metrics and a note go wire → document → JSON → document → wire and come back the
/// same, msgpack keeps the points' and the metrics' numbers, and the document prints them in lines, each metric in its
/// catalog unit (a run result's own rendering). A study that fills none writes no key of it.
#[test]
fn a_studys_known_part_crosses_typed_and_its_document_keeps_it() {
    use vike_analytics::metric_catalog::{MetricId, spec_for};
    use vike_analytics::{
        TRADING_RESULTS_TABLE_SCHEMA, TradingResultsTable, TradingResultsTableMetricValues,
    };
    use vike_model::params::ParamValue;
    let table = |sharpe: f64| TradingResultsTable {
        schema: TRADING_RESULTS_TABLE_SCHEMA,
        name: None,
        invalid: None,
        metrics: TradingResultsTableMetricValues::from_fn(|id| {
            (id == MetricId::Sharpe).then_some(sharpe)
        }),
    };
    let point =
        |fast: i64, sharpe: f64, score: Option<f64>| crate::summary::ParamscanRowSummaryWire {
            values: vec![ParamValue::Int(fast), ParamValue::Int(20)],
            report: Some(table(sharpe)),
            error: None,
            score,
            trade_size: None,
        };
    let catalog = TradingResultsTable {
        metrics: TradingResultsTableMetricValues::from_fn(|id| {
            (id == MetricId::TotalReturn).then_some(0.031)
        }),
        ..table(0.0)
    };
    let mut report = ReportWire::study(&[("folds".to_string(), 4.0)]);
    report.axes = vec!["fast".to_string(), "slow".to_string()];
    report.best = Some(point(5, 1.5, Some(1.5)));
    report.top = vec![point(5, 1.5, Some(1.5)), point(9, 0.75, None)];
    report.metrics = Some(catalog);
    report.notes = vec![crate::refusals::RefusalBacktesthubLegacy::carry("two folds never traded")];
    let wire =
        WireStudyReport { study: "cohort".to_string(), report, ..WireStudyReport::default() };
    let words = |note: &vike_errors::KeptError| {
        crate::refusals::RefusalBacktesthubLegacy::words_of(note).map(str::to_string)
    };
    let document = wire.to_document(&words);
    let text = serde_json::to_string(&document).unwrap();
    let read: StudyReportDocument = serde_json::from_str(&text).unwrap();
    assert_eq!(read, document, "the document reads back");
    let back = read.to_wire();
    assert_eq!(back, wire, "document → wire is the report again");
    let crossed: WireStudyReport =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&back).unwrap()).expect("msgpack");
    assert_eq!(crossed, wire);
    let sharpe = spec_for(MetricId::Sharpe).unit.render(1.5);
    let total_return = spec_for(MetricId::TotalReturn).unit.render(0.031);
    assert_eq!(
        document.known_lines(),
        [
            format!("best:  fast=5  slow=20  score = 1.500000  sharpe = {sharpe}"),
            format!("top 1:  fast=5  slow=20  score = 1.500000  sharpe = {sharpe}"),
            format!(
                "top 2:  fast=9  slow=20  sharpe = {}",
                spec_for(MetricId::Sharpe).unit.render(0.75)
            ),
            format!("metric total_return = {total_return}"),
            "note: two folds never traded".to_string(),
        ]
    );
    let plain = WireStudyReport {
        study: "cohort".to_string(),
        report: ReportWire::study(&[("folds".to_string(), 4.0)]),
        ..WireStudyReport::default()
    };
    let plain = serde_json::to_string(&plain.to_document(&words)).unwrap();
    for key in ["\"best\"", "\"top\"", "catalog_metrics", "\"notes\""] {
        assert!(!plain.contains(key), "{key} in a study that filled none: {plain}");
    }
}
