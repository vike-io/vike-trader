//! The Claude tab of the strategy page and Home's ask box, rendered: what Claude proposed is drawn as
//! cards and only a click acts, the composer says where the key comes from while there is none, and Home's
//! Ask opens a new strategy with the question on its Claude tab.
//!
//! ⚠ No test here clicks Ask with a key planted, as
//! `the_chat_pane_offers_no_send_without_a_provider_key` does not: a send builds a provider client and
//! talks to it over the network. The proposals are planted as the reply a worker would have delivered.

use vike_mcp::InProcessRun;
use vike_studio::{
    StudioChatApiKeys, StudioChatReply, StudioChatRun, StudioPage, StudioRunBackend, StudioShell,
    StudioStrategyRight,
};

use super::research::serve_with_runs;
use super::support::{
    all_text, button, harness_over, has_button, is_disabled, render_until, run_button,
};
use crate::common::{empty_store, page_state, seeded_store, strategy_page_state};

/// An address nothing binds: a dial to it is refused at once.
const DEAD: &str = "127.0.0.1:1";

/// **Claude proposes, a click acts.** A reply that carries a change and a run draws two cards and what it
/// read; drawing them edits nothing and runs nothing. Discard leaves the buffer and takes the card away;
/// Apply writes the proposed code, and still runs nothing.
#[test]
fn the_claude_tab_draws_the_proposals_and_only_a_click_changes_the_buffer() {
    let (dir, store) = seeded_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let before = st.editor.source().to_string();
    let code = format!("{before}\n// skip the weak crosses\n");
    let reply = StudioChatReply {
        text: "A slower average skips them.".to_string(),
        code: code.clone(),
        steps: vec!["Check a strategy".to_string()],
        run: Some(StudioChatRun { kind: InProcessRun::Backtest, profile: "[data]".to_string() }),
        build: true,
    };
    st.chat.last = Some(reply.clone());
    let mut h = harness_over(st);
    h.run_ok();

    let text = all_text(&h);
    for words in [
        "Proposed change",
        "Proposed run",
        "Check a strategy",
        "Claude never starts a run. It waits for your click.",
        "Changes the editor only. Nothing runs.",
        "Apply the change first: a run uses the code in the editor.",
    ] {
        assert!(text.iter().any(|t| t == words), "{words:?}; rendered: {text:?}");
    }
    assert!(has_button(&h, &run_button("Run it")), "the proposed run is a button");
    assert!(!h.state().running, "drawing a proposed run starts nothing");
    assert!(is_disabled(&h, "Build it"), "a Rhai buffer: the proposed build waits, and says why");
    assert!(
        text.iter().any(|t| t.contains("A build is charged in units")),
        "what a build costs; rendered: {text:?}"
    );
    assert_eq!(h.state().editor.source(), before, "drawing a proposed change edits nothing");

    button(&h, "Discard").click();
    h.run_ok();
    assert_eq!(h.state().editor.source(), before, "Discard leaves the buffer");
    assert!(!has_button(&h, "Apply to editor"), "the discarded change is gone");
    assert!(has_button(&h, &run_button("Run it")), "the proposed run stays");

    button(&h, "Dismiss").click();
    h.run_ok();
    assert!(!has_button(&h, &run_button("Run it")), "the dismissed run is gone");
    assert!(!h.state().running, "Dismiss starts nothing");

    h.state_mut().chat.last = Some(StudioChatReply { run: None, ..reply });
    h.run_ok();
    button(&h, "Apply to editor").click();
    h.run_ok();
    assert_eq!(h.state().editor.source(), code, "Apply writes the proposed code");
    assert!(!h.state().running, "Apply runs nothing");
}

/// **A proposed walk-forward opens the run setup and starts nothing**: its button is the setup's way in,
/// where the run has its own button.
#[test]
fn a_proposed_walk_forward_opens_the_run_setup_and_starts_nothing() {
    let (dir, store) = seeded_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    st.chat.last = Some(StudioChatReply {
        run: Some(StudioChatRun { kind: InProcessRun::WalkForward, profile: String::new() }),
        ..Default::default()
    });
    let mut h = harness_over(st);
    h.run_ok();
    assert!(h.state().strategy_page.setup.is_none(), "the setup is shut until the click");
    button(&h, "Set up a walk-forward").click();
    h.run_ok();
    let page = &h.state().strategy_page;
    assert_eq!(
        (page.setup, page.kind),
        (Some(vike_studio::StudioRunSetup::Again), vike_studio::StudioRunKind::Walkforward)
    );
    assert!(!h.state().running, "opening the setup starts nothing");
}

/// **The key's words.** With no provider key the composer says whose key answers and how it gets into the
/// key store, Ask is disabled, and Claude Desktop's own way in (Settings, AI) is named apart from it. With a
/// key the provider's pick stands in the sentence's place.
#[test]
fn the_claude_tab_says_where_the_key_comes_from_while_there_is_none() {
    let (dir, store) = seeded_store();
    let mut st = strategy_page_state(&store, &dir, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    st.chat.input = "an rsi mean-reversion strategy".to_string();
    let mut h = harness_over(st);
    h.run_ok();
    let text = all_text(&h);
    assert!(is_disabled(&h, "Ask"), "no provider key, no Ask");
    for words in [
        "Claude answers with your own API key.",
        "No provider key found",
        "Settings, AI, Connect Claude",
    ] {
        assert!(text.iter().any(|t| t.contains(words)), "{words:?}; rendered: {text:?}");
    }

    let keys = StudioChatApiKeys { anthropic: Some("not-a-real-key".to_string()), cerebras: None };
    let mut st = strategy_page_state(&store, &dir, keys);
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let mut h = harness_over(st);
    h.run_ok();
    let text = all_text(&h);
    assert!(
        !text.iter().any(|t| t.contains("No provider key found")),
        "a key in the store: no sentence about a missing one; rendered: {text:?}"
    );
    assert!(text.iter().any(|t| t == "Anthropic"), "the provider's pick; rendered: {text:?}");
}

/// **Home's ask box.** A ready question fills the field, and Ask opens a new strategy on its Claude tab with
/// the question in the box: with no key nothing is sent, and the tab's Ask says why.
#[test]
fn homes_ask_box_opens_a_new_strategy_with_the_question_on_its_claude_tab() {
    let (dir, store) = empty_store();
    let runs = tempfile::tempdir().expect("a folder");
    let address = serve_with_runs(store.clone(), runs.path().join("runs").join("runs.db"));
    let mut st = page_state(&store, &dir, StudioPage::Home, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address };
    st.check_server();
    let mut h = harness_over(st);
    let text = render_until(&mut h, |text| text.iter().any(|t| t.starts_with("No runs yet")));
    assert!(
        text.iter().any(|t| t.contains("It never starts a run")),
        "the ask box's sentence; rendered: {text:?}"
    );
    assert!(is_disabled(&h, "Ask"), "nothing typed, nothing to ask");

    let question = "Write a moving average cross with a stop loss";
    button(&h, question).click();
    h.run_ok();
    assert_eq!(h.state().home.ask, question, "a ready question fills the field");
    button(&h, "Ask").click();
    h.run_ok();
    let st = h.state();
    assert_eq!((st.shell, st.page), (StudioShell::Pages, StudioPage::Strategies));
    assert!(st.strategy_page.open, "a new strategy's page opens");
    assert_eq!(st.strategy_page.right, StudioStrategyRight::Claude);
    assert_eq!(st.chat.input, question, "no key: the question waits in the Claude tab's box");
    assert!(st.home.ask.is_empty(), "the ask box is emptied");
    assert!(is_disabled(&h, "Ask"), "and the tab's Ask says why it waits");
}
