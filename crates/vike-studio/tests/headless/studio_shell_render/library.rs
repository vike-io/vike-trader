//! The Library and Indicators pages, rendered over a loopback backtesthub that serves this checkout's
//! strategy library: a card with no run of the user's reads "Not tested yet" and one with a run its numbers;
//! opening an example reads its file and writes nothing to the server until Save; and the Indicators page
//! puts a clicked indicator in its side panel.

use std::sync::Arc;

use egui_kittest::Harness;
use vike_backtesthub_client::BacktesthubClient;
use vike_data::HistoryStore;
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::plane::Plane;
use vike_studio::{StudioChatApiKeys, StudioPage, StudioRunBackend, StudioState};
use vike_studio_core::StrategySpec;
use vike_ui_theme::icons;

use super::support::{all_text, button, harness_over, has_button, run_until, settle};
use crate::common::{empty_store, page_state, spawn_backtesthub_server, test_device_keys};

/// The starters of this checkout's strategy library, `(path, text)`: what the served catalogue lists.
fn starters() -> Vec<(String, String)> {
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let starters = vike_strategy::file::scan::starters(&library);
    assert!(
        !starters.is_empty(),
        "the checkout's library holds starters, so the Library has cards"
    );
    starters
}

/// A runs list of one finished backtest per `(strategy file, total return)`, as the server's wire spells it.
fn runs_list(runs: &[(&str, f64)]) -> vike_backtesthub_client::study::WireRunList {
    let rows: Vec<serde_json::Value> = runs
        .iter()
        .enumerate()
        .map(|(i, (file, total_return))| {
            serde_json::json!({
                "run_id": format!("175600000{i}-1-0"), "kind": 1, "state": "Finished", "has_report": true,
                "started_ms": 1_767_225_600_000_i64, "strategy_file": file,
                "figures": { "total_return": total_return, "max_drawdown": 0.04, "n_trades": 8 },
            })
        })
        .collect();
    let list = serde_json::json!({
        "root": "runs.db", "total": rows.len(), "page": 0, "page_size": 50, "runs": rows,
    });
    serde_json::from_value(list).expect("a runs list")
}

/// The Library page over a keyed loopback backtesthub serving this checkout's library, once its catalogue,
/// its runs list and its file list have arrived. Answers the harness and the server's address.
fn library_over_the_checkout(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    dir: &tempfile::TempDir,
) -> (Harness<'static, StudioState>, String) {
    let address = spawn_backtesthub_server(store.clone());
    let mut st = page_state(store, dir, StudioPage::Library, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: address.clone() };
    st.hub_keys = Some(test_device_keys());
    st.check_server();
    let mut h = harness_over(st);
    let shown = format!("{0} of {0} shown", starters().len());
    run_until(&mut h, |h| {
        let st = h.state();
        st.home.runs.is_some() && st.strategy_files.is_some() && all_text(h).contains(&shown)
    });
    (h, address)
}

/// Frames until `done` holds, with no settle after: the strategy page's editor asks the server about its
/// text, and how long that takes is the box's load.
fn frames_until(
    h: &mut Harness<'static, StudioState>,
    done: impl Fn(&Harness<'static, StudioState>) -> bool,
) {
    for _ in 0..800 {
        h.run_ok();
        if done(h) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the server's answer never reached the shell; rendered: {:?}", all_text(h));
}

/// Whether the server lists `file` as the user's EDITED copy of a library file, asked of the server itself.
fn server_holds_an_edited_copy(address: &str, file: &str) -> bool {
    let mut client = BacktesthubClient::connect_authed_on(
        address,
        &test_device_keys(),
        Scope::Write,
        Plane::Backtest,
    )
    .expect("the loopback hub answers its own device");
    let files = client.list_strategy_files().expect("the strategy files");
    files.iter().any(|row| row.file == file && row.edited)
}

/// **A card's numbers are the user's own last run, and no run reads "Not tested yet".** Every example is a
/// card; with no run of the user's each says "Not tested yet", and a run of one example's file puts that
/// run's return on that card alone.
#[test]
fn a_card_with_no_run_reads_not_tested_yet_and_one_with_a_run_its_numbers() {
    let (dir, store) = empty_store();
    let (mut h, _) = library_over_the_checkout(&store, &dir);
    let starters = starters();
    let untested = |h: &Harness<'static, StudioState>| {
        all_text(h).iter().filter(|t| *t == "Not tested yet").count()
    };

    h.state_mut().home.runs = Some(Ok(runs_list(&[])));
    settle(&mut h);
    assert_eq!(untested(&h), starters.len(), "no run: every card says so; {:?}", all_text(&h));
    for (file, _) in &starters {
        assert!(has_button(&h, &format!("Open the example {file}")), "{file} is a card");
    }

    let file = starters[0].0.as_str();
    h.state_mut().home.runs =
        Some(Ok(runs_list(&[("drafts/0123456789abcdef.rhai", 0.5), (file, 0.125)])));
    settle(&mut h);
    let text = all_text(&h);
    assert_eq!(untested(&h), starters.len() - 1, "one card has a run; rendered: {text:?}");
    assert!(text.iter().any(|t| t == "+12.50%"), "its return; rendered: {text:?}");
    assert!(!text.iter().any(|t| t == "+50.00%"), "a draft's run is no card's; rendered: {text:?}");
}

/// **Opening an example changes no file on the server until Save.** A click reads the example onto the
/// strategy page under the Library; untouched it runs AS ITS FILE (no draft is saved), an edit makes it a
/// draft, and only "Save to my strategies" writes: the server then lists the user's edited copy.
#[test]
fn opening_an_example_changes_no_file_on_the_server_until_save() {
    let (dir, store) = empty_store();
    let (mut h, address) = library_over_the_checkout(&store, &dir);
    let (file, code) = starters().swap_remove(0);

    button(&h, &format!("Open the example {file}")).click();
    frames_until(&mut h, |h| h.state().rhai_file == file);
    let st = h.state();
    assert!(st.strategy_page.open && st.strategy_page.example, "the example's page is in front");
    assert_eq!(st.page, StudioPage::Library, "under the Library's row of the menu");
    assert_eq!(st.editor.source(), code, "the library's text, read");
    assert!(
        matches!(st.current_spec(), StrategySpec::File { file: ran, .. } if ran == file),
        "an untouched example runs as its file: {:?}",
        st.current_spec()
    );
    assert!(has_button(&h, "Library"), "the way back is the Library");

    h.state_mut().editor.source_mut().push_str("\n// my change\n");
    h.run_ok();
    assert!(
        !matches!(h.state().current_spec(), StrategySpec::File { .. }),
        "an edited example is a draft of the buffer"
    );
    assert!(!server_holds_an_edited_copy(&address, &file), "opening and editing wrote nothing");

    button(&h, &icons::SAVE.accessible_label("Save to my strategies")).click();
    frames_until(&mut h, |h| !h.state().strategy_page.example);
    assert!(server_holds_an_edited_copy(&address, &file), "Save wrote the user's copy");
    assert!(has_button(&h, &icons::SAVE.accessible_label("Save")), "it is the user's own file now");
}

/// **The Indicators page**: the registry as cards under a count, and a clicked card's indicator in the side
/// panel with its Compute.
#[test]
fn the_indicators_page_lists_the_registry_and_opens_one_in_its_side_panel() {
    let (dir, store) = empty_store();
    let st = page_state(&store, &dir, StudioPage::Indicators, StudioChatApiKeys::default());
    let mut h = harness_over(st);
    settle(&mut h);
    let all = vike_indicators::registry().len();
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| *t == format!("{all} of {all} shown")),
        "the count; rendered: {text:?}"
    );
    assert!(!has_button(&h, "Compute"), "no indicator is open yet");

    h.state_mut().indicators.search = "connors".to_string();
    settle(&mut h);
    button(&h, "Open the indicator Connors RSI").click();
    settle(&mut h);
    assert!(has_button(&h, "Compute"), "the side panel previews the clicked indicator");
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "(connors_rsi)"), "its registry name; rendered: {text:?}");
}
