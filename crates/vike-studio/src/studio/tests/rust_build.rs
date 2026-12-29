//! Rust mode's Build -> sha -> Run ordering: the spec it resolves (the FILE), Run refused until a
//! Build has answered, the staleness guard around an edit, the guard that the editor holds the
//! server's file, a failed Build, and a reloaded sha.

use super::super::*;
use super::support::{answered_build, poll_while, seeded_store, state_new};
use vike_backtesthub_client::refusals::CheckRefused;
use vike_utility::errors::{DiagnosticSeverity, SourceDiagnostic};

/// The file `st` holds as opened from the server: `rust_file` and the editor's current text, as an
/// Open would have left them.
fn opened(st: &mut StudioState, file: &str) {
    st.rust_file = file.to_string();
    st.opened_rust_file = Some((file.to_string(), st.editor.source().to_string()));
}

/// Flipping to Rust makes `current_spec` resolve the strategy FILE the buffer is built as: a hub
/// runs a `.rs` file in a sandboxed child and loads no artifact by its sha (plan 2b), so the sha
/// never crosses into a run.
#[test]
fn rust_mode_makes_current_spec_resolve_the_file() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    *st.editor.source_mut() =
        "pub fn events<B>(p: &vike_model::params::Params) -> Box<dyn Strategy<B>> { todo!() }"
            .to_string();
    st.rust_file = "my/strat.rs".to_string();
    st.rust_sha = Some("a".repeat(64));
    match st.current_spec() {
        StrategySpec::File { file, params, .. } => {
            assert_eq!(file, "my/strat.rs");
            assert!(params.is_empty());
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

/// The ordering rule from the spec, as a test: Run must not be reachable while no sha is held,
/// because the server would be asked for an artifact that does not exist yet.
#[test]
fn run_is_refused_until_a_build_has_returned_a_sha() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    opened(&mut st, "my/strat.rs");
    st.rust_sha = None;
    assert!(st.run_blocked_reason().is_some(), "Run must be blocked with no sha");

    st.rust_sha = Some("a".repeat(64));
    assert!(st.run_blocked_reason().is_none(), "a returned sha must clear the refusal");
}

/// **Run runs the server's FILE, so the editor must hold it as it was opened.** A buffer typed in,
/// or one edited and built since the Open, would report on the server's text instead of the code
/// in front of the author: refused in words, and cleared by the file's own text.
#[test]
fn a_rust_run_is_refused_while_the_editor_is_not_the_opened_file() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    st.rust_file = "my/strat.rs".to_string();
    *st.editor.source_mut() = "// typed in".to_string();
    st.build_rx = answered_build("// typed in", Ok("c".repeat(64)));
    st.poll();
    assert_eq!(st.run_blocked_reason(), Some(RUST_RUN_NEEDS_THE_FILE), "no file was opened");

    opened(&mut st, "my/strat.rs");
    assert_eq!(st.run_blocked_reason(), None, "the buffer is the file as opened, and built");

    *st.editor.source_mut() = "// edited".to_string();
    st.build_rx = answered_build("// edited", Ok("d".repeat(64)));
    st.poll();
    assert_eq!(st.run_blocked_reason(), Some(RUST_RUN_NEEDS_THE_FILE), "built, but not the file");

    st.rust_file = "other/strat.rs".to_string();
    *st.editor.source_mut() = "// typed in".to_string();
    st.build_rx = answered_build("// typed in", Ok("c".repeat(64)));
    st.poll();
    assert_eq!(
        st.run_blocked_reason(),
        Some(RUST_RUN_NEEDS_THE_FILE),
        "the opened text belongs to another path"
    );
}

/// **THE SEQUENCING CONTRACT, folded through the real `poll`.** A build's `Ok(sha)` arrives on
/// the same worker channel every other dispatch uses, and delivering it does exactly two
/// things: it sets the sha, and it records the source that sha was built FROM. Nothing here
/// dispatches a run — Run is what the operator presses next, and this delivery is what stops
/// `run_blocked_reason` refusing it.
#[test]
fn a_delivered_build_sha_unblocks_run_and_nothing_else_is_dispatched() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    *st.editor.source_mut() = "// v1".to_string();
    opened(&mut st, "my/strat.rs");
    assert!(st.run_blocked_reason().is_some(), "no sha yet");

    st.build_rx = answered_build("// v1", Ok("c".repeat(64)));
    assert!(st.any_running(), "a build in flight is an in-flight worker like any other");
    st.poll();

    assert_eq!(st.rust_sha.as_deref(), Some("c".repeat(64).as_str()));
    assert_eq!(st.rust_built_source.as_deref(), Some("// v1"));
    assert!(st.run_blocked_reason().is_none(), "the sha must unblock Run");
    assert!(st.build_rx.is_none(), "the receiver is consumed");
    // ⚠ The half that would be easy to leave out: a build must NOT start a run.
    assert!(!st.running, "a build answers with a sha and dispatches nothing");
    assert!(st.run_rx.is_none(), "a build must not have queued a run");
    assert!(st.last.is_none(), "and must not have fabricated a result");
}

/// **The STALENESS guard.** Editing after a successful build re-blocks Run: the held sha names
/// the PREVIOUS artifact, so running would report on code the author already replaced — with
/// plausible numbers and no error, which is the worst shape a defect can take here.
#[test]
fn an_edit_after_a_build_blocks_run_until_it_is_rebuilt() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    *st.editor.source_mut() = "// v1".to_string();
    opened(&mut st, "my/strat.rs");
    st.build_rx = answered_build("// v1", Ok("c".repeat(64)));
    st.poll();
    assert!(st.run_blocked_reason().is_none());

    *st.editor.source_mut() = "// v2".to_string();
    let reason = st.run_blocked_reason().expect("an edit must re-block Run");
    assert!(reason.contains("changed"), "{reason}");

    // Building again clears the staleness, with the NEW source recorded; v2 is not the file.
    st.build_rx = answered_build("// v2", Ok("d".repeat(64)));
    st.poll();
    assert_eq!(st.run_blocked_reason(), Some(RUST_RUN_NEEDS_THE_FILE));
    assert_eq!(st.rust_sha.as_deref(), Some("d".repeat(64).as_str()));
}

/// A FAILED build must not leave the previous sha standing. The buffer the author is looking
/// at is the one that failed to compile, so an unchanged "built abc123" chip beside it would
/// invite a Run over the LAST artifact and report it as this code.
#[test]
fn a_failed_build_clears_the_sha_rather_than_leaving_a_stale_one() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    *st.editor.source_mut() = "// v1".to_string();
    st.build_rx = answered_build("// v1", Ok("c".repeat(64)));
    st.poll();
    assert!(st.rust_sha.is_some());

    *st.editor.source_mut() = "// v2 (does not compile)".to_string();
    st.build_rx = answered_build(
        "// v2 (does not compile)",
        Err("error[E0425]: cannot find value `x`".to_string()),
    );
    st.poll();

    assert!(st.rust_sha.is_none(), "a failed build must not leave the old sha standing");
    assert!(st.run_blocked_reason().is_some(), "and Run must be blocked again");
    match &st.build_last {
        // rustc's diagnostics reach the author VERBATIM — the design's `Err(<rustc
        // diagnostics as text>)`.
        Some(Err(e)) => assert!(e.text.contains("E0425"), "{e}"),
        other => panic!("expected the diagnostics, got {other:?}"),
    }
}

/// A sha RELOADED from a saved row is not blocked by STALENESS, because this shell never held the
/// source that artifact was built from — a saved row carries a path and a sha and no text. It
/// still runs only over the file as opened: Run runs the server's file.
#[test]
fn a_reloaded_saved_sha_is_not_refused_as_stale() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    *st.editor.source_mut() = "// v1".to_string();
    st.build_rx = answered_build("// v1", Ok("c".repeat(64)));
    st.poll();

    // What the saved-row arm does: path + sha in, provenance cleared.
    st.rust_sha = Some("e".repeat(64));
    st.rust_built_source = None;
    *st.editor.source_mut() = "// something else entirely".to_string();
    opened(&mut st, "reloaded.rs");
    assert!(
        st.run_blocked_reason().is_none(),
        "a reloaded row must run — its artifact's source was never in this buffer"
    );
}

/// A build in flight is not started twice: a second press would race the first, and whichever
/// finished last would decide the sha.
#[test]
fn a_second_build_press_while_one_is_in_flight_is_a_no_op() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    st.rust_file = "my/strat.rs".to_string();
    *st.editor.source_mut() = "// v1".to_string();
    st.build_rx = answered_build("// v1", Ok("c".repeat(64)));
    st.start_rust_build();
    st.poll();
    assert_eq!(
        st.rust_sha.as_deref(),
        Some("c".repeat(64).as_str()),
        "the in-flight build's answer must survive a second press"
    );
}

/// **The staleness guard across the BUILD's own window — the defect the guard was blind to.**
/// The author presses Build on v1, keeps typing while cargo runs (a build takes minutes), and
/// the sha for v1 lands while the buffer holds v2. That sha names v1's artifact, so Run must stay
/// blocked with the staleness reason: running it would report v1's behaviour as v2's.
///
/// Driven through the REAL dispatch (`dispatch_rust_build`, the body of
/// `start_rust_build`) with a receiver whose sender this test holds, so the recorded source
/// is whatever the dispatch captured — not a value the test planted beside the answer. The
/// sent source and FILE are asserted too, so the test also pins WHAT was handed to the builder.
#[test]
fn an_edit_made_while_the_build_runs_is_not_recorded_as_built() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    *st.editor.source_mut() = "// v1".to_string();
    opened(&mut st, "my/strat.rs");

    let (tx, rx) = std::sync::mpsc::channel::<Result<(String, Option<_>), CheckRefused>>();
    let mut handed_to_builder: Option<(String, String)> = None;
    st.dispatch_rust_build(|file, source| {
        handed_to_builder = Some((file, source));
        rx
    });
    assert_eq!(
        handed_to_builder,
        Some(("my/strat.rs".to_string(), "// v1".to_string())),
        "the builder is sent the file's path and the buffer"
    );

    // The author keeps typing while the build runs; frames keep polling a pending build.
    *st.editor.source_mut() = "// v2".to_string();
    st.poll();
    assert!(st.rust_sha.is_none(), "nothing has answered yet");

    tx.send(Ok(("c".repeat(64), None))).expect("the dispatch holds the receiver");
    st.poll();
    assert_eq!(st.rust_sha.as_deref(), Some("c".repeat(64).as_str()), "the sha is accepted");
    assert_eq!(
        st.rust_built_source.as_deref(),
        Some("// v1"),
        "the sha is the build of what was SENT, not of the buffer when it landed"
    );
    let reason =
        st.run_blocked_reason().expect("an edit made during the build must leave Run blocked");
    assert!(reason.contains("changed since the last Build"), "the STALENESS reason: {reason}");

    // The comparison is against the sent bytes exactly: undoing the edit unblocks Run.
    *st.editor.source_mut() = "// v1".to_string();
    assert!(st.run_blocked_reason().is_none(), "the buffer is v1 again, which is what was built");
}

/// **Save writes the buffer to its server file, and its answer makes that text the file a Run
/// runs** (the owner's ruling of 2026-11-13: the backtesthub manages the strategy files). Folded
/// through the real `poll`: the answer's one line names the file, the sha and the state, the list is
/// fetched again, and in Rust mode the saved text is the opened file — so after its Build, Run goes.
#[test]
fn a_save_answer_names_the_file_sha_and_state_and_the_saved_text_is_the_file_run_runs() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    // A dial nothing answers: the list fetch the save starts must reach no real daemon.
    st.backend = crate::backend::backtesthub::StudioRunBackend::Source {
        address: "127.0.0.1:1".to_string(),
    };
    st.strategy_source = StudioStrategySource::Rust;
    st.rust_file = "my/strat.rs".to_string();
    *st.editor.source_mut() = "// edited".to_string();
    st.build_rx = answered_build("// edited", Ok("c".repeat(64)));
    st.poll();
    assert_eq!(st.run_blocked_reason(), Some(RUST_RUN_NEEDS_THE_FILE), "not on the server yet");

    let (tx, rx) = std::sync::mpsc::channel();
    st.save_file_rx = Some((("my/strat.rs".to_string(), "// edited".to_string()), rx));
    let entry = vike_backtesthub_client::proto::WireStrategyFile {
        file: "my/strat.rs".to_string(),
        build: Some(vike_backtesthub_client::proto::StrategyFileBuildWire::Built {
            sha256: "c".repeat(64),
        }),
        broken: String::new(),
        edited: false,
    };
    tx.send(Ok(("c".repeat(64), entry))).unwrap();
    st.poll();
    assert_eq!(
        st.save_file_last,
        Some(Ok("saved my/strat.rs · sha256 cccccccc · built cccccccc".to_string()))
    );
    assert!(st.strategy_files_rx.is_some(), "the list is fetched again");
    assert_eq!(st.run_blocked_reason(), None, "the server's file is now this built buffer");
}

/// **A Save over a file a LIVE strategy trades asks first** (the owner's ruling of 2026-12-10): the server's confirm
/// refusal holds the Save as a question, not an error; "cancel" writes nothing and says so; "save" sends the SAME
/// text again with its confirmation, whatever the editor holds by then.
#[test]
fn a_save_over_a_live_traded_file_asks_and_sends_the_held_text_on_confirm() {
    use vike_backtesthub_client::strategy_save::RefusalBacktesthubStrategySave;
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.backend = crate::backend::backtesthub::StudioRunBackend::Source {
        address: "127.0.0.1:1".to_string(),
    };
    let refusal = RefusalBacktesthubStrategySave::LiveUnconfirmed {
        file: "trend/live.rs".to_string(),
        mounts: "the daemon profile `p`'s mount bybit BTCUSDT.P 1m".to_string(),
    };
    // The refusal as the client returns the server's frame: its id kept.
    let held = || {
        let (tx, rx) = std::sync::mpsc::channel();
        let refused = vike_backtesthub_client::refusals::call_error(refusal.clone().into());
        tx.send(Err(refused)).unwrap();
        Some((("trend/live.rs".to_string(), "// held".to_string()), rx))
    };

    st.save_file_rx = held();
    st.poll();
    assert!(st.save_file_last.is_none(), "a question, not an error: {:?}", st.save_file_last);
    assert_eq!(
        st.save_live_confirm.as_ref().map(|(f, t, _)| (f.as_str(), t.as_str())),
        Some(("trend/live.rs", "// held"))
    );
    st.cancel_live_save();
    assert!(st.save_live_confirm.is_none());
    assert!(
        matches!(&st.save_file_last, Some(Err(e)) if e.contains("not saved")),
        "{:?}",
        st.save_file_last
    );

    st.save_file_rx = held();
    st.poll();
    *st.editor.source_mut() = "// edited after the question".to_string();
    st.confirm_live_save();
    assert!(st.save_live_confirm.is_none());
    assert_eq!(
        st.save_file_rx.as_ref().map(|((f, t), _)| (f.as_str(), t.as_str())),
        Some(("trend/live.rs", "// held")),
        "the confirmed Save sends the text the question was about"
    );
}

/// Save is refused, with the reason on the button, where the shell can already see it would be:
/// a strategy-FILE pick (it writes the editor buffer), no file name, or a name of the other
/// language. The server judges the rest of the path itself.
#[test]
fn save_says_why_it_is_refused_before_anything_is_sent() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.backend = crate::backend::backtesthub::StudioRunBackend::Source {
        address: "127.0.0.1:1".to_string(),
    };
    st.strategy_source = StudioStrategySource::File;
    assert!(st.save_blocked_reason().is_some_and(|w| w.contains("editor buffer")));
    st.strategy_source = StudioStrategySource::Rhai;
    st.rhai_file.clear();
    assert_eq!(st.save_blocked_reason(), Some("Name the file first."));
    st.rhai_file = "trend/x.rs".to_string();
    assert_eq!(st.save_blocked_reason(), Some("A Rhai buffer saves as a .rhai file."));
    st.rhai_file = "trend/x.rhai".to_string();
    assert_eq!(st.save_blocked_reason(), None);
    st.strategy_source = StudioStrategySource::Rust;
    st.rust_file = "trend/x.rhai".to_string();
    assert_eq!(st.save_blocked_reason(), Some("A Rust buffer saves as a .rs file."));

    // A refused dial comes back as the save's error, in words, and nothing else moves.
    st.rust_file = "trend/x.rs".to_string();
    st.start_save_strategy_file();
    assert_eq!(st.save_blocked_reason(), Some("A save is running."));
    poll_while(&mut st, |st| st.save_file_last.is_none());
    assert!(
        matches!(&st.save_file_last, Some(Err(e)) if e.contains("127.0.0.1:1")),
        "{:?}",
        st.save_file_last
    );
    assert!(st.opened_rust_file.is_none(), "a refused save makes nothing the server's file");
}

/// The shell over a Rust buffer `source` whose last Build failed with `diagnostics` and these `rows`, one frame run.
fn failed_build_shell(
    source: &str,
    diagnostics: &str,
    rows: Vec<SourceDiagnostic>,
) -> (tempfile::TempDir, egui_kittest::Harness<'static, StudioState>) {
    let refused = CheckRefused { text: diagnostics.to_string(), diagnostics: rows };
    shell_over(StudioStrategySource::Rust, source, Some(refused))
}

/// One error row of a failed Build, as the builder answers it (u29).
fn error_row(file: &str, line: u32, column: u32, code: &str, message: &str) -> SourceDiagnostic {
    SourceDiagnostic {
        file: Some(file.to_string()),
        line: Some(line),
        column: Some(column),
        severity: DiagnosticSeverity::Error,
        message: message.to_string(),
        code: Some(code.to_string()),
    }
}

/// The shell over a `language` buffer `source`, its last check refused with `refused` if any: a Rust buffer's
/// Build, a Rhai buffer's server check of this very text.
fn shell_over(
    language: StudioStrategySource,
    source: &str,
    refused: Option<CheckRefused>,
) -> (tempfile::TempDir, egui_kittest::Harness<'static, StudioState>) {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = language;
    *st.editor.source_mut() = source.to_string();
    if st.buffer_is_rhai() {
        let revision = st.editor.revision();
        st.rhai_check = refused.map(|refused| (revision, StudioRhaiAnswer::Fails(refused)));
    } else {
        st.build_last = refused.map(Err);
    }
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 960.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, st: &mut StudioState| {
                if vike_ui_theme::harness::type_ready(ui.ctx()) {
                    st.ui(ui);
                }
            },
            st,
        );
    h.run();
    (dir, h)
}

/// **A failed Build's errors are a list under the editor, each on its line, and a click goes there**:
/// the cursor lands at the start of the line rustc named, in the focused editor. The list is the refusal's
/// rows (u29); a row in another file (the SDK's, under `<sdk>/`) is no line of the buffer and is not listed.
#[test]
fn a_failed_build_lists_its_errors_and_a_click_puts_the_cursor_on_the_line() {
    use egui_kittest::kittest::Queryable as _;
    let source = "pub fn build() {\n    let rungs = 1;\n    rungz + 1;\n}\n";
    let diagnostics = "error[E0425]: cannot find value `rungz` in this scope\n --> trend/rungs.rs:3:5\n  |\n3 |     rungz + 1;\n  |     ^^^^^\n";
    let rows = vec![
        error_row("trend/rungs.rs", 3, 5, "E0425", "cannot find value `rungz` in this scope"),
        error_row("<sdk>/crates/vike-model/src/params.rs", 82, 12, "E0308", "mismatched types"),
    ];
    let (_dir, mut h) = failed_build_shell(source, diagnostics, rows);
    let row = "line 3:5 · error[E0425]: cannot find value `rungz` in this scope";
    let text = vike_ui_theme::harness::tree_text(&h);
    assert!(text.contains(row), "the error's row must be under the editor; rendered: {text}");
    assert!(
        text.contains("1 error(s)"),
        "the SDK's row is no line of the buffer; rendered: {text}"
    );

    h.get_by_label(row).click();
    // Three frames, not `run`: the click asks, the next frame jumps and focuses the editor, the
    // third draws it focused (a focused editor's cursor blink would keep `run` stepping).
    h.run_steps(3);
    let focused = h.ctx.memory(|m| m.focused()).expect("the editor holds the focus");
    let cursor = egui::TextEdit::load_state(&h.ctx, focused)
        .and_then(|state| state.cursor.char_range())
        .expect("the editor holds a cursor");
    let line_three = "pub fn build() {\n    let rungs = 1;\n".chars().count();
    assert_eq!(cursor.primary.index.0, line_three, "the cursor sits at the start of line 3");
    assert_eq!(h.state().editor.jump_to, None, "the jump is spent once it has landed");
}

/// **A Rhai check's error is a row of the same list** (u29): the server's row places it on its line, as a Rust
/// Build's rows do, with no file named (the script is the one text checked).
#[test]
fn a_rhai_check_error_is_a_row_of_the_same_list() {
    let source = "fn on_bar() {\n    let x = ;\n}\n";
    let row = SourceDiagnostic {
        file: None,
        line: Some(2),
        column: Some(13),
        severity: DiagnosticSeverity::Error,
        message: "Expecting an expression".to_string(),
        code: None,
    };
    let refused = CheckRefused {
        text: "Syntax error: Expecting an expression (line 2, position 13)".to_string(),
        diagnostics: vec![row],
    };
    let (_dir, h) = shell_over(StudioStrategySource::Rhai, source, Some(refused));
    let text = vike_ui_theme::harness::tree_text(&h);
    assert!(
        text.contains("line 2:13 · Expecting an expression"),
        "the check's row; rendered: {text}"
    );
}

/// **Apply rewrites the buffer through `source_edits`**, the edits of the names that moved before
/// the first SDK, and touches nothing else; the next Build is the verdict.
#[test]
fn apply_rewrites_the_moved_names_in_the_buffer() {
    use egui_kittest::kittest::Queryable as _;
    // Built from parts: the codemods rewrite the joined old spelling wherever they find it.
    let source = format!("use {}::{};\npub fn build() {{}}\n", "vike_model", "Bar");
    let diagnostics = "error[E0432]: unresolved import\n --> my.rs:1:5\n";
    let rows = vec![error_row("my.rs", 1, 5, "E0432", "unresolved import")];
    let (_dir, mut h) = failed_build_shell(&source, diagnostics, rows);
    h.get_by_label("Apply 1 rename(s)").click();
    h.run();
    assert_eq!(h.state().editor.source(), "use vike_marketdata::Bar;\npub fn build() {}\n");
}

/// **The list reads a Rhai buffer too** (`rhai_edits`), and a renamed PROPERTY is a hint on its
/// line, never an Apply: the script's own map field of that name would be rewritten with vike's.
#[test]
fn a_renamed_property_in_a_rhai_buffer_is_a_hint_on_its_line_and_nothing_is_applied() {
    // Built from parts: the scripted rename rewrites the whole old field spelling wherever it is.
    let source = format!("fn on_bar() {{\n    let t = bar.{};\n}}\n", concat!("t", "s"));
    let (_dir, h) = shell_over(StudioStrategySource::Rhai, &source, None);
    let text = vike_ui_theme::harness::tree_text(&h);
    assert!(text.contains("line 2: `"), "the hint names its line; rendered: {text}");
    assert!(text.contains("`timestamp`"), "...and the new name; rendered: {text}");
    assert!(!text.contains("rename(s)"), "a property is never applied; rendered: {text}");
    assert_eq!(h.state().editor.source(), source);
}

/// **A Build of a pin the server no longer builds answers the text MOVED in memory** (decision 0296's amendment
/// of 2026-12-10): nothing of THIS buffer is built, so no sha is recorded and Run stays blocked; the moved text is
/// an offer, and taking it puts it in the editor with the sha it was built as, the server's file untouched until
/// the author's Save (Run says so).
#[test]
fn a_moved_build_is_an_offer_the_author_takes() {
    use vike_backtesthub_client::proto::WireMigratedStrategyFile;
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.strategy_source = StudioStrategySource::Rust;
    *st.editor.source_mut() = "//! sdk = 3\n".to_string();
    opened(&mut st, "my/strat.rs");
    let moved = WireMigratedStrategyFile {
        text: "//! sdk = 5\n".to_string(),
        reached: vike_backtesthub_client::refusals::RefusalBacktesthubLegacy::carry("SDK 5"),
        diff: "@@ line 1 @@\n-//! sdk = 3\n+//! sdk = 5\n".to_string(),
        log: vec!["SDK 3 to 4: 0 edit(s)".to_string()],
        stopped: None,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    st.dispatch_rust_build(|_, _| rx);
    let sha = "e".repeat(64);
    tx.send(Ok((sha.clone(), Some(moved.clone())))).expect("the dispatch holds the receiver");
    st.poll();
    assert_eq!((st.rust_sha.as_deref(), st.build_last.as_ref()), (None, None), "not this buffer's");
    assert_eq!(st.editor.source(), "//! sdk = 3\n", "the buffer stays until the offer is taken");
    let offer = st.migrate_offer.clone().expect("an offer").expect("the moved text");
    assert_eq!((offer.moved, offer.sha), (moved, Some(sha.clone())));

    st.take_migrated();
    assert_eq!(st.editor.source(), "//! sdk = 5\n");
    assert_eq!(st.rust_sha, Some(sha), "built as the moved text");
    assert_eq!(st.migrate_offer, None, "taken once");
    assert_eq!(
        st.run_blocked_reason(),
        Some(RUST_RUN_NEEDS_THE_FILE),
        "the server's file is the old one"
    );
}
