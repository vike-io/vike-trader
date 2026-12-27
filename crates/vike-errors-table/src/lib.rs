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
//!
//! The refusal frame's renders sit BESIDE those keyless ones (its PR 1a; PR 1b converts the calls and deletes the
//! keyless ones): [`words_of`] and [`shown_of`] render under the catalog a [`HubKey`] picks and never return "" (a
//! code no table fits renders raw), [`entry_of`] is the keyed row, [`display`] is the display edges' one helper, and
//! [`teach_catalog`] also teaches the kit the render and the catalog this process SERVES (`served.rs`: its blob and
//! digest, a hub's `Welcome` and its catalog verb). [`retired`] reads the generated `RETIRED_IDS`.

use vike_errors::{
    CodeView, ErrorCode, ErrorId, HubKey, ParamValue, render_template, render_template_with,
};

pub mod display;
mod served;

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
    vike_errors::teach_words(words_of);
    vike_errors::teach_served(served::served);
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

/// Whether `id` is declared `#[retired]` (still rendered, built by no new code): the generated `RETIRED_IDS`.
#[must_use]
pub fn retired(id: ErrorId) -> bool {
    RETIRED_IDS.binary_search(&id).is_ok()
}

/// The row of `id` in the catalog `key` picks.
///
/// shortcut: every key reads this build's own table until PR 1b's per-hub store of fetched catalogs; a code of a hub
/// at another build renders from this build's row, or raw when its param count does not fit ([`words_of`]).
#[must_use]
pub fn entry_of(key: HubKey, id: ErrorId) -> Option<&'static Entry> {
    let _ = key;
    entry(id)
}

/// `error` in words, under the catalog `key` picks ([`entry_of`]); never "". A code whose row is missing, or whose
/// param count does not fit its row (a section that moved on), renders RAW: `error [<word or #number>] name=value, ..`.
#[must_use]
pub fn words_of(key: HubKey, error: &impl CodeView) -> String {
    vike_model::teach_param_vocabularies();
    let code = error.code();
    filled(key, &code).unwrap_or_else(|| raw(key, &code))
}

/// `error` as a person reads it, `error [<shown id>]: <words>` ([`words_of`]), a carrier bracketing the id it carries
/// ([`shown`]'s rule); a code no row fits is its raw form alone.
#[must_use]
pub fn shown_of(key: HubKey, error: &impl CodeView) -> String {
    vike_model::teach_param_vocabularies();
    let code = error.code();
    match (shown_entry(&code), filled(key, &code)) {
        (Some(row), Some(words)) => vike_utility::errors::render_refusal(row.word, words),
        _ => raw(key, &code),
    }
}

/// `code` filled into its row's template, `None` when no row fits it.
fn filled(key: HubKey, code: &ErrorCode) -> Option<String> {
    let row = entry_of(key, code.id)?;
    if row.params.len() != code.params().len() {
        return None;
    }
    render_template_with(row.template, row.params, code.params(), &|inner| {
        Some(words_of(key, &inner))
    })
}

/// `code` with no template: its word (or `#` and its number in hex) and each param as `name=value`, a name its row
/// gives or its place.
fn raw(key: HubKey, code: &ErrorCode) -> String {
    let row = entry_of(key, code.id);
    let word = row
        .map(|row| row.word.to_string())
        .or_else(|| vike_errors::catalog_word(code.id).map(String::from));
    let mut out = format!("error [{}]", word.unwrap_or_else(|| format!("#{:016x}", code.id.0)));
    for (at, param) in code.params().iter().enumerate() {
        let name = row
            .and_then(|row| row.params.get(at))
            .map_or_else(|| format!("p{at}"), |name| (*name).to_string());
        let value = match param {
            ParamValue::Error(inner) => {
                inner.get().map_or_else(|| String::from("?"), |inner| words_of(key, &inner))
            }
            _ => render_template("{v}", &["v"], &[*param]).unwrap_or_else(|| format!("{param:?}")),
        };
        out.push_str(if at == 0 { " " } else { ", " });
        out.push_str(&name);
        out.push('=');
        out.push_str(&value);
    }
    out
}

#[path = "lib_tests.rs"]
#[cfg(test)]
mod lib_tests;
