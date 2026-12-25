//! The Backtests page and a run's result page, rendered over the real wire (a runs database of this test's
//! own): the list with the server's numbers, a row and Home's link opening THAT run's page, the delete
//! dialog's words, and the refusal a role that lists no runs reads.

use egui::accesskit::Role;
use egui_kittest::kittest::NodeT;
use vike_studio::{
    StudioChatApiKeys, StudioHomeServer, StudioPage, StudioRunBackend, StudioRunsFace,
    StudioRunsFacts, StudioRunsPane, StudioShell,
};
use vike_ui_theme::icons;

use super::home::{FILE, plant_backtest_run};
use super::research::serve_with_runs;
use super::support::{all_text, button, harness_over, has_button, nodes, render_until, settle};
use crate::common::{empty_store, page_state};

const RUN: &str = "1756000000-1-0";

/// `page` of the pages shell over a server that keeps one finished backtest ([`RUN`]), its runs list read.
fn over_one_run(page: StudioPage) -> egui_kittest::Harness<'static, vike_studio::StudioState> {
    let (dir, store) = empty_store();
    let runs = tempfile::tempdir().expect("a folder");
    let runs_root = runs.path().join("runs").join("runs.db");
    plant_backtest_run(&runs_root, RUN);
    let mut st = page_state(&store, &dir, page, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: serve_with_runs(store.clone(), runs_root) };
    st.check_server();
    let mut h = harness_over(st);
    // The state keeps every path it needs; the folders live as long as the test's process.
    std::mem::forget((dir, runs));
    render_until(&mut h, |text| text.iter().any(|t| t == "+12.50%"));
    h
}

/// **The list is the server's, and a row opens ITS run**: the run's numbers in its row, the count above the
/// table, and a click putting that run's result page in front, on the Backtests page.
#[test]
fn the_backtests_page_lists_the_servers_runs_and_a_row_opens_its_page() {
    let mut h = over_one_run(StudioPage::Backtests);
    let text = all_text(&h);
    for words in ["Your runs", "1 of 1"] {
        assert!(text.iter().any(|t| t == words), "{words:?}; rendered: {text:?}");
    }
    let rows = nodes(&h, |n| {
        let a = n.accesskit_node();
        a.role() == Role::Button && a.label().is_some_and(|l| l.contains(FILE))
    });
    assert_eq!(rows.len(), 1, "the run's row, named by its cells; rendered: {text:?}");
    assert!(
        rows[0].accesskit_node().label().is_some_and(|l| l.contains("+12.50%")),
        "the row holds the server's own return"
    );
    rows[0].click();
    settle(&mut h);
    let st = h.state();
    assert_eq!((st.shell, st.page), (StudioShell::Pages, StudioPage::Backtests));
    assert_eq!(st.run_page.open.as_ref().map(|open| open.run.as_str()), Some(RUN));
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == &format!("Run {RUN}")), "the page says its run: {text:?}");
    assert!(!text.iter().any(|t| t == "Your runs"), "the list gives way to the page: {text:?}");

    // Delete asks first, in the site's words; Cancel deletes nothing.
    button(&h, &icons::REMOVE.accessible_label("Delete")).click();
    settle(&mut h);
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "Delete this run?"), "the dialog's title: {text:?}");
    assert!(has_button(&h, &icons::REMOVE.accessible_label("Delete for good")), "{text:?}");
    button(&h, "Cancel").click();
    settle(&mut h);
    assert!(h.state().run_page.open.is_some(), "Cancel keeps the run and its page");
    assert!(!all_text(&h).iter().any(|t| t == "Delete this run?"));

    // The header's way back returns to the list.
    button(&h, StudioPage::Backtests.label()).click();
    settle(&mut h);
    assert!(h.state().run_page.open.is_none());
    assert!(all_text(&h).iter().any(|t| t == "Your runs"));
}

/// **Home's recent row is a link to that run's result page.**
#[test]
fn homes_recent_row_opens_the_runs_page() {
    let mut h = over_one_run(StudioPage::Home);
    let links = nodes(&h, |n| {
        let a = n.accesskit_node();
        a.role() == Role::Link && a.label().as_deref() == Some("Backtest")
    });
    assert_eq!(links.len(), 1, "the row's kind is its link; rendered: {:?}", all_text(&h));
    links[0].click();
    settle(&mut h);
    let st = h.state();
    assert_eq!(st.page, StudioPage::Backtests, "a backtest's page is under Backtests");
    assert_eq!(st.run_page.open.as_ref().map(|open| open.run.as_str()), Some(RUN));
}

/// **A walk-forward is not a Backtests row, and a backtest is not a Walk-forward row**: over one backtest
/// the Walk-forward page says it has none.
#[test]
fn the_walk_forward_page_lists_no_backtest() {
    let mut h = over_one_run(StudioPage::Home);
    h.state_mut().page = StudioPage::Walkforward;
    settle(&mut h);
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "Your walk-forwards"), "rendered: {text:?}");
    assert!(!text.iter().any(|t| t == "+12.50%"), "the backtest is not listed here: {text:?}");
}

/// **A role that lists no runs reads why, in the place of the table**: the refusal's words, no row.
#[test]
fn a_connection_refused_the_runs_reads_why_and_sees_no_row() {
    let why = "Your role on this backtest server does not include this.";
    let mut pane = StudioRunsPane::default();
    let mut h = egui_kittest::Harness::new_ui(move |ui| {
        // The pane draws icons; their family is bound only by the app's type.
        if !vike_ui_theme::harness::type_ready(ui.ctx()) {
            return;
        }
        let facts = StudioRunsFacts {
            server: StudioHomeServer::Connected,
            runs: None,
            refused: Some(why),
            all_asked: false,
        };
        pane.ui(ui, StudioRunsFace::Backtests, facts);
    });
    h.run();
    let text: Vec<String> = h
        .root()
        .children_recursive()
        .flat_map(|n| {
            let a = n.accesskit_node();
            [a.label(), a.value()].into_iter().flatten().map(|t| t.to_string()).collect::<Vec<_>>()
        })
        .collect();
    assert!(text.iter().any(|t| t.contains(why)), "the refusal; rendered: {text:?}");
    assert!(!text.iter().any(|t| t == "Reading the runs…"), "nothing is on its way: {text:?}");
}
