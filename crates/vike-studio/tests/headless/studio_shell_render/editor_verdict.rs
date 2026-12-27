//! The editor header's verdict per strategy source — the BACKTEST SERVER's answer about a Rhai buffer, over the
//! real wire, and the check saying it needs the server when none is connected: a strategy file's Rust buffer is
//! not judged as Rhai, and every control that writes Rhai is refused over one.

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::NodeT;
use vike_data::HistoryStore;
use vike_studio::{
    RHAI_CHECKING_CHIP, RHAI_NEEDS_SERVER_CHIP, RUST_EDITOR_CHIP, StudioChatApiKeys,
    StudioRunBackend, StudioState, StudioStrategySource, StudioTab,
};
use vike_ui_theme::icons;

use super::support::{
    all_text, button, buttons, disclosure, harness_over, has_button, is_disabled, render_until,
    run_until, settle,
};
use crate::common::{empty_store, seeded_store, spawn_backtesthub_server, state, test_device_keys};

/// This checkout's strategy library (`strategies/`), whose starters (files marked `starter = true`) the served
/// catalogue lists.
fn checkout_library() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies")
}

/// `st` pointed at a loopback backtesthub serving `store` over this checkout's library, and asked whether it
/// answers, as the desktop asks once the device key is seeded: the editor's check and the strategy catalogue (the
/// library's starters) are that server's (`crate::common::spawn_backtesthub_server`'s, over this checkout's library).
fn served(mut st: StudioState, store: &Arc<dyn HistoryStore + Send + Sync>) -> StudioState {
    st.backend = StudioRunBackend::Source { address: spawn_backtesthub_server(store.clone()) };
    st.hub_keys = Some(test_device_keys());
    st.check_server();
    st
}

/// Whether a Rhai check is on its way to the server: the editor header's checking chip. While it is, the Param
/// scan pane's "being read" spinner asks for a frame every frame, so a `settle` would count frames until the
/// server answers, a number the box's load decides.
fn rhai_checking(h: &Harness<'static, StudioState>) -> bool {
    all_text(h).iter().any(|t| t == RHAI_CHECKING_CHIP)
}

/// Frames until the server's starters reached the Sweep pane (its template Load is armed) and its answer
/// about the buffer did too: the connect that brings the starters sends the Rhai check.
fn templates_arrived(h: &mut Harness<'static, StudioState>) {
    run_until(h, |h| !is_disabled(h, "Load") && !rhai_checking(h));
}

/// Frames until the server has answered the Rhai check a mode switch or a template load sent.
fn rhai_checked(h: &mut Harness<'static, StudioState>) {
    run_until(h, |h| !rhai_checking(h));
}

// ======================= the editor header's verdict, per strategy source =======================

/// A REAL strategy file author's source: the Rust strategy both live smokes build — the builder's own and
/// `crates/vike-studio/tests/studio_live_path_smoke.rs`, which includes these same bytes. A strategy
/// the builder service actually compiles, not a fragment invented to fail a Rhai parse, because
/// the defect was a VALID strategy file wearing a red header chip.
const STRATEGY_FILE_SOURCE: &str =
    include_str!("../../../../vike-strategy-builder/tests/fixtures/live_smoke_strategy.rs.in");

/// The editor header's Rhai error chip (`● error`, the server engine's words on hover), found by
/// PREFIX.
fn rhai_error_chip(text: &[String]) -> bool {
    text.iter().any(|t| t.starts_with("● error"))
}

/// The inline banner under the header: `icons::FAILED`, a space, then the server engine's words.
/// Found by that PREFIX — the icon followed by words — which no other label carries (the central
/// panel's failure mark is the icon alone). The header chip's twin: both said the same wrong thing
/// about a strategy file, so both are asserted.
fn rhai_error_banner(text: &[String]) -> bool {
    let banner = icons::FAILED.accessible_label("");
    text.iter().any(|t| t.starts_with(&format!("{banner} ")))
}

/// **The measured defect: a Strategy file's Rust buffer was judged as RHAI.** On the real v0.1.34 GUI a
/// valid strategy file read `● error · line 4` (red) in the editor header beside the `● built <sha>` of
/// its own successful Build — `crates/vike-studio/src/studio/workers.rs`'s `poll` ran the Rhai
/// compile check on the buffer whatever `strategy_source` said.
///
/// ONE harness, three poses, and every switch is a CLICK on the Strategy pane's own mode buttons
/// rather than an assignment — so it also proves the verdict follows the button the operator
/// actually presses:
///
/// 1. **Rhai mode (the session default) over the same Rust source shows the red chip and the
///    banner.** That is the control, and it is correct: Rhai mode would RUN this buffer as Rhai.
///    Without it the Strategy file pose's "no error chip" could pass for the wrong reason — a source rhai
///    happens to accept, or a header that stopped rendering a chip at all.
/// 2. **Strategy file mode drops both, shows no green verdict either, and says what is known instead**
///    ([`RUST_EDITOR_CHIP`]). A bare "no red" would be satisfied by `● compiles`, which is the
///    same lie in the other colour — nothing judged this buffer.
/// 3. **Back to Rhai re-checks**: the red chip returns with the source unchanged, so no "no
///    verdict" state is carried across the switch.
///
/// The state-machine twin (what `poll` HOLDS, frame after frame) is
/// `crates/vike-studio/src/studio/tests/shell_state.rs`'s
/// `strategy_file_mode_holds_no_rhai_verdict_and_rhai_mode_rechecks_on_return`.
#[test]
fn a_strategy_file_buffer_is_not_judged_as_rhai_and_the_same_buffer_in_rhai_mode_is() {
    let (dir, store) = empty_store();
    let mut st = state(&store, &dir, StudioTab::Strategy, StudioChatApiKeys::default());
    *st.editor.source_mut() = STRATEGY_FILE_SOURCE.to_string();
    st.saved_source = st.editor.source().to_string();
    let mut h = harness_over(served(st, &store));

    // 1 — the control: the server's verdict.
    let text = render_until(&mut h, rhai_error_chip);
    assert_eq!(
        h.state().strategy_source,
        StudioStrategySource::Rhai,
        "a session starts in Rhai mode"
    );
    assert!(
        rhai_error_chip(&text),
        "the control: Rust source in RHAI mode must wear the Rhai error chip; rendered: {text:?}"
    );
    assert!(rhai_error_banner(&text), "...and its inline banner; rendered: {text:?}");
    assert!(
        !text.iter().any(|t| t == RUST_EDITOR_CHIP),
        "Rhai mode is not Strategy file mode; rendered: {text:?}"
    );

    // 2 — the fix.
    button(&h, "My strategy (Rust)").click();
    settle(&mut h);
    assert_eq!(h.state().strategy_source, StudioStrategySource::Rust, "the click must take");
    let text = all_text(&h);
    assert!(
        !rhai_error_chip(&text),
        "a Strategy file's Rust buffer must not be judged as Rhai; rendered: {text:?}"
    );
    assert!(!rhai_error_banner(&text), "...nor bannered as a Rhai error; rendered: {text:?}");
    assert!(
        !text.iter().any(|t| t == "● compiles"),
        "...nor passed as Rhai either — nothing has judged this buffer; rendered: {text:?}"
    );
    assert!(
        text.iter().any(|t| t == RUST_EDITOR_CHIP),
        "the header must say what IS known: the language, and that Build is the verdict; \
         rendered: {text:?}"
    );

    // 3 — the way back: the server is asked again, so the frames wait for its answer before they settle.
    button(&h, "My strategy (Rhai)").click();
    let text = render_until(&mut h, rhai_error_chip);
    assert_eq!(h.state().strategy_source, StudioStrategySource::Rhai, "the click must take");
    assert!(
        rhai_error_chip(&text),
        "back in Rhai mode the same buffer must be re-checked and fail again; rendered: {text:?}"
    );
    assert!(
        !text.iter().any(|t| t == RUST_EDITOR_CHIP),
        "...and the Strategy file chip must not outlive the switch; rendered: {text:?}"
    );
}

/// **With no backtest server connected the check says it needs one, never a silent pass**: the header
/// wears the needs-the-server chip (not `● compiles`), the banner says why with a Check again, and every
/// template loader is disabled because the starters are the server's too.
#[test]
fn a_rhai_buffer_with_no_server_says_the_check_needs_one() {
    let (dir, store) = seeded_store();
    let st = state(&store, &dir, StudioTab::Sweep, StudioChatApiKeys::default());
    let mut h = harness_over(st);
    settle(&mut h);
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == RHAI_NEEDS_SERVER_CHIP), "rendered: {text:?}");
    let banner = icons::WARNING.accessible_label("The script is checked on the backtest server: ");
    assert!(text.iter().any(|t| t.starts_with(&banner)), "the why, in words; rendered: {text:?}");
    assert!(has_button(&h, "Check again"), "...and a way to ask again");
    assert!(is_disabled(&h, "Load"), "the starters are the server's: no Load without it");
    assert!(is_disabled(&h, "Load a template"), "...nor the results panel's");
}

/// **Every control that writes RHAI into the editor is refused over a Strategy file's Rust buffer, and
/// armed over a Rhai one.** There are four: the Sweep pane's template `Load`, each `Browse
/// templates` card's `Load`, the empty results panel's `Load a template`, and the AI Copilot's
/// `Apply to editor`. Before this, all four wrote Rhai straight over the strategy file's Rust source while
/// `StrategyFile (Rust)` stayed selected — and a Strategy file save keeps no copy of the source, so that was the
/// only copy. `crates/vike-studio/src/studio/strategy.rs`'s `rhai_writer_blocked_reason` argues why
/// they are refused rather than made to switch the source; its unit twin
/// `strategy_file_mode_refuses_every_rhai_writer_and_the_rhai_modes_do_not` pins the check INSIDE the
/// write.
///
/// Each pose flips ONLY the strategy source over one harness, so the one thing that moves the
/// controls is the mode. Rhai first, as the control — every loader armed, so the Strategy file pose's
/// "disabled" cannot be a control that is always off — then Strategy file, where a click on a refused
/// control must leave the buffer and the mode exactly as they were, then Rhai again, where the same
/// click writes. The gallery is OPENED (its header is clicked), so its cards are really in the tree:
/// the count assertion is what stops a gallery that rendered no cards passing "all disabled"
/// vacuously.
///
/// The starters are the loopback backtesthub's (its strategy catalogue), so the harness waits for them
/// first; they are its library's marked files (`vike_strategy::file::scan::starters` of this checkout's).
///
/// ⚠ The clicks are safe: a template load and an Apply are pure buffer writes — no worker, no
/// network. `Send` is never pressed.
#[test]
fn every_rhai_writer_is_refused_over_a_strategy_file_buffer_and_armed_over_a_rhai_one() {
    // SEEDED, so a slice is pickable and the empty results panel offers `Load a template`.
    let (dir, store) = seeded_store();
    let mut st = state(&store, &dir, StudioTab::Sweep, StudioChatApiKeys::default());
    *st.editor.source_mut() = STRATEGY_FILE_SOURCE.to_string();
    st.saved_source = st.editor.source().to_string();
    let mut h = harness_over(served(st, &store));
    templates_arrived(&mut h);
    disclosure(&h, "Browse templates").click();
    settle(&mut h);
    let starters = vike_strategy::file::scan::starters(&checkout_library());
    assert!(
        !starters.is_empty(),
        "the checkout's library holds starters, so the gallery has cards"
    );
    let loaders = 1 + starters.len();

    // Rhai — the control.
    let loads = buttons(&h, "Load");
    assert_eq!(loads.len(), loaders, "the pane's Load plus one per gallery card must be on screen");
    assert!(loads.iter().all(|n| !n.accesskit_node().is_disabled()), "Rhai mode arms every Load");
    assert!(!is_disabled(&h, "Load a template"), "...and the results panel's loader");

    // Strategy file — refused, all of them, and a click writes nothing.
    h.state_mut().strategy_source = StudioStrategySource::Rust;
    settle(&mut h);
    let loads = buttons(&h, "Load");
    assert_eq!(loads.len(), loaders, "Strategy file mode must still SHOW the loaders, disabled");
    assert!(
        loads.iter().all(|n| n.accesskit_node().is_disabled()),
        "no template Load may write Rhai over a Strategy file's Rust buffer"
    );
    assert!(is_disabled(&h, "Load a template"), "...nor the results panel's loader");
    buttons(&h, "Load")[0].click();
    settle(&mut h);
    button(&h, "Load a template").click();
    settle(&mut h);
    assert_eq!(
        h.state().editor.source(),
        STRATEGY_FILE_SOURCE,
        "a refused loader must not touch the buffer"
    );
    assert_eq!(h.state().strategy_source, StudioStrategySource::Rust, "...nor switch the mode");

    // Rhai again — the same click now writes, so the refusal above was the mode's doing.
    h.state_mut().strategy_source = StudioStrategySource::Rhai;
    rhai_checked(&mut h);
    buttons(&h, "Load")[0].click();
    rhai_checked(&mut h);
    assert_eq!(
        h.state().editor.source(),
        starters[h.state().template_index].1,
        "in Rhai mode the pane's Load writes the selected template"
    );

    // The copilot's Apply, the fourth writer, on its own pane.
    let generated = "fn on_bar() {}";
    let mut st = state(&store, &dir, StudioTab::Chat, StudioChatApiKeys::default());
    *st.editor.source_mut() = STRATEGY_FILE_SOURCE.to_string();
    st.saved_source = st.editor.source().to_string();
    st.chat.last =
        Some(vike_studio::StudioChatReply { code: generated.to_string(), ..Default::default() });
    let mut h = harness_over(st);
    settle(&mut h);
    assert!(!is_disabled(&h, "Apply to editor"), "the control: Rhai mode arms Apply");
    h.state_mut().strategy_source = StudioStrategySource::Rust;
    settle(&mut h);
    assert!(is_disabled(&h, "Apply to editor"), "Apply must not write Rhai over Rust source");
    button(&h, "Apply to editor").click();
    settle(&mut h);
    assert_eq!(
        h.state().editor.source(),
        STRATEGY_FILE_SOURCE,
        "a refused Apply must not touch the buffer"
    );
    h.state_mut().strategy_source = StudioStrategySource::Rhai;
    settle(&mut h);
    button(&h, "Apply to editor").click();
    settle(&mut h);
    assert_eq!(h.state().editor.source(), generated, "in Rhai mode the same click applies");
}
