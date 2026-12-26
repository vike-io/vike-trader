//! The PAGES shell and its Home page, rendered: the switch between the two shells over one state, the menu
//! that lists the built pages and no other, and Home over no server, a server with no run, and a server
//! with a run (the real wire, a runs database of this test's own).

use std::path::Path;
use std::sync::Arc;

use vike_data::HistoryStore;

use vike_backtesthub_client::job::{QuotaPeriodWire, TariffLeftWire};
use vike_runs::{
    BACKTEST_RUN_KIND, RunConfig, RunExtras, RunFigures, RunListing, RunManifest, write_run_with,
};
use vike_studio::{StudioChatApiKeys, StudioPage, StudioRunBackend, StudioShell, StudioState};

use super::research::serve_with_runs;
use super::support::{
    all_text, button, harness_over, has_button, label_values, render_until, settle,
};
use crate::common::{empty_store, page_state};
use egui_kittest::kittest::Queryable;

/// An address nothing binds: a dial to it is refused at once.
const DEAD: &str = "127.0.0.1:1";

/// The strategy file the planted run ran.
pub(super) const FILE: &str = "trend/momentum.rs";

/// One finished backtest of [`FILE`] in the runs database `runs_root`, with the numbers its list row shows.
pub(super) fn plant_backtest_run(runs_root: &Path, run_id: &str) {
    let manifest = RunManifest {
        schema: 1,
        run_id: run_id.to_string(),
        kind: BACKTEST_RUN_KIND.to_string(),
        produced_by: "vike-backend".to_string(),
        started_at: "2025-08-24T01:46:40Z".to_string(),
        finished_at: "2025-08-24T01:46:52Z".to_string(),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: RunConfig { path: None, name: None },
        detail: serde_json::json!({ "strategy_file": FILE }),
        kept_rows: Vec::new(),
        cost: None,
    };
    let listing = RunListing {
        figures: RunFigures {
            total_return: Some(0.125),
            max_drawdown: Some(0.04),
            win_rate: Some(0.5),
            n_trades: Some(8),
            ..RunFigures::default()
        },
        ..RunListing::default()
    };
    let extras = RunExtras { listing: Some(&listing), ..RunExtras::default() };
    write_run_with(&runs_root.join(run_id), &manifest, &serde_json::json!({}), &extras)
        .expect("the run's documents");
}

/// Home over the server at `address`, its check asked.
fn home_over(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    dir: &tempfile::TempDir,
    address: &str,
) -> StudioState {
    let mut st = page_state(store, dir, StudioPage::Home, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: address.to_string() };
    st.check_server();
    st
}

/// **The switch.** A session opens on the pages shell, "Back to the old Studio" opens the classic one, its
/// toolbar's link returns to Home, and the editor's text is the same text on both sides: one state under
/// two shells.
#[test]
fn back_opens_the_classic_shell_and_its_link_returns_over_one_state() {
    let (dir, store) = empty_store();
    let mut st = page_state(&store, &dir, StudioPage::Backtests, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let source = st.editor.source().to_string();
    let mut h = harness_over(st);
    settle(&mut h);
    assert!(
        h.query_by_label("New Studio").is_none(),
        "the classic toolbar is not drawn under the pages shell"
    );

    button(&h, "Back to the old Studio").click();
    settle(&mut h);
    assert_eq!(h.state().shell, StudioShell::Classic);
    assert_eq!(h.state().editor.source(), source, "the switch changes no buffer");

    h.get_by_label("New Studio").click();
    settle(&mut h);
    assert_eq!((h.state().shell, h.state().page), (StudioShell::Pages, StudioPage::Home));
    assert_eq!(h.state().editor.source(), source, "nor does the way back");
}

/// **The routing claim, for pages.** Each built page draws under its own name, and the menu offers the
/// built pages and no other: a page with no body is never a row.
#[test]
fn each_built_page_draws_its_own_body_and_the_menu_lists_only_built_pages() {
    let (dir, store) = empty_store();
    for &page in StudioPage::BUILT {
        // The Research page dials the backend's server as it opens: an address nothing binds, never
        // the default one, where a lane box runs a real backtesthub.
        let mut st = page_state(&store, &dir, page, StudioChatApiKeys::default());
        st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
        let mut h = harness_over(st);
        settle(&mut h);
        let text = all_text(&h);
        assert!(text.iter().any(|t| t == page.label()), "{page:?}'s name; rendered: {text:?}");
        let marker = match page {
            StudioPage::Home => "Connect a backtest server",
            StudioPage::Library => "Example strategies",
            StudioPage::Indicators => "indicators your code can call by name",
            StudioPage::Strategies => "Your strategies",
            // No server is connected here: both run lists say how to connect one.
            StudioPage::Backtests | StudioPage::Walkforward => "Connect a backtest server",
            StudioPage::Research => "Run study",
            StudioPage::Data => "No historical data in this store",
            StudioPage::Agents => "Claude Desktop",
        };
        assert!(text.iter().any(|t| t.contains(marker)), "{page:?}'s body; rendered: {text:?}");
        let list = text.iter().any(|t| t == "Your strategies");
        assert_eq!(list, page == StudioPage::Strategies, "the list is the Strategies page's alone");
        for other in StudioPage::ALL {
            // The open page's row is a label, the others are buttons; a page's word elsewhere on the
            // screen (the data picker's "Data") is not a menu row.
            let listed = other == page || has_button(&h, other.label());
            let built = StudioPage::BUILT.contains(&other);
            assert_eq!(listed, built, "{other:?} in the menu of {page:?}; rendered: {text:?}");
        }
    }
}

/// **No server: the page says so and how to connect**, with the check's own reason, and draws no count.
#[test]
fn home_with_no_server_says_how_to_connect_and_counts_nothing() {
    let (dir, store) = empty_store();
    let failed = format!("{DEAD} failed");
    let mut h = harness_over(home_over(&store, &dir, DEAD));
    let text = render_until(&mut h, |text| text.iter().any(|t| t.contains(&failed)));
    assert!(
        text.iter().any(|t| t.contains("Connect a backtest server") && t.contains(&failed)),
        "how to connect, and why it is not; rendered: {text:?}"
    );
    assert!(!text.iter().any(|t| t == "Runs"), "no count without a server; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "Nothing is running."), "the jobs box; rendered: {text:?}");
}

/// **A server with no run**: the counts read 0, "Recent activity" says nothing ran yet, no "Continue" card is
/// offered, and an own server (no tariff) shows no units anywhere.
#[test]
fn home_over_a_server_with_no_run_counts_zero_and_shows_no_units() {
    let (dir, store) = empty_store();
    let runs = tempfile::tempdir().expect("a folder");
    let address = serve_with_runs(store.clone(), runs.path().join("runs").join("runs.db"));
    let mut h = harness_over(home_over(&store, &dir, &address));
    let text = render_until(&mut h, |text| text.iter().any(|t| t.starts_with("No runs yet")));
    assert!(text.iter().any(|t| t == "Runs"), "the Runs tile; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "0"), "...at zero; rendered: {text:?}");
    assert!(
        !text.iter().any(|t| t.contains("Continue where you stopped")),
        "nothing to continue; rendered: {text:?}"
    );
    assert!(
        !text.iter().any(|t| t.to_lowercase().contains("units left")),
        "an own server has no tariff: no units block, no units tile; rendered: {text:?}"
    );
}

/// **A server with a run**: its row in "Recent activity" with the server's own numbers, and "Continue where
/// you stopped" as ONE button, whose click opens that strategy file on the strategy page, in the pages shell.
#[test]
fn home_over_a_server_with_a_run_lists_it_and_continue_is_one_button() {
    let (dir, store) = empty_store();
    let runs = tempfile::tempdir().expect("a folder");
    let runs_root = runs.path().join("runs").join("runs.db");
    plant_backtest_run(&runs_root, "1756000000-1-0");
    let address = serve_with_runs(store.clone(), runs_root);
    let mut h = harness_over(home_over(&store, &dir, &address));
    let text = render_until(&mut h, |text| text.iter().any(|t| t == "Backtest"));
    assert!(text.iter().any(|t| t == "Recent activity"), "rendered: {text:?}");
    assert!(text.iter().any(|t| t == "2025-08-24"), "the run's UTC day; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "8 trades"), "its trade count; rendered: {text:?}");
    assert!(
        text.iter().filter(|t| *t == "+12.50%").count() >= 2,
        "its return, in the row and on the Continue card; rendered: {text:?}"
    );
    assert!(text.iter().any(|t| t == "4.00%"), "the card's drawdown; rendered: {text:?}");

    let name = format!("Continue where you stopped: {FILE}");
    button(&h, &name).click();
    h.run_ok();
    let st = h.state();
    assert_eq!((st.shell, st.page), (StudioShell::Pages, StudioPage::Strategies));
    assert!(st.strategy_page.open, "the file opens on the strategy page");
}

/// **The units block is the tariff's**: drawn under the jobs box once the connection has one, in the
/// site's words.
#[test]
fn the_units_block_shows_a_tariffs_units_and_when_more_come() {
    let (dir, store) = empty_store();
    let mut st = page_state(&store, &dir, StudioPage::Home, StudioChatApiKeys::default());
    st.home.tariff = Some(TariffLeftWire {
        name: "free".to_string(),
        units_left: 250,
        units_per_credit: 100,
        next_credit_ms: 0,
        period: QuotaPeriodWire::Day,
        at_once: 1,
        cap: 100,
        units_in_use: 0,
    });
    let mut h = harness_over(st);
    settle(&mut h);
    let text = label_values(&h);
    assert!(text.iter().any(|t| t == "250 units left"), "rendered: {text:?}");
    assert!(text.iter().any(|t| t == "100 new units every day at 00:00 UTC"), "rendered: {text:?}");
}

/// **The small arrow beside Check opens the server's address**, and closes it again.
#[test]
fn the_arrow_beside_check_opens_the_server_address() {
    let (dir, store) = empty_store();
    let mut h =
        harness_over(page_state(&store, &dir, StudioPage::Home, StudioChatApiKeys::default()));
    settle(&mut h);
    assert!(has_button(&h, "Check"), "the server line's Check");
    assert!(!label_values(&h).iter().any(|t| t == "Address"), "closed when the page opens");
    button(&h, "The backtest server's address").click();
    settle(&mut h);
    assert!(label_values(&h).iter().any(|t| t == "Address"), "the address field's name");
}
