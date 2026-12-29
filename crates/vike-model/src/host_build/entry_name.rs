//! A strategy file's ENTRY NAME (the owner's word of 2026-12-27: a file's functions are named by the engine
//! that calls them), as text EDITS on a user strategy file, and the one answer the builder refuses an
//! unmigrated file by.
//!
//! Until that day a file exported `pub fn rule(params)` (the order language) or `pub fn build<B>(params)` (a
//! `vike_model::Strategy`). Both are `events` now, the word of `[run] engine = "events"`, beside the optional
//! `vector`: `pub fn events(` is the order language's entry and `pub fn events<` a `Strategy`'s, so the two forms
//! still read apart. The name is the BUILDER's (it renders the call, `crates/vike-strategy-builder/src/render.rs`'s
//! `render_lib_rs`), no SDK's, so no SDK step's rename table can carry it (`super::source_edits`): it is a rule
//! of its own, which `vike-trader strategy migrate` applies to a file whatever SDK it pins.
//!
//! What is EDITED: a line that STARTS, at column 0, with `pub fn rule(` or `pub fn build<` (the builder's own
//! reading of an entry) has that name replaced by `events`. Nothing else is: an indented method of either
//! name, a `rule` or `build` of another shape (`pub fn build(`, a call, `build.rs`, `vike_tactics::Rule`,
//! `guest::build_entry`), a word in a comment or a string, and every line of a file that already exports
//! `events`, whose `rule` or `build` is then a function of its own.
//!
//! shortcut: the entry's DECLARATION alone is renamed, a call of it from the file's own tests is not (no shipped
//! file has one); the build after the edit names such a call, and a second rule is the upgrade if files do.
//!
//! ⚠ A text walk is not a compiler (`super::source_edits`'s module doc): every caller builds the result
//! before it keeps it. A migrated file exports `events`, so a second pass finds nothing.
//!
//! Pure: no file, no environment and no clock.

use super::moved_name;
use super::source_edits::{SourceEdit, SourceEdits};

/// The name of a strategy file's entry: `pub fn events(` (the order language) or `pub fn events<` (a
/// `vike_model::Strategy`).
pub const ENTRY_NAME: &str = "events";

/// Every edit's one line.
const EDIT_WORDS: &str =
    "a strategy file's entry is `pub fn events` (it was `rule`, or `build` for a `Strategy`)";

/// The old declarations, each as the text a line starts with and the old name in it.
const OLD_ENTRIES: [(&str, &str); 2] = [("pub fn rule(", "rule"), ("pub fn build<", "build")];

/// The edits that rename `source`'s entry to [`ENTRY_NAME`] (the module doc), sorted; none for a file that
/// exports `events` already, or neither old entry.
pub fn entry_edits(source: &str) -> SourceEdits {
    let (_, spans) = moved_name::lex(source);
    // A column-0 `pub` that is CODE: the lexer drops comments and folds a string into one token.
    let starts: Vec<usize> = spans
        .iter()
        .map(|span| span.start)
        .filter(|&at| {
            source[at..].starts_with("pub fn ") && (at == 0 || source.as_bytes()[at - 1] == b'\n')
        })
        .collect();
    let migrated = starts.iter().any(|&at| {
        let after = source[at + "pub fn ".len()..].strip_prefix(ENTRY_NAME);
        after.is_some_and(|rest| rest.starts_with(['(', '<']))
    });
    if migrated {
        return SourceEdits::default();
    }
    let edits = starts
        .iter()
        .filter_map(|&at| {
            let (_, old) = OLD_ENTRIES.iter().find(|(line, _)| source[at..].starts_with(*line))?;
            let name = at + "pub fn ".len();
            Some(SourceEdit {
                at: name..name + old.len(),
                new: ENTRY_NAME.to_string(),
                hint: EDIT_WORDS.to_string(),
            })
        })
        .collect();
    SourceEdits { edits, hints: Vec::new() }
}

/// The old entry name `source` still declares (`rule` or `build`), when [`entry_edits`] would rename it: what the
/// strategy builder refuses a file by, so the refusal and the migration are one reading.
pub fn old_entry_name(source: &str) -> Option<&'static str> {
    let at = entry_edits(source).edits.first()?.at.clone();
    OLD_ENTRIES.iter().map(|&(_, old)| old).find(|old| source[at.clone()] == **old)
}
