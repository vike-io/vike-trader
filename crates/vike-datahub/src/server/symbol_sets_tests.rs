//! The symbol-list verbs judged per person (row 3.8): the install's lists (`LOCAL_USER_ID`) are shared, a site user's
//! are theirs alone, names are per user, and a delete of a shared list is refused with its id. The `vike.db` mirror
//! is off (since 2026-12-11), so two persons may hold one name on a split store, a `vike.db` beside it or not. A
//! person's lists are bounded in number and in symbols, and a hostile word is refused by id.

use vike_data::datasets::SymbolSet;
use vike_datahub_client::proto::{Request, Response};
use vike_paths::state_path::LOCAL_USER_ID;
use vike_secrets::symbol_set::{SYMBOL_SET_SYMBOLS_PER_USER_MAX, SYMBOL_SETS_PER_USER_MAX};
use vike_secrets::{CredentialScope, CredentialStore, StoreLocation};

use super::{
    SYMBOL_SET_MAX_SYMBOLS, delete_symbol_set_verb, removes_nothing, set_symbol_set_verb,
    symbol_sets_verb,
};

/// A store born split: no `vike.db` beside it.
fn planted() -> (tempfile::TempDir, CredentialStore) {
    let dir = tempfile::tempdir().expect("temp");
    vike_secrets::create_store(Some(dir.path().to_str().expect("utf-8"))).expect("an empty store");
    let handle = CredentialStore::open(Some(StoreLocation::new(dir.path())), CredentialScope::Full);
    (dir, handle)
}

fn list(name: &str, symbol: &str) -> SymbolSet {
    SymbolSet {
        name: name.into(),
        symbols: vec![symbol.into()],
        provider: "Auto".into(),
        interval: "1h".into(),
        benchmark: String::new(),
        user: true,
    }
}

/// Each list's name and first symbol.
fn seen(reply: Response) -> Vec<(String, String)> {
    match reply {
        Response::SymbolSets(sets) => {
            sets.into_iter().map(|s| (s.name, s.symbols[0].clone())).collect()
        }
        other => panic!("not the lists: {other:?}"),
    }
}

/// The refusal frame's id.
fn refused(reply: Response) -> String {
    match reply {
        Response::Refused(refusal) => refusal.id,
        other => panic!("not refused: {other:?}"),
    }
}

fn pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    rows.iter().map(|(n, s)| ((*n).to_string(), (*s).to_string())).collect()
}

#[test]
fn with_no_mirror_two_persons_hold_one_name_and_each_changes_only_their_own() {
    let (_dir, handle) = planted();
    let store = Some(&handle);
    assert_eq!(
        seen(set_symbol_set_verb(store, LOCAL_USER_ID, &list("Majors", "BTCUSDT"))),
        pairs(&[("Majors", "BTCUSDT")])
    );
    assert_eq!(
        seen(set_symbol_set_verb(store, "user-a", &list("Majors", "SOLUSDT"))),
        pairs(&[("Majors", "SOLUSDT")]),
        "A's own hides the shared list of its name"
    );
    assert_eq!(
        seen(set_symbol_set_verb(store, "user-b", &list("B alts", "AVAXUSDT"))),
        pairs(&[("Majors", "BTCUSDT"), ("B alts", "AVAXUSDT")]),
        "B sees the shared list and B's own, never A's"
    );
    assert_eq!(seen(symbol_sets_verb(store, LOCAL_USER_ID)), pairs(&[("Majors", "BTCUSDT")]));
}

#[test]
fn a_shared_list_is_never_removed_by_a_site_user() {
    let (_dir, handle) = planted();
    let store = Some(&handle);
    set_symbol_set_verb(store, LOCAL_USER_ID, &list("Majors", "BTCUSDT"));
    set_symbol_set_verb(store, "user-a", &list("Majors", "SOLUSDT"));
    assert_eq!(
        seen(delete_symbol_set_verb(store, "user-a", "Majors")),
        pairs(&[("Majors", "BTCUSDT")]),
        "A's own goes, the shared one shows again"
    );
    assert_eq!(
        refused(delete_symbol_set_verb(store, "user-a", "Majors")),
        "datahub.symbol_set.shared"
    );
    assert_eq!(
        seen(delete_symbol_set_verb(store, "user-a", "B alts")),
        pairs(&[("Majors", "BTCUSDT")]),
        "a name A holds no list of removes nothing"
    );
    assert_eq!(seen(symbol_sets_verb(store, "user-b")), pairs(&[("Majors", "BTCUSDT")]));
}

#[test]
fn with_the_mirror_off_a_vike_db_beside_the_split_store_refuses_no_name_and_is_never_written() {
    let (dir, handle) = planted();
    // `vike.db` beside the split store, as a box split from one keeps it: no write is repeated there any more.
    let legacy = vike_secrets::legacy_db_path_in(dir.path());
    std::fs::copy(vike_secrets::split_db_path_in(dir.path()), &legacy).expect("vike.db beside it");
    let before = std::fs::read(&legacy).expect("vike.db");
    let store = Some(&handle);
    seen(set_symbol_set_verb(store, LOCAL_USER_ID, &list("Majors", "BTCUSDT")));
    assert_eq!(
        seen(set_symbol_set_verb(store, "user-a", &list("Majors", "SOLUSDT"))),
        pairs(&[("Majors", "SOLUSDT")]),
        "A's own of the shared name is saved, not refused"
    );
    assert_eq!(seen(symbol_sets_verb(store, "user-b")), pairs(&[("Majors", "BTCUSDT")]));
    assert_eq!(std::fs::read(&legacy).expect("vike.db"), before, "no write reached vike.db");
}

/// **One person holds at most `SYMBOL_SETS_PER_USER_MAX` lists** (a site user looping `SetSymbolSet` with fresh names
/// grows the settings database no further): the next NEW name is refused `datahub.symbol_set.lists_full`, saving over a
/// list held at the cap is not, and another person's count is their own.
///
/// MUTATION PROOF: drop the count in `vike_secrets::symbol_set::write_symbol_set_row`; the list past the cap is saved.
#[test]
fn a_new_list_past_a_persons_cap_is_refused_and_saving_over_a_held_one_is_not() {
    let (_dir, handle) = planted();
    let store = Some(&handle);
    for n in 0..SYMBOL_SETS_PER_USER_MAX {
        let saved = seen(set_symbol_set_verb(store, "user-a", &list(&format!("L{n}"), "BTCUSDT")));
        assert_eq!(saved.len(), n + 1);
    }
    assert_eq!(
        refused(set_symbol_set_verb(store, "user-a", &list("one more", "BTCUSDT"))),
        "datahub.symbol_set.lists_full"
    );
    let held = seen(set_symbol_set_verb(store, "user-a", &list("L0", "ETHUSDT")));
    assert_eq!(held.len(), SYMBOL_SETS_PER_USER_MAX, "saved over, nothing added");
    assert_eq!(held[0], ("L0".to_string(), "ETHUSDT".to_string()));
    assert_eq!(
        seen(set_symbol_set_verb(store, "user-b", &list("B's", "SOLUSDT"))),
        pairs(&[("B's", "SOLUSDT")])
    );
}

/// **One person's lists hold at most `SYMBOL_SET_SYMBOLS_PER_USER_MAX` symbols together**: lists filling it exactly are
/// saved, a new list of one more symbol is refused `datahub.symbol_set.symbols_full`, saving over a held list at its own
/// size is not (a replaced list counts at its new size), and once one shrinks the new list fits.
///
/// MUTATION PROOF: count the replaced list at its old size as well; the save over `W0` is then refused.
#[test]
fn a_save_past_a_persons_symbol_total_is_refused_and_one_that_does_not_grow_is_not() {
    let (_dir, handle) = planted();
    let store = Some(&handle);
    let wide = |name: &str, from: usize| SymbolSet {
        symbols: (from..from + SYMBOL_SET_MAX_SYMBOLS).map(|i| format!("S{i}USDT")).collect(),
        ..list(name, "BTCUSDT")
    };
    let full = SYMBOL_SET_SYMBOLS_PER_USER_MAX / SYMBOL_SET_MAX_SYMBOLS;
    for n in 0..full {
        let saved = seen(set_symbol_set_verb(store, "user-a", &wide(&format!("W{n}"), 0)));
        assert_eq!(saved.len(), n + 1);
    }
    assert_eq!(
        refused(set_symbol_set_verb(store, "user-a", &list("past", "BTCUSDT"))),
        "datahub.symbol_set.symbols_full"
    );
    let same_size = seen(set_symbol_set_verb(store, "user-a", &wide("W0", 7)));
    assert_eq!(same_size.len(), full, "saved over at its own size");
    seen(set_symbol_set_verb(store, "user-a", &list("W1", "BTCUSDT")));
    let fits = seen(set_symbol_set_verb(store, "user-a", &list("past", "BTCUSDT")));
    assert_eq!(fits.len(), full + 1, "it fits once a list shrank");
}

/// **A word with a control character, or a symbol no stored series could be named by, is refused by id** before
/// anything is written (`datahub.symbol_set.word_refused`): a NUL or an escape JSON writes six bytes each. A
/// builder-dex perpetual's user name, whose `:` the store writes `-`, is a symbol.
#[test]
fn a_control_character_or_a_symbol_no_series_could_carry_is_refused() {
    let (_dir, handle) = planted();
    let store = Some(&handle);
    for bad in ["BTC\0USDT", "BTC\u{1b}[0m", "BTC/USDT", "A*B"] {
        let answer = set_symbol_set_verb(store, "user-a", &list("Bad", bad));
        assert_eq!(refused(answer), "datahub.symbol_set.word_refused", "{bad:?}");
    }
    let provider = SymbolSet { provider: "Auto\n".into(), ..list("Bad", "BTCUSDT") };
    assert_eq!(
        refused(set_symbol_set_verb(store, "user-a", &provider)),
        "datahub.symbol_set.word_refused"
    );
    assert!(seen(symbol_sets_verb(store, "user-a")).is_empty(), "nothing was written");
    assert_eq!(
        seen(set_symbol_set_verb(store, "user-a", &list("Perps", "XYZ:TSLAUSDC.P"))),
        pairs(&[("Perps", "XYZ:TSLAUSDC.P")])
    );
}

/// **Only a delete of a list the person holds removes something** (`removes_nothing`, read before the delete runs, which
/// keeps a no-op delete out of the activity journal): a shared list's name and a name nobody holds remove nothing, the
/// install's own user's delete of its own does, and no other verb is judged.
#[test]
fn only_a_delete_of_a_list_the_person_holds_removes_something() {
    let (_dir, handle) = planted();
    let store = Some(&handle);
    set_symbol_set_verb(store, LOCAL_USER_ID, &list("Majors", "BTCUSDT"));
    set_symbol_set_verb(store, "user-a", &list("Alts", "SOLUSDT"));
    let delete = |name: &str| Request::DeleteSymbolSet { name: name.into() };
    assert!(!removes_nothing(store, "user-a", &delete("Alts")));
    assert!(removes_nothing(store, "user-a", &delete("Majors")), "the shared one is not A's");
    assert!(removes_nothing(store, "user-a", &delete("Nobody's")));
    assert!(!removes_nothing(store, LOCAL_USER_ID, &delete("Majors")), "the install's own");
    assert!(!removes_nothing(store, "user-a", &Request::SymbolSets));
}
