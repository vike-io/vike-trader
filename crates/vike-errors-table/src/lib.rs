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
//! **Every render names its hub** (the refusal frame's spec, §4.2): [`shown_of`] is the one door a screen renders
//! through and [`words_of`] puts one error into words, each under the catalog the [`HubKey`] of the connection that
//! carried the code picks ([`HubKey::LOCAL`] for a code this process built or holds); neither ever returns "", a code
//! no row fits renders RAW (`error [<word or #number>] name=value, ..`). [`entry_of`] is the keyed row. A venue's and
//! an enum value's code are worded by `vike_model`'s vocabularies (`vike_model::VOCABULARIES`), which each render
//! teaches this process first, so a screen words a code no producer in its own process made.
//!
//! [`display`] is the display edges' one helper, and [`teach_catalog`] also teaches the kit the render and the catalog
//! this process SERVES (`served.rs`: its blob and digest, a hub's `Welcome` and its catalog verb). [`retired`] reads
//! the generated `RETIRED_IDS`.
//!
//! **The refusal frame's columns** (its spec, R6): three more generated columns, written sparse after the rows:
//! `UNFRAMED_IDS` ([`framing`]), `FOREIGN_POSITIONS` ([`foreign_positions`]) and `FLOAT_POSITIONS`
//! ([`float_positions`]). The run-time check that reads them is `src/test_support.rs`'s, behind the `test-support`
//! feature: a test's assertion over a hub's samples (`tests/nested_foreign.rs`), which no writer can call.

use vike_errors::{
    CodeView, ErrorCode, ErrorId, HubKey, ParamValue, render_template, render_template_with,
};

pub mod display;
mod served;
/// The run-time check of a frame's params (`test-support` only: test code).
#[cfg(feature = "test-support")]
pub mod test_support;

/// One catalog id: its number, its word, its template (the declaration's literal, holes unfilled), its param
/// names, the declaring variant's fields in declaration order, and `carries`, the position of the param its
/// `error_enum!` `carries` marker names (a carrier: [`shown_of`] brackets the error that param carries).
#[derive(Debug)]
pub struct Entry {
    pub id: ErrorId,
    pub word: &'static str,
    pub template: &'static str,
    pub params: &'static [&'static str],
    pub carries: Option<usize>,
}

/// How a hub's frame reads the catalog an id is declared in: the generated `framed` column ([`framing`]), which
/// `xtask/src/errors_table_unframed.rs`'s `UNFRAMED` rows decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Its codes may ride a frame, a pipe or the journal: every param is typed, or `Text` at a `Foreign` position.
    Framed,
    /// Its codes never do (a CLI's own catalog, a display edge, a start-only refusal).
    Unframed,
    /// A bridge's: its codes ride nested in ours, and the bridge errors plan types its params.
    Bridge,
}

// `static ENTRIES`, every catalog id of the workspace sorted by number: the generated file, an ITEM so the
// test-surface gate's module walk follows this `include!` into it.
include!("generated/table.rs");

/// The row of `id`, if this build's table holds it: what [`entry_of`] reads for every key until a hub fetches an
/// upstream's catalog.
fn entry(id: ErrorId) -> Option<&'static Entry> {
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

/// The row `code` is bracketed under in `key`'s catalog: a carrier's carried error's, at any depth, while the catalog
/// knows it, else its own; never a headline a record carries beside it (`order.venue_refused`), the owner's B2 of
/// 2026-12-11 ([`Entry::carries`], the macro's `shown_id()`). `None` when the catalog does not know `code`'s own id.
fn shown_entry(key: HubKey, code: &ErrorCode) -> Option<&'static Entry> {
    let row = entry_of(key, code.id)?;
    let carried = row.carries.and_then(|at| match code.params().get(at)? {
        ParamValue::Error(inner) => inner.get(),
        _ => None,
    });
    Some(carried.and_then(|inner| shown_entry(key, &inner)).unwrap_or(row))
}

/// Whether `id` is declared `#[retired]` (still rendered, built by no new code): the generated `RETIRED_IDS`.
#[must_use]
pub fn retired(id: ErrorId) -> bool {
    RETIRED_IDS.binary_search(&id).is_ok()
}

/// How a hub's frame reads `id`'s catalog (the generated `UNFRAMED_IDS`); an id this build's table does not hold
/// reads as framed.
#[must_use]
pub fn framing(id: ErrorId) -> Framing {
    match UNFRAMED_IDS.binary_search_by_key(&id, |row| row.0) {
        Ok(at) if UNFRAMED_IDS[at].1 => Framing::Bridge,
        Ok(_) => Framing::Unframed,
        Err(_) => Framing::Framed,
    }
}

/// `id`'s bits in a generated positions column, bit `n` for its `n`th param.
fn positions(column: &[(ErrorId, u8)], id: ErrorId) -> u8 {
    column.binary_search_by_key(&id, |row| row.0).map_or(0, |at| column[at].1)
}

/// The params of `id` whose field is a `vike_errors::Foreign`, a `ListForeign` or a `Result<Venue, Foreign>`: bit
/// `n` for its `n`th param (the generated `FOREIGN_POSITIONS`).
#[must_use]
pub fn foreign_positions(id: ErrorId) -> u8 {
    positions(FOREIGN_POSITIONS, id)
}

/// The params of `id` whose field is a float: bit `n` for its `n`th param (the generated `FLOAT_POSITIONS`).
#[must_use]
pub fn float_positions(id: ErrorId) -> u8 {
    positions(FLOAT_POSITIONS, id)
}

/// The row of `id` in the catalog `key` picks.
///
/// shortcut: every key reads this build's own table, since no hub fetches an upstream's catalog yet; the per-hub store
/// of fetched catalogs lands with the first hub PR that fetches one. Until then a code of a hub at another build renders
/// from this build's row, or raw when its param count does not fit ([`words_of`]).
#[must_use]
pub fn entry_of(key: HubKey, id: ErrorId) -> Option<&'static Entry> {
    let _ = key;
    entry(id)
}

/// `error` in words, under the catalog `key` picks ([`entry_of`]): its template filled from its params, a carried
/// error's own words in its hole, a venue's and an enum value's code in their vocabulary's words; never "". A code
/// whose row is missing (a newer producer's), whose param count does not fit its row (a section that moved on) or a
/// hole of which has no value it can write (a code no vocabulary of this build holds) renders RAW:
/// `error [<word or #number>] name=value, ..`.
#[must_use]
pub fn words_of(key: HubKey, error: &impl CodeView) -> String {
    vike_model::teach_param_vocabularies();
    let code = error.code();
    filled(key, &code).unwrap_or_else(|| raw(key, &code))
}

/// `error` as a person reads it, `error [<shown id>]: <words>` ([`words_of`]) under its SPECIFIC id: its own, or a
/// carrier's innermost carried error's (`shown_entry`); a code no row fits is its raw form alone.
#[must_use]
pub fn shown_of(key: HubKey, error: &impl CodeView) -> String {
    vike_model::teach_param_vocabularies();
    let code = error.code();
    match (shown_entry(key, &code), filled(key, &code)) {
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
