//! The editor buffer's revision (`crate::panes::editor::StudioEditorPane::revision`): every write moves it, a
//! value kept by it is the buffer's at every revision (each checked against the per-frame call it replaced),
//! and a frame builds a workspace snapshot only once a persisted field moved.

use super::super::*;
use super::support::{seeded_store, state_new};
use crate::panes::param_scan::fixed_constants;
use crate::panes::sdk_source::strategy_pin;
use vike_model::host_build::source_edits::{
    SourceEdits, builtin_renames, builtin_rhai_renames, rhai_edits, source_edits,
};

/// Every programmatic write of the buffer moves its revision, a write of the same text too.
#[test]
fn every_write_of_the_buffer_moves_its_revision() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    let mut seen = vec![st.editor.revision()];
    let mut moved = |st: &StudioState, what: &str| {
        let revision = st.editor.revision();
        assert!(!seen.contains(&revision), "{what} did not move the revision");
        seen.push(revision);
    };
    st.write_template("const A = 1;\nfn on_bar(s) {}\n");
    moved(&st, "a template");
    st.make_constants_params();
    moved(&st, "Make them parameters");
    let same = st.editor.source().to_string();
    *st.editor.source_mut() = same;
    moved(&st, "a write of the same text");
    st.switch_source(StudioStrategySource::Rust);
    moved(&st, "a switch to the Rust buffer");
    st.write_open("trend/x.rhai", "fn on_bar(s) {}\n".to_string());
    moved(&st, "an Open");
    // A fresh pane put in its place (the headless fixtures do) repeats no revision a value was kept by.
    st.editor = StudioEditorPane::default();
    moved(&st, "a pane put in its place");
}

/// The rename fixes, the fixed constants and the SDK pin, read through their caches, equal the per-frame call
/// they replaced at every revision, a text written back after another included.
#[test]
fn a_value_kept_by_revision_is_the_buffers_at_every_revision() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    // A property an older SDK named otherwise (a hint, built from parts as `RENAMED_FIELDS` is), constants, a pin.
    let old_field =
        format!("const FAST = 5;\nfn on_bar(s) {{ let t = bar.{}; }}\n", concat!("t", "s"));
    let pinned =
        "//! ```toml\n//! [strategy]\n//! sdk = 3\n//! ```\nconst B = 2.5;\npub fn build() {}\n";
    for text in [old_field.as_str(), pinned, "const A = 1;\n", old_field.as_str()] {
        *st.editor.source_mut() = text.to_string();
        st.strategy_source = StudioStrategySource::Rhai;
        // Twice: the first read derives, the second is the cache's.
        for _ in 0..2 {
            let fixes = rhai_edits(text, &builtin_rhai_renames(), &|_| true);
            assert_eq!(st.rename_fixes(false), fixes, "{text}");
            assert_eq!(st.buffer_constants(), fixed_constants(text), "{text}");
            assert_eq!(st.strategy_sdk_pin(), None, "a Rhai buffer pins nothing");
        }
        st.strategy_source = StudioStrategySource::Rust;
        for _ in 0..2 {
            assert_eq!(st.rename_fixes(true), source_edits(text, &builtin_renames()), "{text}");
            assert_eq!(st.rename_fixes(false), SourceEdits::default());
            assert_eq!(st.strategy_sdk_pin(), strategy_pin(text), "{text}");
        }
    }
    assert_eq!(strategy_pin(pinned), Some(3), "the control: the pinned text pins");
}

/// `workspace_moved` is the snapshot compare a frame made before, borrowed: over an edit of every persisted field
/// it says "moved" exactly when a snapshot built now differs from the saver's newest, and a buffer write (the same
/// text included) moves it by the revision alone.
#[test]
fn a_frame_builds_a_snapshot_only_when_a_persisted_field_moved() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    // A writer that writes nothing: the frames below never reach a file.
    st.workspace_saver = StudioWorkspaceSaver::new(st.workspace_snapshot(), |_| Ok(()));
    // A frame: the old compare is the oracle, then the snapshot is handed over as `maybe_persist_workspace` does.
    let frame = |st: &mut StudioState, what: &str| {
        let built = st.workspace_snapshot() != *st.workspace_saver.seen();
        let moved = st.workspace_moved();
        if st.editor.revision() == st.workspace_revision {
            assert_eq!(moved, built, "{what}");
        } else {
            assert!(moved, "{what}: a buffer write is a move");
        }
        let current = moved.then(|| st.workspace_snapshot());
        if current.is_some() {
            st.workspace_revision = st.editor.revision();
        }
        st.workspace_saver.tick(current, std::time::Instant::now());
        assert!(!st.workspace_moved(), "{what}: the next frame finds nothing moved");
        moved
    };
    assert!(!frame(&mut st, "nothing"), "a fresh state moved nothing");
    st.right_tab = StudioTab::Data;
    assert!(frame(&mut st, "the tab"));
    st.editor_collapsed = !st.editor_collapsed;
    assert!(frame(&mut st, "the editor's collapse"));
    st.tools_collapsed = !st.tools_collapsed;
    assert!(frame(&mut st, "the tools' collapse"));
    st.template_index = 2;
    assert!(frame(&mut st, "the template"));
    st.strategy_source = StudioStrategySource::File;
    assert!(frame(&mut st, "the source"));
    st.picked_file = "trend/a.rs".to_string();
    assert!(frame(&mut st, "the picked file"));
    st.file_params.push(("fast".to_string(), "5".to_string()));
    assert!(frame(&mut st, "a file param"));
    st.rust_file = "trend/b.rs".to_string();
    assert!(frame(&mut st, "the Rust file"));
    st.editor_width += 10.0;
    assert!(frame(&mut st, "the editor's width"));
    let row = |name: &str| StudioParamRow { name: name.to_string(), ..StudioParamRow::default() };
    st.grid.push(row("fast"));
    assert!(frame(&mut st, "a row on screen"));
    st.param_grids.insert("trend/c.rs".to_string(), vec![row("slow")]);
    assert!(frame(&mut st, "a put-away strategy's rows"));
    st.param_grids.get_mut("trend/c.rs").expect("just put away")[0].value = "9".to_string();
    assert!(frame(&mut st, "a put-away row's value"));
    st.grid_key = "trend/c.rs".to_string();
    assert!(frame(&mut st, "the rows on screen under a put-away strategy's key"));
    st.conditions.costs.push(row("commission"));
    assert!(frame(&mut st, "a cost row"));
    st.buffer_is_rust = !st.buffer_is_rust;
    assert!(frame(&mut st, "the buffer's language"));
    *st.editor.source_mut() = "fn on_bar(s) {}\n".to_string();
    assert!(frame(&mut st, "a buffer edit"));
    let same = st.editor.source().to_string();
    *st.editor.source_mut() = same;
    assert!(frame(&mut st, "a write of the same text"));
    assert!(!frame(&mut st, "nothing again"));
}
