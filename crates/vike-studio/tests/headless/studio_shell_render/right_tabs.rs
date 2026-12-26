//! The strategy page's Progress, Indicators and History tabs, rendered: Progress and History over the real
//! wire (a runs database of this test's own, one finished backtest of the open file), Indicators over the
//! registry. No button of these tabs starts a run: each opens a place, and Insert writes one call.

use egui::accesskit::Role;
use egui_kittest::kittest::NodeT;
use vike_studio::{
    StudioChatApiKeys, StudioPage, StudioRunBackend, StudioRunKind, StudioRunSetup, StudioState,
    StudioStrategyRight, StudioStrategyTab,
};

use super::home::{FILE, plant_backtest_run};
use super::research::serve_with_runs;
use super::support::{
    all_text, button, harness_over, has_button, is_disabled, nodes, render_until, settle,
};
use crate::common::{empty_store, seeded_store, strategy_page_state};

/// An address nothing binds: a dial to it is refused at once.
const DEAD: &str = "127.0.0.1:1";

const RUN: &str = "1756000000-1-0";

/// The strategy page of [`FILE`] on its `right` tab, over a server that keeps one finished backtest of it
/// ([`RUN`]: 8 trades, +12.50%), its check asked.
pub(super) fn state_over_one_run(right: StudioStrategyRight) -> StudioState {
    let (dir, store) = empty_store();
    let runs = tempfile::tempdir().expect("a folder");
    let runs_root = runs.path().join("runs").join("runs.db");
    plant_backtest_run(&runs_root, RUN);
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: serve_with_runs(store.clone(), runs_root) };
    st.check_server();
    st.pose_strategy_page(FILE, "// a strategy\n");
    st.strategy_page.right = right;
    // The state keeps every path it needs; the folders live as long as the test's process.
    std::mem::forget((dir, runs));
    st
}

/// [`state_over_one_run`] drawn, its runs list read.
fn over_one_run(right: StudioStrategyRight) -> egui_kittest::Harness<'static, StudioState> {
    let mut h = harness_over(state_over_one_run(right));
    render_until(&mut h, |text| text.iter().any(|t| t.contains("2025-08-24")));
    h
}

/// **Progress reads the file's runs and starts nothing.** The stage, the run's row with the server's own
/// numbers, each check done or not with what the list says ("not run yet" where it holds no such run), and
/// one next step whose button only opens the run setup. The run's row opens that run's result page.
#[test]
fn the_progress_tab_reads_the_files_runs_and_its_button_only_opens_the_setup() {
    let mut h = over_one_run(StudioStrategyRight::Progress);
    let text = all_text(&h);
    for words in [
        "Backtested",
        "What's next",
        "What has been tried",
        "Before you trust it",
        "Last backtest: 8 trades. Fewer than 30 say little.",
        "No walk-forward yet. It tests one unseen period after another.",
        "Enough trades to judge, not yet",
        "It is not luck, not yet",
    ] {
        assert!(text.iter().any(|t| t == words), "{words:?}; rendered: {text:?}");
    }
    assert!(
        text.iter().any(|t| t.starts_with("Every backtest so far read the same market")),
        "one backtest is one market and one period; rendered: {text:?}"
    );
    assert!(!has_button(&h, "Set up a walk-forward"), "one next step, one button");

    assert!(h.state().strategy_page.setup.is_none(), "the setup is shut until the click");
    // Frames, not a settle: the setup and the result page each wait on the server with a spinner.
    button(&h, "Set up a backtest").click();
    h.run_ok();
    let page = &h.state().strategy_page;
    assert_eq!(
        (page.setup, page.kind, page.tab),
        (Some(StudioRunSetup::Again), StudioRunKind::Backtest, StudioStrategyTab::Code)
    );
    assert!(!h.state().running, "opening the setup starts nothing");

    let rows = nodes(&h, |n| {
        let a = n.accesskit_node();
        a.role() == Role::Button && a.label().is_some_and(|l| l.contains("2025-08-24"))
    });
    assert_eq!(rows.len(), 1, "the run's row, named by its cells");
    let label = rows[0].accesskit_node().label().unwrap_or_default();
    for cell in ["Backtest", "+12.50%", "4.00%", "8"] {
        assert!(label.contains(cell), "the row holds the server's own {cell}: {label}");
    }
    rows[0].click();
    h.run_ok();
    let st = h.state();
    assert_eq!(st.page, StudioPage::Backtests);
    assert_eq!(st.run_page.open.as_ref().map(|open| open.run.as_str()), Some(RUN));
    assert!(!st.running, "opening a result runs nothing");
}

/// **History**: the saves of this visit as the Save path recorded them (none: it says so), the file's
/// saved runs counted from the list, and "Show them" opening the Backtests list cut to this file.
#[test]
fn the_history_tab_lists_this_visits_saves_and_shows_the_files_runs() {
    let mut h = over_one_run(StudioStrategyRight::History);
    let text = all_text(&h);
    for words in [
        "Saved in this visit",
        "The file was not saved in this visit.",
        "Saved runs",
        "1 saved run, from 2025-08-24 01:46 UTC.",
    ] {
        assert!(text.iter().any(|t| t == words), "{words:?}; rendered: {text:?}");
    }
    let save = format!("Save 1: {FILE}, fingerprint 1a2b3c4d");
    h.state_mut().strategy_page.saves.push(save.clone());
    settle(&mut h);
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == &save), "the save is listed; rendered: {text:?}");
    assert!(!text.iter().any(|t| t == "The file was not saved in this visit."), "{text:?}");

    button(&h, "Show them").click();
    settle(&mut h);
    let st = h.state();
    assert_eq!(st.page, StudioPage::Backtests);
    assert!(st.run_page.open.is_none(), "the list, not a run's page");
    assert_eq!(st.run_page.backtests.search, FILE, "the list is cut to this file");
    assert!(st.strategy_page.open, "the strategy stays open under its own row");
}

/// **Indicators: the registry's list, and Insert writes the call into the code.** With no click in the code
/// the call lands at its end, at the sliders' values; the page turns to the Code tab. Over a Rust file
/// Insert is off, and the tab says why in words.
#[test]
fn the_indicators_tab_inserts_a_rhai_call_and_says_why_not_for_rust() {
    let (dir, store) = seeded_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    st.strategy_page.right = StudioStrategyRight::Indicators;
    st.strategy_page.tab = StudioStrategyTab::Code;
    st.indicators.select("sma");
    let before = st.editor.source().to_string();
    let mut h = harness_over(st);
    settle(&mut h);
    let listed = nodes(&h, |n| {
        let a = n.accesskit_node();
        a.role() == Role::Button && a.label().is_some_and(|l| l.starts_with("Open the indicator "))
    });
    assert!(listed.len() > 1, "the registry is listed, a button each");
    assert!(!is_disabled(&h, "Insert"), "a Rhai buffer takes the call");
    button(&h, "Insert").click();
    settle(&mut h);
    assert_eq!(h.state().editor.source(), format!("{before}sma(20)"), "the call, at the end");
    assert_eq!(h.state().strategy_page.tab, StudioStrategyTab::Code);
    assert!(!h.state().running, "Insert runs nothing");

    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    st.pose_strategy_page("mine/trend.rs", "// a Rust strategy\n");
    st.strategy_page.right = StudioStrategyRight::Indicators;
    st.indicators.select("sma");
    let mut h = harness_over(st);
    settle(&mut h);
    assert!(is_disabled(&h, "Insert"), "a Rust file: no single call to insert");
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| t.starts_with("Insert writes a Rhai call.")),
        "the reason is on the page; rendered: {text:?}"
    );
}
