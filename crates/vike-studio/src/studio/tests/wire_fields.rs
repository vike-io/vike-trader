//! The run fields of 2026-11-20 as the shell sends them, in the run's profile since the research-cloud plan's row 5.4:
//! the funding switch (OFF unless ticked) on every run, a Rhai script's values and costs on a plain Run, and what the
//! panes know of what the server serves.

use super::super::*;
use super::support::{
    poll_while, seeded_store, spawn_backtesthub_server, state_new, test_device_keys,
};
use std::sync::Arc;
use vike_backtesthub_client::proto::{FEATURE_RHAI_AUTHORING, FEATURE_STRATEGY_FILES};

/// Run what the panes hold over the seeded slice and wait for its summary (never the previous run's, which
/// `last` holds while this one runs).
fn run_to_end(st: &mut StudioState) -> vike_backtesthub_client::summary::RunSummaryWire {
    st.start_run();
    poll_while(st, |st| st.running);
    match &st.last {
        Some(Ok(view)) => view.summary.clone(),
        other => panic!("the run must land: {other:?}"),
    }
}

/// **A plain Run of a Rhai script sends the pane's values and costs** (`RhaiWithParameters`, its draft's params), and
/// the server runs the script at them: the editor's trading script charged a commission ends lower than the bare
/// script. With no value set it is the bare script. The funding switch rides in the same profile, and the real
/// server takes both.
#[test]
fn a_plain_rhai_run_sends_its_values_and_costs() {
    let (dir, store) = seeded_store();
    let address = spawn_backtesthub_server(Arc::clone(&store));
    let mut st = state_new(&dir, store);
    st.backend = crate::backend::backtesthub::StudioRunBackend::Source { address };
    st.hub_keys = Some(test_device_keys());
    st.picker.select(0);
    st.strategy_source = StudioStrategySource::Rhai;
    let script = crate::panes::editor::StudioEditorPane::default().source().to_string();
    *st.editor.source_mut() = script.clone();
    let own = run_to_end(&mut st);
    assert!(own.n_trades > 0, "the editor's script trades over the seeded bars");
    assert_eq!(st.current_spec(), StrategySpec::rhai(script));
    st.grid = vec![StudioParamRow { name: "fast".into(), value: "3".into(), ..Default::default() }];
    match st.current_spec() {
        StrategySpec::RhaiWithParameters { parameters, .. } => {
            assert_eq!(parameters.get("fast").and_then(|v| v.as_integer()), Some(3));
        }
        other => panic!("a Rhai run with a value carries it: {other:?}"),
    }
    st.grid.clear();
    let commission = ("commission".to_string(), "1".to_string());
    let row = StudioParamRow { name: commission.0, value: commission.1, ..Default::default() };
    st.conditions.costs = vec![row];
    st.conditions.funding = true;
    let charged = run_to_end(&mut st);
    assert!(charged.final_equity < own.final_equity, "the commission reached the run");
}

/// **The funding switch is OFF unless ticked**, rides on every run's engine settings with the capital, is persisted
/// with the test conditions.
#[test]
fn the_funding_switch_is_off_by_default_and_reaches_every_run() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    assert!(!st.conditions.funding, "off unless ticked");
    assert_eq!(st.run_engine(), StudioRunSettings::default());
    st.conditions.funding = true;
    st.conditions.capital = "500".to_string();
    assert_eq!(st.run_engine(), StudioRunSettings { cash: Some(500.0), funding: true });
    assert!(st.workspace_snapshot().test_conditions.funding, "persisted in the workspace");
}

/// **The panes know what the server serves** as its last check said: unknown while not checked, a feature it does not
/// advertise `Some(false)`, one it does `Some(true)`, and unknown again while not connected.
#[test]
fn the_panes_follow_what_the_server_serves() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    assert_eq!(st.server_serves(FEATURE_RHAI_AUTHORING), None, "not checked");
    st.server_check = Some(Ok(Vec::new()));
    assert_eq!(st.server_serves(FEATURE_RHAI_AUTHORING), Some(false));
    let served = vec![FEATURE_RHAI_AUTHORING.to_string(), FEATURE_STRATEGY_FILES.to_string()];
    st.server_check = Some(Ok(served));
    assert_eq!(st.server_serves(FEATURE_RHAI_AUTHORING), Some(true));
    assert_eq!(st.server_serves(FEATURE_STRATEGY_FILES), Some(true));
    st.server_check = Some(Err("unreachable".into()));
    assert_eq!(st.server_serves(FEATURE_STRATEGY_FILES), None, "not connected: not known");
}
