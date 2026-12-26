//! **The SCOPED credential read** — owner ruling 2026-09-16, a process materialises only the keys
//! it asked for.
//!
//! | test | the property |
//! |---|---|
//! | [`an_undeclared_name_is_not_an_absent_credential`] | the one this whole design turns on: *never declared* and *not in the store* are DIFFERENT answers, and only the second is the live gate |
//! | [`an_undeclared_name_stays_undeclared_when_the_store_holds_it`] | the refusal is about the SCOPE, not about the store's contents — a name present on disk and outside the scope still refuses |
//! | [`a_scoped_read_answers_exactly_like_the_whole_table_read_name_for_name`] | the scoped `SELECT` reproduces `read_table`'s widened `superseded_at` predicate and its last-wins fold — including a TIER ALIAS, the row a flat clause silently dropped |
//! | [`a_scoped_read_materialises_only_the_declared_names`] | nothing outside the scope reaches the process |
//! | [`an_unreadable_store_is_still_loud_under_a_scope`] | a store that EXISTS and will not open is an ERROR, not an empty scope — the rule the root `CLAUDE.md` states, carried onto the new path |
//! | [`an_absent_store_is_the_live_gate_under_a_scope`] | ...and its opposite: no store is silent, every declared name absent |
//! | [`the_store_findings_survive_the_narrowing`] | `source` / `warning` reach a scoped caller unchanged, so `vike-trader secrets`-shaped reporting is not lost by scoping |
//! | [`an_empty_scope_reads_nothing_and_refuses_everything`] | the degenerate declaration is not a whole-store read wearing a scope |
//! | (the scoped LOADERS' log lines) | `scoped_loader_logs.rs`: the finding is logged once per process, an unreadable store is an ERROR line and the live gate in the answer |
//! | [`the_presence_read_agrees_with_the_value_read_name_for_name`] | the NAMES-ONLY read says "present" exactly when a value read finds a non-blank value, with a store and without one — so a presence answer can never disagree with the reader it stands in for |
//! | [`an_unreadable_store_is_an_error_for_the_presence_read_and_an_absent_one_is_empty`] | the presence read keeps the loud arm and the silent arm apart, as every reader here does |
//!
//! ⚠ **Key NAMES only.** Every value in this file is `support::fake_value_folding_sandbox`'s
//! derived string; no real credential exists anywhere near it, and nothing here prints a value that
//! came out of a store.
//!
//! ⚠ **No credential name is spelled inside a `.get(` argument here.** `crates/vike-model/src/scan.rs`
//! resolves a literal or crate-`const` key at a `.get(` site into PROOF that this crate reads that
//! variable, which would demand a `vike_config::settings::SETTINGS` row per name for `vike-secrets` —
//! rows asserting reads that do not happen. Names reach the lookups through `let` bindings and
//! slices, which that scanner deliberately cannot resolve. The sibling `database_migration.rs` is
//! green for the same reason.

use std::assert_matches;
use std::collections::BTreeSet;

use vike_secrets::{CredentialKeyScope, CredentialLookup, CredentialSource, StoreTable};

use crate::support::{self, Fixture};

/// A store holding `keys`, BY NAME, through the name-addressed writer — except the one TIER ALIAS
/// in it, [`ALIAS`], which no writer files any more: it is planted the way an older store holds it
/// (`Fixture::plant_aged_alias`), a superseded second spelling of its live `_DEMO_` twin carrying
/// the same value.
///
/// Each value is `fake_value_folding_sandbox`'s, so the alias name's value IS its live twin's —
/// what the planted alias row carries.
fn seeded(keys: &[&str]) -> Fixture {
    let fx = Fixture::seeded_with(
        keys.iter().filter(|k| **k != ALIAS).map(|k| (*k, support::fake_value_folding_sandbox(k))),
        support::is_hub_key,
    );
    if keys.contains(&ALIAS) {
        fx.plant_aged_alias(ALIAS_OF, ALIAS);
    }
    fx
}

/// The alias spelling and the live name it is a second spelling of.
const ALIAS: &str = "ALPACA_SANDBOX_CLIENT_SECRET";
const ALIAS_OF: &str = "ALPACA_DEMO_CLIENT_SECRET";

/// The fixture store's names: two venues at one tier, plus the `_SANDBOX_`/`_DEMO_` pair whose
/// alias behaviour the widened `superseded_at` predicate exists for.
const STORE_KEYS: [&str; 6] = [
    "BINANCE_DEMO_API_KEY",
    "BINANCE_DEMO_API_SECRET",
    "OKX_DEMO_API_KEY",
    "OKX_DEMO_API_SECRET",
    "ALPACA_DEMO_CLIENT_SECRET",
    "ALPACA_SANDBOX_CLIENT_SECRET",
];

/// One value out of a scoped answer, or `None` — panicking if the name was never declared, which
/// no test below reaches by accident.
fn value(scoped: &vike_secrets::CredentialScopedRead, name: &str) -> Option<String> {
    match scoped.get(name).declared() {
        Ok(v) => v.map(str::to_string),
        Err(u) => panic!("{u}"),
    }
}

// ---------------------------------------------------------------------------------------------
// ⚠ THE PROPERTY THE WHOLE DESIGN TURNS ON
// ---------------------------------------------------------------------------------------------

/// **A name the caller never DECLARED must not look like a credential that is not in the store.**
///
/// In this workspace absent credentials ARE the live gate: an account whose keys cannot be found does
/// NOT RUN, by design. So a scoped read that answered `None` for an undeclared name
/// would let a forgotten declaration stop a LIVE account with no error, showing the operator
/// exactly what a correct fresh install shows — a silent trading outage wearing the costume of a
/// correct default.
///
/// The two answers are therefore different VARIANTS, and the only conversion out of them is a
/// `Result`, so no caller can fold one into the other by writing `.ok()` or `?` on an `Option`.
///
/// ⚠ **Mutation-proved**: making `CredentialScopedRead::get` return `CredentialLookup::AbsentFromStore` for an
/// undeclared name — the exact production change a "simplification" would make — reddens this test
/// on the first assertion, naming the key.
#[test]
fn an_undeclared_name_is_not_an_absent_credential() {
    let fx = seeded(&STORE_KEYS);
    let declared_present = STORE_KEYS[0];
    let declared_absent = "BINANCE_SIM_API_KEY";
    let never_declared = "OKX_DEMO_API_SECRET";
    let scoped = crate::support::store_from(fx.arg())
        .read(&CredentialKeyScope::of([declared_present, declared_absent]))
        .expect("the store opens");

    assert_matches!(
        scoped.get(never_declared),
        CredentialLookup::NotDeclared(_),
        "{never_declared} was never declared, so the store was not asked — this must NOT be the \
         same answer as a credential that is absent, which is the LIVE GATE"
    );
    assert_eq!(
        scoped.get(declared_absent),
        CredentialLookup::AbsentFromStore,
        "{declared_absent} WAS declared and the store does not hold it — this one is the live gate"
    );
    assert_eq!(
        scoped.get(declared_present),
        CredentialLookup::Present(&support::fake_value_folding_sandbox(declared_present)),
        "a declared name the store holds comes back verbatim"
    );

    // ...and the same three states through the ONE conversion, which is a `Result` precisely so
    // that the undeclared arm cannot be reached by a caller that only wrote an `Option` match.
    assert_eq!(
        scoped.get(declared_present).declared().unwrap(),
        Some(support::fake_value_folding_sandbox(declared_present).as_str())
    );
    assert_eq!(scoped.get(declared_absent).declared().unwrap(), None);
    let refused = scoped.get(never_declared).declared().expect_err("an undeclared name is an Err");
    assert_eq!(refused.name, never_declared);
    assert!(
        refused.to_string().contains("NOT an absent credential"),
        "the refusal has to SAY which of the two it is, or an operator reads it as the live gate: {refused}"
    );
    assert!(
        refused.declared.iter().any(|d| d == declared_present),
        "the refusal names the scope that WAS declared, so the fix is visible from the message"
    );
}

/// The refusal is about the SCOPE, not about the store's contents: a name that is sitting in the
/// store and outside the declaration still answers `NotDeclared`, because this process never asked.
///
/// ⚠ This is the half a `found`-only check would get wrong. A `get` implemented as *look in the
/// materialised map, and call a miss undeclared if the scope does not hold it* would answer
/// `Present` here whenever the narrowing leaked — so the scope is consulted FIRST, before the map.
#[test]
fn an_undeclared_name_stays_undeclared_when_the_store_holds_it() {
    let fx = seeded(&STORE_KEYS);
    let on_disk_but_undeclared = STORE_KEYS[2];
    let scoped = crate::support::store_from(fx.arg())
        .read(&CredentialKeyScope::of([STORE_KEYS[0]]))
        .expect("the store opens");
    assert_matches!(scoped.get(on_disk_but_undeclared), CredentialLookup::NotDeclared(_));
    assert!(
        !scoped.names().any(|n| n == on_disk_but_undeclared),
        "and it is not in the process at all — which is the point of the ruling"
    );
}

// ---------------------------------------------------------------------------------------------
// The scoped SELECT must not be a second, subtly different reader
// ---------------------------------------------------------------------------------------------

/// **Name for name, the scoped read answers exactly what the whole-table read answers.**
///
/// `read_table_on` carries a widened `superseded_at` predicate and an `ORDER BY name, id`
/// last-wins fold, and neither is tidiness. A TIER ALIAS — `ALPACA_SANDBOX_CLIENT_SECRET` beside
/// its `ALPACA_DEMO_CLIENT_SECRET` twin, as the retired schema-2 fill filed it in an older store —
/// is filed superseded because `credential_one_live_value` admits one live row per
/// `(account_id, field)`, yet its NAME appears on no live row; a flat `superseded_at IS NULL`
/// therefore DROPPED a key the operator wrote. A
/// scoped `SELECT` that spelled the flat clause would reintroduce that defect one function over,
/// and would do it silently.
///
/// So this does not assert the clause — it folds BOTH readers over the same seeded store and
/// compares, for every name the store holds.
#[test]
fn a_scoped_read_answers_exactly_like_the_whole_table_read_name_for_name() {
    let fx = seeded(&STORE_KEYS);
    let whole = vike_secrets::read_table(
        &fx.db(),
        StoreTable::Credential,
        vike_secrets::CredentialScope::Full,
    )
    .map(|(m, _)| m)
    .expect("whole-table read");
    let whole_names: BTreeSet<String> = whole.keys().map(str::to_string).collect();
    assert!(
        whole_names.contains("ALPACA_SANDBOX_CLIENT_SECRET"),
        "the fixture must actually produce a TIER ALIAS, or this test proves nothing about the \
         widened predicate: {whole_names:?}"
    );

    let whole_map = whole.into_map();
    for name in &whole_names {
        let scoped = vike_secrets::read_table_scoped(
            &fx.db(),
            StoreTable::Credential,
            &CredentialKeyScope::of([name.as_str()]),
            vike_secrets::CredentialScope::Full,
        )
        .map(|(m, _)| m)
        .expect("scoped read")
        .into_map();
        assert_eq!(
            scoped.len(),
            1,
            "{name}: a one-name scope selects exactly one row, or the narrowing leaked"
        );
        assert_eq!(
            scoped.get(name),
            whole_map.get(name),
            "{name}: the scoped SELECT and the whole-table SELECT disagree — the shared `WHERE` \
             predicate or the last-wins ordering has drifted"
        );
    }

    // ...and the whole store, asked for at once, IS the whole store.
    let all = vike_secrets::read_table_scoped(
        &fx.db(),
        StoreTable::Credential,
        &CredentialKeyScope::of(whole_names.iter().map(String::as_str)),
        vike_secrets::CredentialScope::Full,
    )
    .map(|(m, _)| m)
    .expect("scoped read of every name")
    .into_map();
    assert_eq!(all, whole_map);
}

// ---------------------------------------------------------------------------------------------
// What a scoped process actually holds
// ---------------------------------------------------------------------------------------------

/// Nothing outside the declaration reaches the process: the bound `SELECT` selects no other row.
#[test]
fn a_scoped_read_materialises_only_the_declared_names() {
    let fx = seeded(&STORE_KEYS);
    let scope = CredentialKeyScope::of([STORE_KEYS[0], STORE_KEYS[4]]);
    let scoped = crate::support::store_from(fx.arg()).read(&scope).expect("store opens");
    assert_eq!(scoped.source, CredentialSource::Database(fx.db()));
    let held: BTreeSet<&str> = scoped.names().collect();
    assert_eq!(
        held,
        BTreeSet::from([STORE_KEYS[0], STORE_KEYS[4]]),
        "the process holds the declared names and no others"
    );
    assert!(value(&scoped, STORE_KEYS[0]).is_some(), "a declared stored key answers");
    let map = scoped.into_map();
    assert_eq!(map.len(), 2, "and the map it hands on is the same set");
    for undeclared in [STORE_KEYS[1], STORE_KEYS[2], STORE_KEYS[3], STORE_KEYS[5]] {
        assert!(
            !map.contains_key(undeclared),
            "{undeclared} is in the store and was not asked for"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The two ways to hold nothing, which must never look alike
// ---------------------------------------------------------------------------------------------

/// A store that EXISTS and cannot be READ is an ERROR, not "no credentials" — the rule the root
/// `CLAUDE.md` states, carried onto the scoped path. A permissions or schema bug wearing the
/// "not configured" answer looks exactly like a correct fresh install while every venue drops to
/// paper for a different reason.
#[test]
fn an_unreadable_store_is_still_loud_under_a_scope() {
    let fx = seeded(&STORE_KEYS);
    // A database this code will not read: the schema stamp is not `SCHEMA_VERSION`.
    let stamped = rusqlite_stamp(&fx.db(), vike_secrets::SCHEMA_VERSION + 1);
    assert!(stamped, "the fixture must actually change the stamp, or this test asserts nothing");
    let err = crate::support::store_from(fx.arg())
        .read(&CredentialKeyScope::of([STORE_KEYS[0]]))
        .expect_err("a store that exists and will not open is an error, never an empty scope");
    let rendered = err.to_string();
    assert!(
        rendered.contains(&fx.db().display().to_string()),
        "the error names the store it could not read: {rendered}"
    );
    assert!(!rendered.contains("value-for-"), "and it carries no row value: {rendered}");
}

/// ...and the opposite arm: an ABSENT store is silent and every declared name reads as the live
/// gate. That is the designed behaviour of a correct unconfigured install, and scoping must not
/// turn it into an error.
#[test]
fn an_absent_store_is_the_live_gate_under_a_scope() {
    let fx = Fixture::empty();
    let scoped = crate::support::store_from(fx.arg())
        .read(&CredentialKeyScope::of(STORE_KEYS))
        .expect("an absent store is an ANSWER, not a failure");
    assert_eq!(scoped.source, CredentialSource::None);
    assert!(scoped.is_empty());
    for name in STORE_KEYS {
        assert_eq!(
            scoped.get(name),
            CredentialLookup::AbsentFromStore,
            "{name}: no store means the live gate, not a scope defect"
        );
    }
}

/// The store's FINDINGS reach a scoped caller unchanged. A scoped path that dropped them would take
/// the operator-facing permission finding away from every binary that scopes — the `warn_once`
/// half of which `vike_secrets::try_load_workspace_secrets_scoped_at` carries
/// (`scoped_loader_logs.rs` holds that half), and this is the data half it rests on.
#[test]
fn the_store_findings_survive_the_narrowing() {
    let fx = seeded(&STORE_KEYS);
    // A store readable beyond its owner — the one finding there is. Unix only: the mode bits do not
    // exist elsewhere, and `permission_warning` answers `None` there by design.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(fx.db(), std::fs::Permissions::from_mode(0o644))
            .expect("widen the store's mode");
    }
    let whole = crate::support::store_from(fx.arg()).read_all().expect("store opens");
    let scoped = crate::support::store_from(fx.arg())
        .read(&CredentialKeyScope::of([STORE_KEYS[0]]))
        .expect("store opens");
    assert_eq!(scoped.source, CredentialSource::Database(fx.db()));
    assert_eq!(
        scoped.warning, whole.warning,
        "a scoped caller has to be told exactly what a whole-table one is"
    );
    #[cfg(unix)]
    assert!(scoped.warning.is_some(), "a 0644 store must be reported to a scoped caller too");
}

/// **`vike-trader secrets ls`'s surface is untouched by the existence of a scoped read.**
///
/// That command's whole subject IS the store — its `source:` line, its key COUNT, its key NAMES and
/// its permission finding all come off `resolve_project`, the whole-table reader. Adding a
/// scoped one beside it must not narrow that: the listing would then report a store smaller than
/// the store, which is worse than not listing at all.
///
/// So this asserts the two readers over one store side by side — the whole one still answers with
/// EVERY name, the scoped one with the declared subset, and every provenance field the listing
/// prints is identical between them.
#[test]
fn the_whole_store_listing_surface_is_untouched_by_scoping() {
    let fx = seeded(&STORE_KEYS);
    let whole = crate::support::store_from(fx.arg()).read_all().expect("the listing reader");
    let scoped = crate::support::store_from(fx.arg())
        .read(&CredentialKeyScope::of([STORE_KEYS[0]]))
        .expect("the scoped reader");

    let listed: BTreeSet<&str> = whole.secrets.keys().collect();
    assert!(
        STORE_KEYS.iter().all(|k| listed.contains(k)),
        "the listing must still show every name the store holds: {listed:?}"
    );
    assert_eq!(whole.secrets.len(), STORE_KEYS.len(), "...and its COUNT is the store's count");
    assert_eq!(scoped.names().count(), 1, "while the scoped reader holds only what it declared");

    assert_eq!(whole.source, scoped.source, "the `source:` line is the same store either way");
    assert_eq!(whole.warning, scoped.warning, "and so is the permission finding");
}

/// The degenerate declaration: an empty scope is not a whole-store read wearing a scope. It reads
/// nothing and refuses every name — including one the store holds.
#[test]
fn an_empty_scope_reads_nothing_and_refuses_everything() {
    for stored in [false, true] {
        let fx = if stored { seeded(&STORE_KEYS) } else { Fixture::empty() };
        let scoped = crate::support::store_from(fx.arg())
            .read(&CredentialKeyScope::default())
            .expect("store opens");
        assert!(scoped.is_empty(), "stored={stored}");
        for name in STORE_KEYS {
            assert_matches!(
                scoped.get(name),
                CredentialLookup::NotDeclared(_),
                "stored={stored}: {name} was not declared, so it is refused rather than absent"
            );
        }
    }
}

/// Blank and whitespace-only names are dropped at construction: a blank name matches no row, and
/// admitting one would let an empty `const` look like a declaration.
#[test]
fn a_blank_name_is_not_a_declaration() {
    let scope = CredentialKeyScope::of(["  ", "", "\t", " BINANCE_DEMO_API_KEY "]);
    assert_eq!(scope.len(), 1);
    assert!(scope.declares("BINANCE_DEMO_API_KEY"), "and a name is trimmed, not rejected");
    assert!(!scope.declares(""));
}

/// `Debug` shows names and counts, never a value — the same contract `CredentialMap`'s `Debug` holds,
/// spelled again because `CredentialScopedRead` carries its own map.
#[test]
fn the_scoped_answer_redacts_in_debug() {
    let fx = seeded(&STORE_KEYS);
    let scoped = crate::support::store_from(fx.arg())
        .read(&CredentialKeyScope::of([STORE_KEYS[0]]))
        .expect("store opens");
    let rendered = format!("{scoped:?}");
    assert!(rendered.contains(STORE_KEYS[0]), "key names are safe to print: {rendered}");
    assert!(!rendered.contains("value-for-"), "a value must never reach Debug: {rendered}");
}

// ---------------------------------------------------------------------------------------------
// The PRESENCE read — names, never values
// ---------------------------------------------------------------------------------------------

/// A declared name the store does not hold at all, beside the fixture's real ones and the one row
/// the presence test blanks.
const BLANK_KEY: &str = "BYBIT_DEMO_API_KEY";

/// **Name for name, the presence read says "present" exactly when a value read finds a non-blank
/// value** — a blank value included, so the datahub's history-channels verb can never report a
/// token stored that the lane's own read then calls absent.
///
/// The database's blank row is an existing row blanked in place AFTER the seeding, with a raw
/// `UPDATE`, because that arm's blank check is SQL (`trim(value, …) <> ''`); a writer that dropped
/// or kept a blank row would otherwise decide whether the SQL ever ran. The other half of the loop
/// is a box with NO store: both reads answer nothing, so they still agree name for name.
#[test]
fn the_presence_read_agrees_with_the_value_read_name_for_name() {
    for stored in [false, true] {
        let fx = if stored { seeded(&STORE_KEYS) } else { Fixture::empty() };
        let mut names: Vec<&str> = STORE_KEYS.to_vec();
        names.extend([BLANK_KEY, "BINANCE_SIM_API_KEY"]);
        let scope = CredentialKeyScope::of(names.iter().copied());
        if stored {
            // A row the readers already SEE, its value blanked in place — the schema's own
            // constraints are untouched, so the only thing that changed is what the check reads.
            let conn = fx.conn();
            let blanked = conn
                .execute("UPDATE credential SET value = ' \t ' WHERE name = ?1", [STORE_KEYS[0]])
                .expect("blank a row");
            assert!(
                blanked > 0,
                "the fixture must plant a blank row, or the SQL check is untested"
            );
        }
        let present =
            crate::support::store_in(fx.dir()).present_names(&scope).expect("the store opens");
        let values = crate::support::store_in(fx.dir()).read(&scope).expect("the store opens");
        for name in &names {
            let readable = value(&values, name).is_some_and(|v| !v.trim().is_empty());
            assert_eq!(
                present.contains(*name),
                readable,
                "stored={stored}: {name} — the presence read and the value read disagree"
            );
        }
        assert!(
            present.iter().all(|n| scope.declares(n)),
            "stored={stored}: a presence answer names only declared names: {present:?}"
        );
        assert!(
            !present.iter().any(|n| n.contains("value-for-")),
            "stored={stored}: the answer is NAMES — no value may reach it: {present:?}"
        );
        assert_eq!(
            present.contains(STORE_KEYS[1]),
            stored,
            "stored={stored}: guard — a stored, non-blank key reads present exactly when there \
             is a store to hold it: {present:?}"
        );
    }
}

/// A store that EXISTS and will not read is an ERROR for the presence read too — never an empty
/// set, which would read downstream as "nothing is stored" (0097's verdict 6). And no store at all
/// is an empty set: the live gate, silently.
#[test]
fn an_unreadable_store_is_an_error_for_the_presence_read_and_an_absent_one_is_empty() {
    let scope = CredentialKeyScope::of([STORE_KEYS[0]]);
    let fx = seeded(&STORE_KEYS);
    assert!(rusqlite_stamp(&fx.db(), vike_secrets::SCHEMA_VERSION + 1), "guard: stamp changed");
    let err = crate::support::store_in(fx.dir())
        .present_names(&scope)
        .expect_err("a store that exists and will not open is an error, never an empty set");
    assert!(!err.to_string().contains("value-for-"), "and it carries no row value: {err}");

    let bare = Fixture::empty();
    let none = crate::support::store_in(bare.dir())
        .present_names(&scope)
        .expect("an absent store is an ANSWER");
    assert!(none.is_empty(), "{none:?}");
}

/// Stamp a database's `PRAGMA user_version`, so a test can produce a store that EXISTS and is not
/// readable by this code. Returns whether the stamp actually changed.
///
/// A raw connection rather than a store API on purpose: no function in `vike-secrets` will write an
/// unreadable schema, which is exactly the state this fixture needs.
fn rusqlite_stamp(db: &std::path::Path, version: i64) -> bool {
    let conn = support::sql::open(db);
    support::sql::stamp_version(&conn, version);
    support::sql::user_version(&conn) == version
}
