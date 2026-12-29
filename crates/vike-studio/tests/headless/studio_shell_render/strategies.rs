//! The Strategies page and the strategy page, rendered: the list over the server's files and its runs, the
//! rows an older version saved on this PC, and the open strategy's page (the Code tab's verdict line, the
//! run gates, the greyed result tabs, the Save dialog).
//!
//! The Saved pane's claims hold here too, on the page that takes its place: Save and Compare are disarmed
//! with nothing to act on, a blank name arms no Save, and a clicked row opens THAT row.

use egui::accesskit::Role;
use egui_kittest::kittest::NodeT;
use vike_backtesthub_client::proto::WireStrategyFile;
use vike_studio::{
    RHAI_CHECKING_CHIP, RHAI_NEEDS_SERVER_CHIP, RUST_EDITOR_CHIP, StudioChatApiKeys, StudioPage,
    StudioRunBackend, StudioRunKind, StudioRunSetup, StudioSavedStrategy, StudioShell,
    StudioStrategyTab,
};
use vike_ui_theme::icons;

use super::home::{FILE, plant_backtest_run};
use super::research::serve_with_runs;
use super::support::{
    all_text, button, buttons, harness_over, has_button, is_disabled, nodes, run_button, run_until,
    settle,
};
use crate::common::{empty_store, page_state, seeded_store, strategy_page_state};

/// An address nothing binds: a dial to it is refused at once.
const DEAD: &str = "127.0.0.1:1";

fn file(path: &str) -> WireStrategyFile {
    WireStrategyFile { file: path.to_string(), build: None, broken: String::new(), edited: false }
}

/// The header's New strategy button, by its accessible name.
fn new_strategy() -> String {
    icons::STRATEGIES.accessible_label("New strategy")
}

/// The bar's Save button, by its accessible name (the Save dialog's button carries the same).
fn save() -> String {
    icons::SAVE.accessible_label("Save")
}

/// **The list is the server's**: each file with its folder, its language and its newest run's return, the
/// search narrowing it, and Open putting THAT file's page in front.
#[test]
fn the_list_shows_the_servers_files_with_their_newest_run_and_opens_one() {
    let (dir, store) = empty_store();
    let runs = tempfile::tempdir().expect("a folder");
    let runs_root = runs.path().join("runs").join("runs.db");
    plant_backtest_run(&runs_root, "1756000000-1-0");
    let mut st = page_state(&store, &dir, StudioPage::Strategies, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: serve_with_runs(store.clone(), runs_root) };
    st.check_server();
    let mut h = harness_over(st);
    // The server's own folder is whatever the checkout holds: wait for both answers, then plant the rows.
    run_until(&mut h, |h| h.state().strategy_files.is_some() && h.state().home.runs.is_some());
    h.state_mut().strategy_files = Some(Ok(vec![file(FILE), file("breakout.rhai")]));
    settle(&mut h);

    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "2 of 2"), "the count; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "momentum.rs"), "the file's name; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "trend"), "its folder; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "+12.50%"), "its newest run's return; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "Not tested yet"), "a file with no run; rendered: {text:?}");

    h.state_mut().strategies.search = "break".to_string();
    settle(&mut h);
    assert!(!has_button(&h, &format!("Open {FILE}")), "the search hides the other file");
    button(&h, "Open breakout.rhai").click();
    h.run_ok();
    let st = h.state();
    assert!(st.strategy_page.open, "Open puts the strategy page in front");
    assert_eq!(st.strategy_page.tab, StudioStrategyTab::Code);
}

/// **With nothing to act on, nothing is armed**: no server and one local row leave Compare disabled, the
/// local row is offered with "Save to my strategies", and its Open loads THAT row into the strategy page.
#[test]
fn a_local_row_is_offered_and_opens_and_compare_is_disarmed_with_one_strategy() {
    let (dir, store) = empty_store();
    let mut st = page_state(&store, &dir, StudioPage::Strategies, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    st.saved.strategies = vec![
        StudioSavedStrategy::rhai("first", "let a = 1;"),
        StudioSavedStrategy::rhai("old one", "let b = 2;"),
    ];
    let mut h = harness_over(st);
    settle(&mut h);
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| t == "Saved on this PC by an older version"),
        "the local rows' title; rendered: {text:?}"
    );
    assert!(has_button(&h, "Save to my strategies: old one"), "each local row offers the save");
    assert!(
        !text.iter().any(|t| t == "Delete"),
        "the page deletes no local row; rendered: {text:?}"
    );

    h.state_mut().saved.strategies.truncate(1);
    settle(&mut h);
    assert!(is_disabled(&h, "Compare on the same data"), "one strategy is nothing to compare");

    button(&h, "Open saved first").click();
    settle(&mut h);
    let st = h.state();
    assert!(st.strategy_page.open && st.shell == StudioShell::Pages);
    assert_eq!(st.editor.source(), "let a = 1;", "the clicked row's code, no other");
}

/// **The price is on screen before the click, beside the button it prices**: Compare says how many
/// backtests it runs and, once the server priced one Run, about how many units in all, on the button's own
/// row; Run backtest carries its estimate in its words.
#[test]
fn compare_and_run_show_their_price_before_the_click() {
    let (dir, store) = seeded_store();
    let mut st = page_state(&store, &dir, StudioPage::Strategies, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    st.saved.strategies = vec![
        StudioSavedStrategy::rhai("first", "let a = 1;"),
        StudioSavedStrategy::rhai("old one", "let b = 2;"),
    ];
    let mut h = harness_over(st);
    settle(&mut h);
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| t == "2 backtests, each priced as one Run"),
        "with no estimate yet Compare still says what it runs; rendered: {text:?}"
    );

    h.state_mut().pose_run_price(12);
    settle(&mut h);
    let words = "2 backtests, about 24 units (about 12 each)";
    let price = nodes(&h, |n| n.accesskit_node().value().as_deref() == Some(words));
    // A label is two nodes of the tree (its box and its text run), both carrying the words.
    assert!(!price.is_empty(), "Compare's price; rendered: {:?}", all_text(&h));
    let row = |n: &egui_kittest::Node<'_>| {
        let b = n.accesskit_node().bounding_box().expect("a drawn node has its box");
        (b.y0, b.y1)
    };
    let (top, bottom) = row(&button(&h, "Compare on the same data"));
    let (price_top, price_bottom) = row(&price[0]);
    assert!(price_top < bottom && top < price_bottom, "the price is on the button's row");

    h.state_mut().pose_strategy_page("mean/reversion.rhai", "let a = 1;");
    settle(&mut h);
    assert!(
        has_button(&h, &run_button("Run backtest, about 12 units")),
        "Run backtest carries its estimate; rendered: {:?}",
        all_text(&h)
    );
}

/// **A new strategy with no run**: its Code tab is open over the shipped script, the page says it is not
/// backtested, and the primary action is "Run backtest"; its first Save asks for a name, and a blank name
/// arms no Save.
#[test]
fn a_new_strategy_opens_on_code_with_run_backtest_and_its_save_asks_for_a_name() {
    let (dir, store) = seeded_store();
    let mut st = page_state(&store, &dir, StudioPage::Strategies, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let mut h = harness_over(st);
    settle(&mut h);
    button(&h, &new_strategy()).click();
    settle(&mut h);

    let st = h.state();
    assert!(st.strategy_page.open, "New strategy opens the strategy page");
    assert_eq!(st.strategy_page.tab, StudioStrategyTab::Code);
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "Written, not yet"), "no file yet; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "Backtested, not yet"), "no run yet; rendered: {text:?}");
    assert!(text.iter().any(|t| t.starts_with("Not backtested yet")), "rendered: {text:?}");
    assert!(!is_disabled(&h, &run_button("Run backtest")), "a picked slice arms Run backtest");

    button(&h, &save()).click();
    settle(&mut h);
    assert!(h.state().strategy_page.save_as.is_some(), "a buffer with no file asks for its name");
    let both = buttons(&h, &save());
    assert_eq!(both.len(), 2, "the bar's Save and the dialog's");
    assert!(
        both.iter().any(|b| b.accesskit_node().is_disabled()),
        "a blank name arms no Save in the dialog"
    );
}

/// **The verdict line is on the Code tab**: a Rhai buffer wears the server's verdict (here that it needs the
/// server, or that it is being asked), a Rust file the chip that says where its verdict comes from, with
/// its Build beside it.
#[test]
fn the_code_tab_carries_the_verdict_line_for_each_language() {
    let (dir, store) = empty_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let mut h = harness_over(st);
    h.run_ok();
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| t == RHAI_NEEDS_SERVER_CHIP || t == RHAI_CHECKING_CHIP),
        "a Rhai buffer's verdict; rendered: {text:?}"
    );
    assert!(!has_button(&h, "Build"), "a Rhai buffer is not built");

    h.state_mut().pose_strategy_page("trend/momentum.rs", "// a Rust strategy\n");
    h.run_ok();
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == RUST_EDITOR_CHIP), "a Rust file's chip; rendered: {text:?}");
    assert!(has_button(&h, "Build"), "a Rust file's Build is on the Code tab's head");
    assert!(
        text.iter().any(|t| t == "trend/momentum.rs"),
        "the open file's name; rendered: {text:?}"
    );
}

/// **The run gates, on the strategy page.** A store with nothing in it arms none of them: Run backtest, the
/// setup's three kinds, the scan, the walk-forward under it, and Send. A store with a slice arms Run
/// backtest, so the first half is not passable by a page that disables everything.
#[test]
fn an_empty_store_arms_no_run_on_the_strategy_page_and_a_seeded_one_arms_run() {
    let (dir, store) = empty_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    st.chat.input = "an rsi mean-reversion strategy".to_string();
    let mut h = harness_over(st);
    h.run_ok();
    assert!(is_disabled(&h, &run_button("Run backtest")), "no slice, no Run backtest");
    assert!(is_disabled(&h, "Ask"), "no provider key, no Ask");

    for (kind, start) in [
        (StudioRunKind::Backtest, "Backtest again"),
        (StudioRunKind::Walkforward, "Run walk-forward"),
        (StudioRunKind::Luck, "Run luck test"),
    ] {
        let page = &mut h.state_mut().strategy_page;
        (page.setup, page.kind) = (Some(StudioRunSetup::Again), kind);
        h.run_ok();
        assert!(is_disabled(&h, &run_button(start)), "no slice, no {start}");
    }
    h.state_mut().strategy_page.setup = Some(StudioRunSetup::Find);
    h.run_ok();
    assert!(is_disabled(&h, &run_button("Run param scan")), "no slice, no scan");
    assert!(is_disabled(&h, "Walk-Forward"), "no slice, no walk-forward");

    let (dir, store) = seeded_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let mut h = harness_over(st);
    h.run_ok();
    assert!(!is_disabled(&h, &run_button("Run backtest")), "a selected slice arms Run backtest");
}

/// **The run setup shows the window a run reads**: From, To and the presets stand beside the data under both
/// Backtest again and Find better settings. Without them a run read the window the classic toolbar last set,
/// which this page never showed.
#[test]
fn the_run_setup_shows_the_run_window() {
    let (dir, store) = seeded_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let mut h = harness_over(st);
    for setup in [StudioRunSetup::Again, StudioRunSetup::Find] {
        h.state_mut().strategy_page.setup = Some(setup);
        h.run_ok();
        let text = all_text(&h);
        for word in ["From", "To"] {
            assert!(
                text.iter().any(|t| t == word),
                "{setup:?}: {word} is on the page; rendered: {text:?}"
            );
        }
        assert!(has_button(&h, "All"), "{setup:?}: the All preset is on the page");
    }
}

/// **The result tabs are present and say why they do not open**: each is drawn, none is a button, and a
/// click on one leaves the Code tab open.
#[test]
fn the_result_tabs_are_drawn_greyed_and_cannot_be_opened() {
    let (dir, store) = empty_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let mut h = harness_over(st);
    h.run_ok();
    for tab in ["Performance", "Trades", "Analysis", "Monte Carlo"] {
        assert!(!has_button(&h, tab), "{tab} is not a button until its page is drawn");
        let drawn = nodes(&h, |n| {
            let a = n.accesskit_node();
            // egui files a label's text under the node's VALUE.
            a.role() == Role::Label && a.value().as_deref() == Some(tab)
        });
        assert_eq!(drawn.len(), 1, "{tab} is drawn once");
        drawn[0].click();
        h.run_ok();
        assert_eq!(h.state().strategy_page.tab, StudioStrategyTab::Code, "{tab} does not open");
    }
}
