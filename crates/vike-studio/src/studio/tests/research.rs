//! The Research pane over the shell: a study runs on the server only over the Source backend, a
//! finished study asks for the newest runs again, and the study result screen — a saved run's and
//! an unsaved one's — is the central panel, with a study's own numbers and never a backtest's columns.

use super::super::*;
use super::support::{ready, seeded_store, state_new};
use crate::panes::research::StudioStudyKnown;
use vike_backtesthub_client::refusals::RefusalBacktesthubLegacy;
use vike_backtesthub_client::report::ReportWire;
use vike_backtesthub_client::study::{StudyTierWire, WireListedStudy, WireStudyArtifact};
use vike_backtesthub_client::summary::ParamscanRowSummaryWire;
use vike_model::params::ParamValue;
use vike_studio_core::STUDY_METRICS_NOTE;

/// One Rhai study with no recipe.
fn one_study() -> WireStudyListing {
    WireStudyListing {
        root: "/srv/vike/user_data/research/studies".to_string(),
        studies: vec![WireListedStudy {
            name: "counting".to_string(),
            tier: StudyTierWire::Rhai,
            recipes: Vec::new(),
        }],
        diagnostics: Vec::new(),
    }
}

/// A study report as the server answers it: a finite metric, a `NaN` one (worded by the report's one
/// renderer, never rounded into a number) and one artifact; saved under `dir`, or not saved and why (its
/// sentence carried, as an older server's).
fn report(not_saved: Option<&str>) -> WireStudyReport {
    let saved = not_saved.is_none();
    WireStudyReport {
        run_id: saved.then(|| "1756000000-1-0".to_string()),
        dir: saved.then(|| "/srv/vike/user_data/runs/1756000000-1-0".to_string()),
        manifest: None,
        not_saved: not_saved.map(RefusalBacktesthubLegacy::carry),
        study: "counting".to_string(),
        report: ReportWire::study(&[
            ("n_bars".to_string(), 400.0),
            ("oos_sharpe".to_string(), f64::NAN),
        ]),
        artifacts: vec![WireStudyArtifact { name: "notes.txt".to_string(), bytes: 5 }],
    }
}

/// Every text of the shell's frame with `report` as the last study run on the study surface.
fn study_screen(report: WireStudyReport) -> String {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.center = StudioCenterView::Study;
    st.study_last = Some(Ok(report));
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 960.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, st: &mut StudioState| {
                // The shell draws icons; their family is bound only by the app's type.
                if vike_ui_theme::harness::type_ready(ui.ctx()) {
                    st.ui(ui);
                }
            },
            st,
        );
    h.run();
    vike_ui_theme::harness::tree_text(&h)
}

/// **The study result surface** and the R6 claim asserted where a reader meets it: the study's own
/// numbers under a heading that names them as a study's, `STUDY_METRICS_NOTE` VERBATIM beside them,
/// the server's path in "Saved to", each artifact with its size — and not one cell of the backtest
/// results surface on screen at the same time.
#[test]
fn a_study_result_renders_its_own_surface_and_never_a_backtests_columns() {
    let text = study_screen(report(None));
    for want in [
        crate::STUDY_RESULT_TITLE,
        "n_bars",
        "400.000000",
        "NaN",
        STUDY_METRICS_NOTE,
        "/srv/vike/user_data/runs/1756000000-1-0",
        "notes.txt  (5 bytes)",
    ] {
        assert!(text.contains(want), "{want:?} must be on the study surface; rendered: {text}");
    }
    for backtest_cell in ["profit_factor", "max_drawdown", "final_equity", "win_rate"] {
        assert!(
            !text.contains(backtest_cell),
            "{backtest_cell:?} is a backtest column and must not share the frame with a study's \
             numbers; rendered: {text}"
        );
    }
}

/// **A run the server could not save is the same screen**: its reason in red, its numbers, and
/// "Saved to" saying it was not — never a run id that does not exist.
#[test]
fn an_unsaved_study_result_shows_its_numbers_and_says_it_was_not_saved() {
    let text = study_screen(report(Some("the disk is full")));
    for want in ["Not saved: the disk is full", "NOT saved — the disk is full", "n_bars", "NaN"] {
        assert!(text.contains(want), "{want:?} must be on the study surface; rendered: {text}");
    }
    assert!(!text.contains("1756000000-1-0"), "an unsaved run has no id; rendered: {text}");
}

/// **A study's known part is on its own surface, in a run result's blocks**: its best and top points under its
/// params, its catalog metrics in the Performance tab's words, its notes; its named numbers and the study note stay.
#[test]
fn a_studys_known_part_shows_in_a_run_results_blocks() {
    let text = study_screen(WireStudyReport { report: known_report(), ..report(None) });
    for want in [
        crate::STUDY_RESULT_TITLE,
        "n_bars",
        "Best point",
        "Top points",
        "fast",
        "Score",
        "1.250000",
        "Maximum drawdown",
        "12.50%",
        "Catalog metrics",
        "Total return",
        "4.20%",
        "Notes",
        "the window holds one regime",
        STUDY_METRICS_NOTE,
    ] {
        assert!(text.contains(want), "{want:?} must be on the study surface; rendered: {text}");
    }
}

/// A study runs on the server over the backend's Write dial: the selected study is dispatched and
/// the study surface shows.
#[test]
fn a_study_runs_over_the_backend() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    // `state_new`'s backend: port 1, so the dispatched dial is refused at once.
    st.backend = StudioRunBackend::Source { address: "127.0.0.1:1".to_string() };
    st.research.begin_listing("127.0.0.1:1");
    st.research.apply_studies(Ok(one_study()));
    st.start_study();
    assert!(st.study_rx.is_some(), "the backend runs the selected study on the server");
    assert_eq!(st.center, StudioCenterView::Study);
}

/// A finished study's run belongs in the list it was saved into: `poll` asks for the newest page of
/// runs again when the report lands.
#[test]
fn a_finished_study_asks_for_the_newest_runs_again() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.study_rx = Some(ready(Ok(report(None))));
    st.poll();
    assert!(matches!(st.study_last, Some(Ok(_))), "the report is the last study run");
    assert!(st.research_runs_rx.is_some(), "...and page 0 of the runs is asked again");
}

/// A study report whose known part is filled: two params, a best point and two top points (each scored, its Sharpe
/// and drawdown by catalog id), its own total return, and a note; its tree one named number.
fn known_report() -> ReportWire {
    use vike_analytics::metric_catalog::MetricId;
    use vike_analytics::{
        TRADING_RESULTS_TABLE_SCHEMA, TradingResultsTable, TradingResultsTableMetricValues,
    };
    let table = |metrics: &[(MetricId, f64)]| TradingResultsTable {
        schema: TRADING_RESULTS_TABLE_SCHEMA,
        name: None,
        invalid: None,
        metrics: TradingResultsTableMetricValues::from_fn(|id| {
            metrics.iter().find(|(given, _)| *given == id).map(|(_, v)| *v)
        }),
    };
    let point = |fast: i64, sharpe: f64| ParamscanRowSummaryWire {
        values: vec![ParamValue::Int(fast), ParamValue::Int(20)],
        report: Some(table(&[(MetricId::Sharpe, sharpe), (MetricId::MaxDrawdown, 0.125)])),
        error: None,
        score: Some(sharpe),
        trade_size: None,
    };
    ReportWire {
        axes: vec!["fast".to_string(), "slow".to_string()],
        best: Some(point(5, 1.25)),
        top: vec![point(5, 1.25), point(7, 0.5)],
        metrics: Some(table(&[(MetricId::TotalReturn, 0.042)])),
        notes: vec![vike_backtesthub_client::refusals::RefusalBacktesthubLegacy::carry(
            "the window holds one regime",
        )],
        ..ReportWire::study(&[("n_bars".to_string(), 400.0)])
    }
}

/// **A study's known part is worded by a run result's renderers**: its points under its params, its score as the
/// report's one renderer prints a number, and each catalog metric a point recorded as a column in the Performance
/// tab's words and unit (a percent at two decimals); its own metrics as Performance rows; its notes in words. A
/// study that filled none has nothing to show.
#[test]
fn a_studys_known_part_is_worded_as_a_runs_results() {
    use vike_analytics::metric_catalog::{MetricId, spec_for};
    let known = StudioStudyKnown::of(vike_errors::HubKey::LOCAL, &known_report());
    assert_eq!(known.columns, ["fast", "slow", "Score", "Sharpe", "Maximum drawdown"]);
    let sharpe = |v: f64| spec_for(MetricId::Sharpe).unit.render(v);
    let best = ["5", "20", "1.250000", sharpe(1.25).as_str(), "12.50%"].map(str::to_string);
    assert_eq!(known.best.as_deref(), Some(best.as_slice()));
    assert_eq!(known.top.len(), 2);
    assert_eq!(known.top[1][..3], ["7", "20", "0.500000"]);
    let (words, text, hover) = &known.metrics[0];
    assert_eq!((known.metrics.len(), words.as_str(), text.as_str()), (1, "Total return", "4.20%"));
    assert!(hover.as_deref().is_some_and(|h| h.starts_with("total_return: ")), "{hover:?}");
    assert_eq!(known.notes, ["the window holds one regime"]);
    assert!(!known.is_empty());
    assert!(StudioStudyKnown::of(vike_errors::HubKey::LOCAL, &ReportWire::study(&[])).is_empty());
}
