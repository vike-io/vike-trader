//! `vike-trader gatewayhub setup`, asserted over the shipped binary: it MINTS the gatewayhub's pair and
//! its trade key into the hub-key table and nothing else (never the admin key), refuses to replace
//! them without `--rotate`, refuses
//! an absent store without creating it, and no key VALUE reaches either stream or the ledger.
//!
//! ⚠ Hub key NAMES are taken from `vike_venues::credential_keys::PLATFORM_KEYS` rather than
//! spelled: an env-shaped literal in this tree is read by the settings registry's harvest as a read.
//! The group lives in `secrets_cli` because its fixtures (`SetCase`: a project directory, the store
//! read back through the one handle, the ledger's lines) are exactly what a hub-key writer is
//! asserted against, and `copy_hub_keys.rs` drives its hub-key fixtures the same way.

use vike_venues::credential_keys::{PLATFORM_KEYS, is_gatewayhub_daemon_key};

use super::support::{
    SetCase, carries_no_value, cli, exit_code, failed, node_rows, ok, project, rung,
};
use super::{stderr, stdout};

const GATEWAY_OBSERVE: usize = 5;
const GATEWAY_CONTROL: usize = 6;
const GATEWAY_TRADE: usize = 7;
const GATEWAY_ADMIN: usize = 8;

/// **The mint writes the gatewayhub's THREE names (observe, control, trade), as 256-bit-shaped values,
/// and nothing else** — not the admin key, no other hub key, no venue credential — prints names and ids
/// and never a value, and records ONE ledger line of names.
#[test]
fn setup_mints_the_gatewayhub_keys_and_only_those() {
    let c = project("gw-mint");
    let records_before = c.journal_lines().len();

    let out = cli(&c, &["gatewayhub", "setup"]);
    ok(&out);

    let rows = node_rows(&c);
    let mut names: Vec<&str> = rows.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut want = vec![
        PLATFORM_KEYS[GATEWAY_OBSERVE],
        PLATFORM_KEYS[GATEWAY_CONTROL],
        PLATFORM_KEYS[GATEWAY_TRADE],
    ];
    want.sort_unstable();
    assert_eq!(names, want, "exactly the gatewayhub's three names");
    assert!(!rows.contains_key(PLATFORM_KEYS[GATEWAY_ADMIN]), "nothing mints the admin key");
    for name in &names {
        assert!(is_gatewayhub_daemon_key(name), "{name} is not a gatewayhub name");
    }
    for (name, value) in &rows {
        assert_eq!(value.trim().len(), 64, "{name}: a 256-bit key is 64 hex characters");
    }
    let distinct: std::collections::BTreeSet<&String> = rows.values().collect();
    assert_eq!(distinct.len(), 3, "three keys, never one value written twice");
    // No venue credential and no account came with it.
    let venue_names: Vec<String> = c
        .credential_store()
        .read_all()
        .map(|r| r.secrets.keys().map(str::to_string).collect())
        .unwrap_or_default();
    assert!(venue_names.is_empty(), "the mint wrote a venue credential: {venue_names:?}");

    let (so, se) = (stdout(&out), stderr(&out));
    for name in &names {
        assert!(so.contains(name), "stdout must name {name}: {so}");
    }
    assert!(so.contains("id "), "stdout carries each key's id: {so}");
    assert!(so.contains("copy-hub-keys") && so.contains("--only gatewayhub"), "{so}");
    carries_no_value(&so, &rows, "stdout");
    carries_no_value(&se, &rows, "stderr");

    let lines = c.journal_lines();
    let writes: Vec<&String> = lines.iter().filter(|l| l.contains("credential_write")).collect();
    assert_eq!(writes.len(), 1, "ONE mint ⇒ ONE record: {} lines", lines.len() - records_before);
    for name in &names {
        assert!(writes[0].contains(name), "the record must name {name}");
    }
    carries_no_value(writes[0], &rows, "the ledger");
}

/// **Keys already held are a decision, not a re-run**: refused without `--rotate`, naming the keys
/// and saying what a restart does to every client, and the store is byte-identical afterwards.
/// `--rotate` then replaces ALL THREE, journalled once.
#[test]
fn held_keys_are_refused_without_rotate_and_rotate_replaces_all_three() {
    let c = project("gw-rotate");
    ok(&cli(&c, &["gatewayhub", "setup"]));
    let first = node_rows(&c);
    let records = c.journal_lines().len();
    let bytes = std::fs::read(c.store()).unwrap();

    let refused = cli(&c, &["gatewayhub", "setup"]);
    failed(&refused);
    let err = stderr(&refused);
    assert!(
        err.contains(PLATFORM_KEYS[GATEWAY_OBSERVE])
            && err.contains(PLATFORM_KEYS[GATEWAY_CONTROL])
    );
    assert!(err.contains(PLATFORM_KEYS[GATEWAY_TRADE]), "{err}");
    assert!(err.contains("--rotate"), "{err}");
    assert!(err.contains("stops working"), "what a restart does to a client: {err}");
    carries_no_value(&err, &first, "the refusal");
    carries_no_value(&stdout(&refused), &first, "stdout");
    assert!(node_rows(&c) == first, "a refused mint changed a key");
    assert!(std::fs::read(c.store()).unwrap() == bytes, "a refused mint wrote the store");
    assert_eq!(c.journal_lines().len(), records, "a refusal records nothing");

    let rotated = cli(&c, &["gatewayhub", "setup", "--rotate"]);
    ok(&rotated);
    let second = node_rows(&c);
    for name in [
        PLATFORM_KEYS[GATEWAY_OBSERVE],
        PLATFORM_KEYS[GATEWAY_CONTROL],
        PLATFORM_KEYS[GATEWAY_TRADE],
    ] {
        assert_ne!(first[name], second[name], "{name}: --rotate left the old key in place");
    }
    carries_no_value(&stdout(&rotated), &first, "stdout (old)");
    carries_no_value(&stdout(&rotated), &second, "stdout (new)");
    carries_no_value(&stderr(&rotated), &second, "stderr (new)");
    assert_eq!(c.journal_lines().len(), records + 1, "--rotate is ONE journalled write");
}

/// **The mint is the gatewayhub's alone**: another service's key held in the same store (the
/// datahub's strategy-lane key) is neither read as "already minted" nor touched, so `gatewayhub
/// setup` cannot rotate a key a different service is signing with.
#[test]
fn another_services_pair_is_neither_blocking_nor_touched() {
    let c = project("gw-others");
    c.store_rows(&format!("{}=dh-lane-held-here\n", PLATFORM_KEYS[9]));
    let datahub_only = node_rows(&c);
    assert_eq!(datahub_only.len(), 1, "the fixture holds the datahub's strategy-lane key");

    ok(&cli(&c, &["gatewayhub", "setup"]));
    let both = node_rows(&c);
    assert_eq!(both.len(), 4, "the datahub's key plus the gatewayhub's three");
    for (name, value) in &datahub_only {
        assert!(both.get(name) == Some(value), "{name}: the datahub's key changed");
    }
}

/// **An ABSENT store is refused, naming the one creator, and none is created.**
#[test]
fn an_absent_store_is_refused_and_not_created() {
    let c = SetCase::new("gw-nostore");
    let out = cli(&c, &["gatewayhub", "setup"]);
    failed(&out);
    assert!(stderr(&out).contains("secrets init"), "{}", stderr(&out));
    assert!(!c.store().exists(), "the mint CREATED the store");
    assert!(c.journal_lines().is_empty());
}

/// **The grammar has no way to hand the verb a key**: a positional, a value flag and a
/// `control-key` sub-verb are all usage errors, and none writes anything.
#[test]
fn the_verb_takes_no_key_in_any_form() {
    let c = project("gw-grammar");
    let bytes = std::fs::read(c.store()).unwrap();
    for argv in [
        &["gatewayhub"][..],
        &["gatewayhub", "setup", "deadbeef"][..],
        &["gatewayhub", "setup", "--key", "deadbeef"][..],
        &["gatewayhub", "setup", "--rotate=maybe"][..],
        &["gatewayhub", "control-key"][..],
    ] {
        let out = cli(&c, argv);
        assert_eq!(
            exit_code(&out),
            rung(vike_trader::exit::Exit::Usage),
            "{argv:?}: {}",
            stderr(&out)
        );
    }
    assert!(std::fs::read(c.store()).unwrap() == bytes, "a usage error wrote the store");
    assert!(node_rows(&c).is_empty());
}
