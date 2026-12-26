//! A project with a store: the settings DATABASE answers, and every verb names it.

use std::assert_matches;

use super::support::{Project, seed_accounts};
use super::{Case, SAMPLE, SAMPLE_ACCOUNT, stderr, stdout};

// ---- the settings DATABASE answers, and the SHIPPED binary says so ------------------------------
//
// `docs/decisions/0054`'s credential half made `<project>/settings/db/vike.db` the credential store,
// and since 2026-10-07 the only one. Everything below drives the REAL `vike-trader` binary against a
// REAL project whose store is that database, because the defect these close was a CLI that reported
// on a file: a path from a dead store beside a key count read out of it.

/// **`secrets ls` reads the DATABASE and names it.**
#[test]
fn list_reads_the_database() {
    let p = Project::new("list");
    p.write_store(SAMPLE);

    let out = p.secrets(&["ls"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let (text, err) = (stdout(&out), stderr(&out));

    assert!(text.contains("DATABASE"), "the source line must name the store that answered: {text}");
    assert!(text.contains("settings.db"), "…and its path: {text}");
    assert!(text.contains("TARDIS_API_KEY"), "…while the stored keys are there: {text}");

    // The rule that outranks the rest: nothing here read a value out loud.
    for value in ["sup3r-s3cr3t-value", "key-abcd1234", "quoted-pass"] {
        assert!(
            // secret-absent: a stored credential value never reaches a stream
            !text.contains(value) && !err.contains(value),
            "a VALUE reached a stream: {text}{err}"
        );
    }
}

/// **`secrets path` names the database when it answers.**
///
/// `path` is the command an operator runs FIRST, before they know what is wrong, and it is the one
/// that answers *which store are my keys actually coming from*.
///
/// ⚠ It still OPENS NOTHING: the backend choice is one `is_file` on one path, the same probe every
/// reader makes.
#[test]
fn path_names_the_database_when_it_answers() {
    let p = Project::new("path");
    p.write_store(SAMPLE);

    let out = p.secrets(&["path"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("settings.db"), "the database must be named: {text}");
    assert!(text.contains("present"), "{text}");
    // Both files of the split store, each with its own presence: `keys.db` holds every venue key.
    let keys = vike_secrets::keys_db_path_in(&p.settings());
    assert!(text.contains(&format!("{} (present)", keys.display())), "{text}");
    assert!(
        !text.contains("secrets init"),
        "the create-a-store hint is a lie on a box with a store: {text}"
    );
}

/// **A project with NO store: `secrets path` names the files `secrets init` will create** — the born-split
/// `rows/settings.db` and `db/keys.db`, never the pre-split `db/vike.db` — and how to make them.
#[test]
fn path_on_a_project_with_no_store_names_the_missing_database() {
    let p = Project::new("path-plain");

    let out = p.secrets(&["path"]);
    let (text, err) = (stdout(&out), stderr(&out));
    assert!(out.status.success(), "{err}");
    for file in [
        vike_secrets::split_db_path_in(&p.settings()),
        vike_secrets::keys_db_path_in(&p.settings()),
    ] {
        assert!(text.contains(&format!("{} (absent)", file.display())), "{text}");
    }
    assert!(!text.contains("vike.db"), "a new store has no vike.db: {text}");
    assert!(text.contains("secrets init"), "the creator must be named: {text}");
    assert!(!p.db().exists(), "a READ verb created a store");
}

/// **`secrets set` writes the DATABASE.**
///
/// An ACCOUNT's credential — written by its account and FIELD, the one way one reaches a store
/// (decision 0156 item 6) — rotated over the value the fixture planted. The proof is read back
/// through the library's account read — the one a daemon's composition root makes
/// (`vike_secrets::CredentialStore::credential_registry`) — rather than by inspecting the row store.
#[test]
fn set_writes_the_store_that_answers() {
    let p = Project::new("set");
    p.write_store(SAMPLE);
    let id = seed_accounts(&p.settings(), &[SAMPLE_ACCOUNT])[0];

    let out = p.secrets_with_stdin(
        &["set", "--id", &id.to_string(), "API_KEY"],
        "rotated-through-the-cli\n",
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("replaced"), "{text}");
    assert!(text.contains("settings.db"), "it must say WHERE it landed: {text}");
    assert!(
        text.contains(&vike_secrets::account_credential_name("binance", id, "API_KEY")),
        "…and the row it rotated: {text}"
    );

    // …and the new value is what the reader sees. `ls` prints NAMES only, so the round trip is
    // asserted through the library's one store handle, the read a daemon makes.
    let store = vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(p.settings())),
        vike_secrets::CredentialScope::Full,
    );
    let resolved = store.read_all().expect("read");
    assert_matches!(
        resolved.source,
        vike_secrets::CredentialSource::Database(_),
        "{:?}",
        resolved.source
    );
    let book = store.credential_registry().expect("read the accounts' credentials");
    assert_eq!(
        book.account(id).and_then(|fields| fields.get("API_KEY")),
        Some("rotated-through-the-cli"),
        "the write did not reach the store that answers"
    );
}

/// **`config check`'s store row reports the store that answers**, and COUNTS it.
#[test]
fn config_check_reports_the_database() {
    let p = Project::new("check");
    p.write_store(SAMPLE);

    let out = p.config_check();
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains("settings.db"), "the row must name the store that answered: {text}");
    assert!(text.contains("3 key(s)"), "…and COUNT it: {text}");
    assert!(!text.contains("key-abcd1234"), "a VALUE reached a stream: {text}");
}

/// **`config show`'s PROVENANCE names the store that answered.**
///
/// `config show` exists to answer *where did this value come from*, and it once answered with a
/// file: the header's store row labelled with the file's name beside a key count read out of the
/// database, and a precedence line advertising a file nothing consulted. That is the failure
/// `docs/decisions/0054-settings-move-into-one-database.md`'s constraint 2 names — positive
/// confirmation of something false — in the one command whose entire product is provenance.
#[test]
fn config_show_names_the_database() {
    let p = Project::new("show");
    p.write_store(SAMPLE);

    let out = p.config_show(&["--filter", "TARDIS"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = format!("{}{}", stdout(&out), stderr(&out));

    assert!(text.contains("settings.db"), "the header must name the store that answered: {text}");
    assert!(!text.contains("vike.db"), "a split store's header never names vike.db: {text}");
    assert!(
        text.contains("precedence: env > settings.db > default"),
        "the precedence line advertises a store; it must advertise the live one: {text}"
    );
    assert!(
        text.contains("the settings DATABASE, not a text file"),
        "…and say what the operator cannot `cat`: {text}"
    );
    assert!(text.contains("3 key(s)"), "the count must be the DATABASE's: {text}");
    for value in ["sup3r-s3cr3t-value", "key-abcd1234", "quoted-pass"] {
        assert!(!text.contains(value), "a VALUE reached a stream: {text}");
    }
}

/// …and the SOURCE column, which is the cell an operator actually reads.
#[test]
fn config_show_attributes_a_value_to_the_database_that_holds_it() {
    let p = Project::new("show-json");
    p.write_store(SAMPLE);

    let out = p.config_show(&["--json", "--filter", "TARDIS_API_KEY"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid JSON");

    assert_eq!(doc["secrets"]["kind"], "database", "{}", doc["secrets"]);
    assert!(
        doc["secrets"]["path"].as_str().expect("a path").ends_with("settings.db"),
        "{}",
        doc["secrets"]
    );

    let rows = doc["env"].as_array().expect("the env half");
    let row = rows
        .iter()
        .find(|r| r["name"] == "TARDIS_API_KEY")
        .unwrap_or_else(|| panic!("no row for the key the database holds: {rows:#?}"));
    assert_eq!(row["source"], "database", "the row must name the store that answered: {row}");
    // …and the rule that outranks every other one here.
    assert_eq!(row["value"], "<set>", "a credential row discloses presence, never a value: {row}");
    assert!(!stdout(&out).contains("key-abcd1234"), "a VALUE reached the document");
}

/// **A project with NO store: `config show` names the database as the store, absent.**
#[test]
fn config_show_on_a_project_with_no_store_names_the_missing_database() {
    let p = Project::new("show-plain");

    let out = p.config_show(&["--filter", "TARDIS"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains("settings.db"), "named as `secrets init` creates it: {text}");
    assert!(!text.contains("vike.db"), "a store that does not exist is never `vike.db`: {text}");
    assert!(text.contains("absent"), "{text}");
}

/// **`secrets set` records the store the key LANDED in.**
///
/// ⚠ The command once knew the answer and did not use it: `run_set` computed `where_it_landed` from
/// the `Backend` the writer returned, printed it in the success sentence, and handed the change
/// journal a FILE path from three lines earlier — an append-only ledger asserting a store the write
/// never touched, which is worse than one asserting nothing, because it is the record an incident
/// is reconstructed from.
///
/// The three node verbs (`node/setup.rs`, `node/connect.rs`, `datahub.rs`) pass `node::landed` and
/// have been right since they were written; one of two sibling paths had the rule, which is the
/// shape this repo has learned to look for.
///
/// The write is an ACCOUNT's credential — the account created with its tier first, its field then
/// written by account and FIELD (decision 0156 item 6) — so the record's key NAME is the row name
/// the store filed it under (`vike_secrets::account_credential_name`).
#[test]
fn set_journals_the_database_it_wrote() {
    let p = Project::new("set-journal");
    p.write_store(SAMPLE);
    let id = seed_accounts(&p.settings(), &[("bybit", "demo", None, &[])])[0];

    let out = p.secrets_with_stdin(
        &["set", "--id", &id.to_string(), "API_KEY"],
        "not-a-real-credential\n",
    );
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stdout(&out).contains("settings.db"),
        "the success sentence must name the store written: {}",
        stdout(&out)
    );

    let lines = p.journal_lines();
    assert_eq!(lines.len(), 1, "ONE write ⇒ ONE record: {lines:?}");
    let line = &lines[0];
    assert!(
        line.contains("\"settings.db+keys.db\""),
        "the ledger's store cell must name the files the key landed in: {line}"
    );
    let name = vike_secrets::account_credential_name("bybit", id, "API_KEY");
    assert!(line.contains(&name), "…while still carrying the key NAME: {line}");
    assert!(!line.contains("not-a-real-credential"), "a VALUE reached the ledger: {line}");
}

/// **A shell consumer can match on these bytes with globs, and this pins what it may rely on.**
///
/// ⚠ The consumer this was written for is GONE. `scripts/refuse_live_credentials.sh` — the guard
/// both live-smoke lanes call — used to inspect a migrated store by running `vike-trader secrets ls
/// --json` and testing its stdout for `"kind":"database"` and `"keys":[`. Since 2026-10-04 it reads
/// no key name at all: the lane points at the daemon's own settings database, which holds live keys
/// as its normal state, so the guard judges what the lane's tests ASK for and whether the runner
/// could WRITE the store instead (`crates/vike-ops/tests/settings_secrets/smoke_guard_gate.rs`).
///
/// The property is kept because it is cheap and the trap it records is real: this renderer
/// PRETTY-PRINTS, so a glob that matches the raw document misses `"kind": "database"` spread over a
/// dozen lines. That guard's first version did exactly that while every fixture emitted compact
/// bytes and its whole suite was green. With whitespace removed, the document carries both
/// spellings; either rendering satisfies it, and a renamed or dropped field does not.
#[test]
fn the_json_listing_survives_the_flattening_the_smoke_guard_performs() {
    let c = Case::new("list-json-flat");
    c.write_store(SAMPLE);
    let out = c.run_raw(&["ls", "--json"]);
    let doc = stdout(&out);

    // A shell consumer's `tr -d '[:space:]'`, spelled in Rust over the same bytes.
    let flat: String = doc.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(
        flat.contains("\"kind\":\"database\""),
        "the flattened document must carry the `kind` spelling a glob consumer matches: {doc}"
    );
    assert!(
        flat.contains("\"keys\":["),
        "…and the `keys` array, the field a glob consumer reads names out of: {doc}"
    );
}
