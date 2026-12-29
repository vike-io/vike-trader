//! What Claude proposes, over the shell: a reply's change and its run are proposals until a click
//! (`crate::studio::claude_tab`), and Home's ask opens a new strategy with the question.

use super::super::claude_tab::RUN_IT;
use super::super::*;
use super::support::{ready, seeded_store, state_new};
use crate::panes::chat::{NOTE, StudioChatReply, StudioChatRun};
use vike_backtesthub_client::price::PriceBasis;
use vike_mcp::InProcessRun;

/// The last transcript line's role.
fn last_role(st: &StudioState) -> Option<&str> {
    st.chat.history.last().map(|(role, _)| role.as_str())
}

/// **A proposed change is no edit.** The worker's reply lands and the buffer is as it was; Discard leaves it
/// and takes the proposal away; Apply writes it, and says so in the transcript.
#[test]
fn a_proposed_edit_changes_nothing_until_apply_and_discard_leaves_the_buffer() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    let before = st.editor.source().to_string();
    let reply = StudioChatReply {
        text: "done".into(),
        code: "fn on_bar(strategy) {}".into(),
        ..Default::default()
    };
    st.chat_rx = Some(ready(Ok(reply.clone())));
    st.chat.running = true;
    st.poll();
    assert_eq!(st.chat.last, Some(reply.clone()), "the reply is held as a proposal");
    assert_eq!(st.editor.source(), before, "a proposal is not an edit");

    st.discard_proposed_edit();
    assert_eq!(st.editor.source(), before, "Discard leaves the buffer");
    assert!(st.chat.last.as_ref().is_some_and(|last| last.code.is_empty()));
    assert!(!st.apply_proposed_edit(), "nothing is left to apply");
    assert_eq!(st.editor.source(), before);

    st.chat.last = Some(reply.clone());
    assert!(st.apply_proposed_edit());
    assert_eq!(st.editor.source(), reply.code, "Apply writes the proposed code");
    assert_eq!(last_role(&st), Some(NOTE), "the click is noted in the transcript");
    assert!(!st.running, "Apply runs nothing");
}

/// **A proposed run is a button with its price, and no run.** The reply lands and nothing runs; the button
/// reads the Run button's price once there is one; Dismiss starts nothing; only the click starts the page's Run.
#[test]
fn a_proposed_run_shows_its_price_and_starts_only_on_the_click() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.picker.refresh(st.store.as_ref());
    st.picker.select(0);
    let reply = StudioChatReply {
        run: Some(StudioChatRun { kind: InProcessRun::Backtest, profile: "[data]".into() }),
        ..Default::default()
    };
    st.chat_rx = Some(ready(Ok(reply.clone())));
    st.poll();
    assert!(st.chat.last.as_ref().is_some_and(|last| last.run.is_some()));
    assert!(!st.running && st.run_rx.is_none(), "a proposed run is not a run");
    assert_eq!(st.proposed_run_words(), RUN_IT, "no price while the server gave none");

    let price = RunPrice {
        units: 4,
        basis: PriceBasis::History { runs: 3 },
        passes: 0,
        build_units: 0,
        per_instrument: Vec::new(),
    };
    st.run_quote = StudioRunQuote::priced(st.quoted_run(), price);
    st.poll();
    assert_eq!(st.proposed_run_words(), "Run it, about 4 units", "the Run button's price");
    assert!(!st.running && st.run_rx.is_none(), "a price starts nothing either");

    st.dismiss_proposed_run();
    assert!(!st.running && st.run_rx.is_none(), "Dismiss starts nothing");
    assert!(st.chat.last.as_ref().is_some_and(|last| last.run.is_none()));
    st.start_proposed_run();
    assert!(!st.running, "with no proposed run the click's method starts nothing");

    st.chat.last = Some(reply);
    st.start_proposed_run();
    assert!(st.running && st.run_rx.is_some(), "the click starts the page's Run");
    assert!(st.chat.last.as_ref().is_some_and(|last| last.run.is_none()), "one click, one run");
    assert_eq!(last_role(&st), Some(NOTE));
}

/// **A proposed build is a button, and no build.** The reply lands and nothing is built; over a Rhai buffer the
/// button says why it waits; Dismiss builds nothing; only the click sends the Code tab's Build, and where the
/// server priced a build the words say its units.
#[test]
fn a_proposed_build_starts_only_on_the_click_and_says_what_it_costs() {
    use super::super::claude_tab::BUILD_IS_CHARGED;
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    let reply = StudioChatReply { build: true, ..Default::default() };
    st.chat_rx = Some(ready(Ok(reply.clone())));
    st.poll();
    assert!(st.chat.last.as_ref().is_some_and(|last| last.build));
    assert!(st.build_rx.is_none(), "a proposed build is not a build");
    assert_eq!(
        st.proposed_build_price_words(),
        BUILD_IS_CHARGED,
        "no price: it says a build is charged"
    );

    assert!(st.proposed_build_blocked_reason().is_some(), "a Rhai buffer has nothing to build");
    st.start_proposed_build();
    assert!(st.build_rx.is_none(), "refused: nothing is sent");
    st.dismiss_proposed_build();
    assert!(st.build_rx.is_none() && st.chat.last.as_ref().is_some_and(|last| !last.build));

    st.switch_source(StudioStrategySource::Rust);
    st.rust_file = "trend/x.rs".to_string();
    assert_eq!(st.proposed_build_blocked_reason(), None);
    st.start_proposed_build();
    assert!(st.build_rx.is_none(), "with no proposed build the click's method sends nothing");
    let price = RunPrice {
        units: 9,
        basis: PriceBasis::History { runs: 1 },
        passes: 0,
        build_units: 6,
        per_instrument: Vec::new(),
    };
    st.run_quote = StudioRunQuote::priced(st.quoted_run(), price);
    assert!(st.proposed_build_price_words().starts_with("About 6 units."), "the build's own units");

    st.chat.last = Some(reply);
    st.start_proposed_build();
    assert!(st.build_rx.is_some(), "the click sends the Code tab's Build");
    assert!(st.chat.last.as_ref().is_some_and(|last| !last.build), "one click, one build");
    assert_eq!(last_role(&st), Some(NOTE));
}

/// **Home's ask** opens a new strategy on its Claude tab with the question; with no provider key nothing is
/// sent, and the question waits in the box. Over unsaved changes it is refused, as a new strategy is.
#[test]
fn homes_ask_opens_a_new_strategy_with_the_question_waiting_for_a_key() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.ask_claude("a breakout with a stop".to_string());
    assert!(st.strategy_page.open && st.shell == StudioShell::Pages);
    assert_eq!(st.strategy_page.right, strategy_page::StudioStrategyRight::Claude);
    assert!(st.rhai_file.is_empty(), "a new strategy names no file");
    assert_eq!(st.chat.input, "a breakout with a stop", "no key: the question waits in the box");
    assert!(st.chat_rx.is_none() && st.chat.history.is_empty(), "and nothing was sent");

    st.editor.source_mut().push_str("// an edit no file holds\n");
    st.chat.input.clear();
    st.ask_claude("another".to_string());
    assert!(st.chat.input.is_empty(), "refused over unsaved changes: the buffer is not replaced");
}
