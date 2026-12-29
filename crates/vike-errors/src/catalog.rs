//! **The words of catalog ids this process can name by their NUMBER** ([`ErrorId`]): what a reader of a wire that
//! carries an id as its number (the owner's rule of 2026-12-02: our wires carry numbers; `vike_hub_protocol`'s
//! `catalog_id`) words it with. This crate links nothing, so it holds no catalog itself; two sources fill it:
//!
//! - the TABLE: the screens' directory (`vike-errors-table`), taught once by a process that links it
//!   ([`teach_catalog`], `vike_errors_table::teach_catalog`): every id of the build, authoritative;
//! - the LEARNED words: every id this process itself wrote as its number ([`learn_catalog_word`]), so a hub words the
//!   ids it sent and a process that never linked the table still reads back what it wrote. Bounded
//!   ([`LEARNED_CAP`]): past it nothing more is learned, and the earliest word of a number is kept.
//!
//! A number neither source holds is answered `None`, and the wire's reader keeps it as the number itself.
//!
//! A number is a pure function of its word (the FNV-1a 64 of the word), so the directory is a CACHE of that
//! function's inverse: adding an id anywhere moves no other id's number, and a process words a number the same way
//! whenever it knows it.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{OnceLock, PoisonError, RwLock};

use crate::{ErrorCode, ErrorId, HubKey};

/// The most words a process learns ([`learn_catalog_word`]): above the workspace's catalog (~3.7k ids), so a hub
/// learns every id it can send, and a bound on what a peer's words could make it hold.
pub const LEARNED_CAP: usize = 8192;

/// The table, once taught.
static TABLE: OnceLock<fn(ErrorId) -> Option<&'static str>> = OnceLock::new();

/// The learned words.
static LEARNED: RwLock<Option<HashMap<ErrorId, Box<str>>>> = RwLock::new(None);

/// Teach this process the whole catalog: `table` words every id of the build (`vike_errors_table::teach_catalog`).
/// The first table taught answers; a second call changes nothing.
pub fn teach_catalog(table: fn(ErrorId) -> Option<&'static str>) {
    let _ = TABLE.set(table);
}

/// Note that this process wrote `word` as its number `id` (the module doc): its first word for `id` is kept, and
/// nothing more is learned past [`LEARNED_CAP`].
pub fn learn_catalog_word(id: ErrorId, word: &str) {
    if catalog_word(id).is_some() {
        return;
    }
    let mut learned = LEARNED.write().unwrap_or_else(PoisonError::into_inner);
    let learned = learned.get_or_insert_with(HashMap::new);
    if learned.len() < LEARNED_CAP {
        learned.entry(id).or_insert_with(|| word.into());
    }
}

/// The word of the id numbered `id`: the taught table's, else a learned one; `None` when this process knows neither
/// (a newer build's id, a process that never linked the table and never wrote it).
#[must_use]
pub fn catalog_word(id: ErrorId) -> Option<Cow<'static, str>> {
    if let Some(word) = TABLE.get().and_then(|table| table(id)) {
        return Some(Cow::Borrowed(word));
    }
    let learned = LEARNED.read().unwrap_or_else(PoisonError::into_inner);
    learned.as_ref()?.get(&id).map(|word| Cow::Owned(word.to_string()))
}

/// The render a process that links `vike-errors-table` teaches ([`teach_words`]): a code as its words under the
/// catalog its [`HubKey`] picks.
static WORDS: OnceLock<fn(HubKey, &ErrorCode) -> String> = OnceLock::new();

/// The catalog this process serves ([`teach_served`]): its digest and its blob.
#[expect(clippy::type_complexity, reason = "the served catalog's digest and blob, named once here")]
static SERVED: OnceLock<fn() -> (u64, &'static [u8])> = OnceLock::new();

/// Teaches the kit the screens' render (`vike_errors_table::teach_catalog` calls it), so a code written in a display
/// scope (`crate::code_serde`) is written as its words. The first teaching stands.
pub fn teach_words(words: fn(HubKey, &ErrorCode) -> String) {
    let _ = WORDS.set(words);
}

/// `code`'s words under `key`'s catalog, or `None` in a process never taught a render ([`teach_words`]).
#[must_use]
pub fn taught_words(key: HubKey, code: &ErrorCode) -> Option<String> {
    WORDS.get().map(|words| words(key, code))
}

/// Teaches the kit the catalog this process serves (`vike_errors_table::teach_catalog` calls it): built once, on its
/// first read. The first teaching stands.
pub fn teach_served(served: fn() -> (u64, &'static [u8])) {
    let _ = SERVED.set(served);
}

/// The digest and the blob of the catalog this process serves (a hub's `Welcome` and its catalog verb), or `None` in
/// a process never taught one ([`teach_served`]).
#[must_use]
pub fn served_catalog() -> Option<(u64, &'static [u8])> {
    SERVED.get().map(|served| served())
}
