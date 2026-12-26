//! The three symbol-set verbs: the users' named symbol lists (the desktop's DataSets), held in this project's settings
//! database (`vike_secrets::symbol_set`, the owner's ruling of 2026-11-12). `SymbolSets` reads the shared lists and the
//! asking person's own (Observe); `SetSymbolSet` and `DeleteSymbolSet` change ONE of that person's rows by name
//! (Control). Names are per user, so a save never touches another person's list; it is refused only where a name is
//! still one list for everyone (`RefusalDatahub::SymbolSetNameTakenWhileMirrored`: the `vike.db` mirror runs), and a
//! delete of a shared list is refused (`SymbolSetShared`). Every answer is the whole list after the act, so a client
//! adopts the reply and never guesses what the server holds. They dial nothing and touch no store but that one table.
//!
//! A list from the wire is remote text, bounded here before it reaches the store (its name, its symbols, each word's
//! length, no control character and no symbol a stored series could not be named by: [`hostile_word`]); one person's
//! lists are bounded in number and in symbols by the writer, inside its transaction
//! (`vike_secrets::symbol_set::SYMBOL_SETS_PER_USER_MAX`), each refusal typed. A delete of a name the person holds no
//! list of removes nothing and leaves no activity record ([`removes_nothing`], read by the connection loop).

use vike_data::datasets::SymbolSet;
use vike_datahub_client::proto::{Request, Response};
use vike_datahub_client::refusals::RefusalDatahub;
use vike_secrets::CredentialStore;
use vike_secrets::symbol_set::{
    SYMBOL_SET_SYMBOLS_PER_USER_MAX, SYMBOL_SETS_PER_USER_MAX, SymbolSetRow, SymbolSetSaved,
    delete_symbol_set_row, read_symbol_set_rows, write_symbol_set_row,
};

use super::series_key::refuse_a_symbol;

/// The answer of a datahub mounted with no settings store: a test's server.
const NO_STORE: &str =
    "this datahub was started with no settings store, so it holds no symbol lists";

/// The longest name a list may carry, in bytes.
pub(crate) const SYMBOL_SET_MAX_NAME: usize = 128;
/// The most symbols one list may hold.
pub(crate) const SYMBOL_SET_MAX_SYMBOLS: usize = 2_000;
/// The longest symbol, provider, interval or benchmark word, in bytes.
pub(crate) const SYMBOL_SET_MAX_WORD: usize = 64;

/// Why a list from the wire is refused before it reaches the store, or `None`. Remote text, so its size is bounded
/// here, at the trust boundary.
fn refusal(set: &SymbolSet) -> Option<String> {
    let name = set.name.trim();
    if name.is_empty() || name.len() > SYMBOL_SET_MAX_NAME {
        return Some(format!("a symbol list needs a name of 1 to {SYMBOL_SET_MAX_NAME} bytes"));
    }
    if set.symbols.len() > SYMBOL_SET_MAX_SYMBOLS {
        return Some(format!("a symbol list holds at most {SYMBOL_SET_MAX_SYMBOLS} symbols"));
    }
    let mut words = set.symbols.iter().chain([&set.provider, &set.interval, &set.benchmark]);
    if let Some(long) = words.find(|w| w.len() > SYMBOL_SET_MAX_WORD) {
        return Some(format!("`{long:.32}…` is longer than {SYMBOL_SET_MAX_WORD} bytes"));
    }
    None
}

/// The first word of `set` the store is not to keep: one holding a control character (JSON writes each as six bytes),
/// or a symbol no stored series could be named by (`super::series_key`'s `refuse_a_symbol`, the rule every read of a
/// series is judged by). Asked after [`refusal`], so the word it names is short.
fn hostile_word(set: &SymbolSet) -> Option<&String> {
    std::iter::once(&set.name)
        .chain(&set.symbols)
        .chain([&set.provider, &set.interval, &set.benchmark])
        .find(|w| w.chars().any(char::is_control))
        .or_else(|| set.symbols.iter().find(|s| refuse_a_symbol(s).is_err()))
}

/// Every list `user_id` sees, as the reply.
fn lists(dir: &std::path::Path, user_id: &str) -> Response {
    match read_symbol_set_rows(dir, user_id) {
        Ok(rows) => Response::SymbolSets(
            rows.into_iter()
                .map(|r| SymbolSet {
                    name: r.name,
                    symbols: r.symbols,
                    provider: r.provider,
                    interval: r.interval,
                    benchmark: r.benchmark,
                    user: r.user,
                })
                .collect(),
        ),
        Err(e) => Response::Error(format!("the symbol lists could not be read: {e}")),
    }
}

/// The settings directory of `store`; `None` is answered with [`NO_STORE`].
fn settings_dir(store: Option<&CredentialStore>) -> Option<std::path::PathBuf> {
    store.and_then(CredentialStore::location).map(|l| l.settings_dir().to_path_buf())
}

fn no_store() -> Response {
    Response::Error(NO_STORE.to_string())
}

/// `Request::SymbolSets`: the shared lists and `user_id`'s own.
pub(super) fn symbol_sets_verb(store: Option<&CredentialStore>, user_id: &str) -> Response {
    settings_dir(store).map_or_else(no_store, |dir| lists(&dir, user_id))
}

/// `Request::SetSymbolSet`: one of `user_id`'s rows replaced or added by name, then every list they see.
pub(super) fn set_symbol_set_verb(
    store: Option<&CredentialStore>,
    user_id: &str,
    set: &SymbolSet,
) -> Response {
    let Some(dir) = settings_dir(store) else { return no_store() };
    if let Some(why) = refusal(set) {
        return Response::Error(format!("the symbol list was not saved: {why}"));
    }
    if let Some(word) = hostile_word(set) {
        let word = word.clone();
        return Response::Refused(RefusalDatahub::SymbolSetWordRefused { word }.into());
    }
    let row = SymbolSetRow {
        name: set.name.trim().to_string(),
        symbols: set.symbols.clone(),
        provider: set.provider.clone(),
        interval: set.interval.clone(),
        benchmark: set.benchmark.clone(),
        user: set.user,
        user_id: user_id.to_string(),
    };
    let refused = match write_symbol_set_row(&dir, &row) {
        Ok(SymbolSetSaved::Written) => return lists(&dir, user_id),
        Ok(SymbolSetSaved::NameTaken) => {
            RefusalDatahub::SymbolSetNameTakenWhileMirrored { name: row.name }
        }
        Ok(SymbolSetSaved::ListsFull) => {
            RefusalDatahub::SymbolSetListsFull { cap: SYMBOL_SETS_PER_USER_MAX }
        }
        Ok(SymbolSetSaved::SymbolsFull { total }) => {
            RefusalDatahub::SymbolSetSymbolsFull { total, cap: SYMBOL_SET_SYMBOLS_PER_USER_MAX }
        }
        Err(e) => return Response::Error(format!("the symbol list was not saved: {e}")),
    };
    Response::Refused(refused.into())
}

/// `Request::DeleteSymbolSet`: one of `user_id`'s rows removed by name (a name no list has removes nothing), then every
/// list they see. A shared list's name is refused in words: it is not theirs to remove.
pub(super) fn delete_symbol_set_verb(
    store: Option<&CredentialStore>,
    user_id: &str,
    name: &str,
) -> Response {
    let Some(dir) = settings_dir(store) else { return no_store() };
    match delete_symbol_set_row(&dir, user_id, name) {
        Ok(false)
            if read_symbol_set_rows(&dir, user_id)
                .is_ok_and(|rows| rows.iter().any(|r| r.name == name)) =>
        {
            Response::Refused(RefusalDatahub::SymbolSetShared { name: name.to_string() }.into())
        }
        Ok(_) => lists(&dir, user_id),
        Err(e) => Response::Error(format!("the symbol list was not removed: {e}")),
    }
}

/// Whether `request` is a `DeleteSymbolSet` of a name `user_id` holds no list of, read before it runs: it removes
/// nothing, so the connection loop records no activity for it, and a loop of them cannot grow the bounded activity
/// journal. A store that is absent or will not read answers `false` (the delete is recorded as any other).
pub(super) fn removes_nothing(
    store: Option<&CredentialStore>,
    user_id: &str,
    request: &Request,
) -> bool {
    let Request::DeleteSymbolSet { name } = request else { return false };
    let Some(dir) = settings_dir(store) else { return false };
    read_symbol_set_rows(&dir, user_id)
        .is_ok_and(|rows| !rows.iter().any(|r| r.user_id == user_id && r.name == *name))
}

#[path = "symbol_sets_tests.rs"]
#[cfg(test)]
mod symbol_sets_tests;
