//! The screens' error directory (`docs/decisions/0319-an-error-travels-as-its-catalog-id-and-typed-params-the-screen-renders-its-words.md`):
//! every catalog id of the workspace, its number, its template and its param names, so a screen puts an error into
//! words without linking the crate that raised it.
//!
//! The rows are GENERATED: `crates/vike-errors-table/src/generated/table.rs`, one `static ENTRIES` item `include!`d below,
//! rendered from every `vike_errors::error_enum!` table under `crates/` by `just xtask errors-table`
//! (`xtask/src/errors_table.rs`) and held to that render by `crates/vike-ops/tests/docs/errors_table_gate.rs`. Never
//! edit it by hand. Each catalog stays in its crate; only the screens link this one (the CLI, the desktop, the
//! tradehub client), so a new error rebuilds them and nothing below.
//!
//! [`shown`] is the one door a screen renders through; [`words`] puts one error into words. A venue's and an enum
//! value's code are worded by `vike_model`'s vocabularies (`vike_model::VOCABULARIES`), which [`words`] teaches this
//! process first, so a screen words a code no producer in its own process made.

use vike_errors::{ErrorCode, ErrorId, ParamValue, render_template_with};

/// One catalog id: its number, its word, its template (the declaration's literal, holes unfilled), its param
/// names, the declaring variant's fields in declaration order, and `carries`, the position of the param its
/// `error_enum!` `carries` marker names (a carrier: [`shown`] brackets the error that param carries).
#[derive(Debug)]
pub struct Entry {
    pub id: ErrorId,
    pub word: &'static str,
    pub template: &'static str,
    pub params: &'static [&'static str],
    pub carries: Option<usize>,
}

// `static ENTRIES`, every catalog id of the workspace sorted by number: the generated file, an ITEM so the
// test-surface gate's module walk follows this `include!` into it.
include!("generated/table.rs");

/// The row of `id`, if this build's table holds it.
#[must_use]
pub fn entry(id: ErrorId) -> Option<&'static Entry> {
    ENTRIES.binary_search_by_key(&id, |entry| entry.id).ok().map(|at| &ENTRIES[at])
}

/// The row of the id `word` (its number is the FNV-1a 64 of the word), if this build's table holds it.
#[must_use]
pub fn entry_of_word(word: &str) -> Option<&'static Entry> {
    entry(ErrorId(vike_utility::fnv::fnv1a64(word.as_bytes()))).filter(|entry| entry.word == word)
}

/// Teach this process the whole catalog (`vike_errors::teach_catalog`), so a wire's id that crossed as its NUMBER
/// (`vike_hub_protocol::catalog_id`) is read back as its word. A binary that links this table calls it once at its
/// start, before it reads a hub.
pub fn teach_catalog() {
    vike_errors::teach_catalog(|id| entry(id).map(|entry| entry.word));
}

/// What a screen shows for an error that reached it as its `error` (decision 0319's value), its record's id word and
/// its text: the table's words for `error` under its SPECIFIC id (`error [<id>]: <words>`) when this build's table
/// knows the id and renders it with its params ([`words`]), else the record's text under the record's id word,
/// `vike_utility::errors::render_refusal_or_text(id, text)`. The specific id (the owner's B2, 2026-12-11) is the
/// error's own, or, for a carrier, the innermost carried error's this table knows ([`Entry::carries`], the macro's
/// `shown_id()`); never a headline the record carries beside it (`order.venue_refused`).
#[must_use]
pub fn shown(error: Option<&ErrorCode>, id: Option<&str>, text: &str) -> String {
    error
        .and_then(|code| {
            Some(vike_utility::errors::render_refusal(shown_entry(code)?.word, words(code)?))
        })
        .unwrap_or_else(|| vike_utility::errors::render_refusal_or_text(id, text))
}

/// The row `code` is bracketed under: a carrier's carried error's, at any depth, while this table knows it, else its
/// own. `None` when the table does not know `code`'s own id.
fn shown_entry(code: &ErrorCode) -> Option<&'static Entry> {
    let row = entry(code.id)?;
    let carried = row.carries.and_then(|at| match code.params().get(at)? {
        ParamValue::Error(inner) => inner.get(),
        _ => None,
    });
    Some(carried.and_then(|inner| shown_entry(&inner)).unwrap_or(row))
}

/// `code` in words: its template filled from its params, a carried error's own words in its hole, a venue's and an
/// enum value's code in their vocabulary's words. `None` when this build's table does not know an id in it (a newer
/// producer's) or a hole has no value it can write (a code no vocabulary of this build holds).
#[must_use]
pub fn words(code: &ErrorCode) -> Option<String> {
    vike_model::teach_param_vocabularies();
    let entry = entry(code.id)?;
    render_template_with(entry.template, entry.params, code.params(), &|inner| words(&inner))
}

#[path = "lib_tests.rs"]
#[cfg(test)]
mod lib_tests;
