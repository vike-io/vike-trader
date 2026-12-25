//! `vike_secrets::venue_setting::load_venue_settings` over a real store, and the journalled writer.

use std::assert_matches;
use vike_model::AccountTier;
use vike_secrets::venue_setting::{SettingTier, load_venue_settings};
use vike_venues::venue_fields::{PROXY_HOST, PROXY_PORT, SOCKS_PROXY, VenueFieldName};

fn planted() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    vike_secrets::plant_settings_rows(dir.path(), &vike_secrets::StoredSettings::default())
        .expect("a fresh store plants");
    dir
}

/// No database holds no setting row; every addressed venue still has an entry, carrying the
/// release's `venue_url` seed (decision 0265), so a venue client reads its built-in addresses.
#[test]
fn no_database_is_an_empty_snapshot_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let all = load_venue_settings(dir.path()).expect("absent is not an error");
    assert!(all.values().all(|v| v.rows().next().is_none()), "no setting row");
    assert_eq!(all, vike_secrets::venue_setting::seeded_venue_settings());
}

#[test]
fn rows_are_grouped_by_venue() {
    let dir = planted();
    vike_secrets::set_venue_setting_in_unjournalled(
        dir.path(),
        "polymarket",
        None,
        &PROXY_PORT,
        "11080",
    )
    .unwrap();
    vike_secrets::set_venue_setting_in_unjournalled(
        dir.path(),
        "ibkr",
        Some(vike_model::AccountTier::Demo),
        &VenueFieldName::normalised("host"),
        "<host>",
    )
    .unwrap();
    let all = load_venue_settings(dir.path()).unwrap();
    // Every addressed venue has an entry (its `venue_url` rows); only these two hold setting rows.
    let with_rows: Vec<&str> =
        all.iter().filter(|(_, v)| v.rows().next().is_some()).map(|(k, _)| k.as_str()).collect();
    assert_eq!(with_rows, vec!["ibkr", "polymarket"]);
    assert_eq!(all["polymarket"].get(SettingTier::Any, &PROXY_PORT), Some("11080"));
    let host = VenueFieldName::normalised("host");
    assert_eq!(all["ibkr"].get(SettingTier::Tier(AccountTier::Demo), &host), Some("<host>"));
    assert_eq!(all["ibkr"].venue(), "ibkr");
}

/// **No migration: a store keeps whatever case its rows are spelled in (every writer stores upper
/// case; hand-typed SQL may not), so the reader must answer every one.** Three rows planted VERBATIM
/// in a real store, one per case (upper; lower; mixed), each read back under its one name through
/// the loader every root calls.
#[test]
fn a_row_stored_in_each_case_reads_back_from_a_real_store() {
    let dir = planted();
    for (stored, value) in
        [("PROXY_HOST", "<host>"), ("proxy_port", "1081"), ("Socks_Proxy", "socks5h://h:1")]
    {
        vike_secrets::plant_venue_setting_for_test(dir.path(), "polymarket", None, stored, value)
            .expect("plant a row spelled as given");
    }
    let all = load_venue_settings(dir.path()).unwrap();
    let polymarket = &all["polymarket"];
    assert_eq!(polymarket.get(SettingTier::Any, &PROXY_HOST), Some("<host>"), "upper case");
    assert_eq!(polymarket.get(SettingTier::Any, &PROXY_PORT), Some("1081"), "lower case");
    assert_eq!(polymarket.get(SettingTier::Any, &SOCKS_PROXY), Some("socks5h://h:1"), "mixed case");
}

/// **A write updates the row the reader answers, whatever case that row is spelled in.** A store
/// holding `socks_proxy = A` (lower case, which only hand-typed SQL makes) is written `SOCKS_PROXY = B`:
/// the write reports `A` as the value it replaced, and the reader answers `B`, not the old row that
/// would otherwise sort after the new one and win.
#[test]
fn a_write_updates_a_row_stored_in_another_case() {
    let dir = planted();
    vike_secrets::plant_venue_setting_for_test(dir.path(), "polymarket", None, "socks_proxy", "A")
        .expect("plant a lower-case row");
    let previous = vike_secrets::set_venue_setting_in_unjournalled(
        dir.path(),
        "polymarket",
        None,
        &SOCKS_PROXY,
        "B",
    )
    .expect("write the field");
    assert_eq!(previous.as_deref(), Some("A"), "the write replaced the lower-case row's value");
    let all = load_venue_settings(dir.path()).unwrap();
    assert_eq!(
        all["polymarket"].get(SettingTier::Any, &SOCKS_PROXY),
        Some("B"),
        "the reader answers B"
    );
}

/// Every `venue_setting` write lands in the change journal, and a SECRET field's value does not.
#[test]
fn a_journalled_write_records_the_key_and_redacts_a_secret() {
    let dir = planted();
    let journal = || vike_secrets::ChangeStamp {
        actor: vike_change_journal::ChangeActor::cli("test"),
        process: vike_change_journal::ChangeProcess::new("test", 1, "0.0.0"),
        now_ms: 1,
    };
    let (previous, err) = vike_secrets::set_venue_setting_in(
        dir.path(),
        "polymarket",
        None,
        &SOCKS_PROXY,
        "socks5h://u:hunter2@h:1",
        true,
        journal(),
    )
    .unwrap();
    assert_eq!(previous, None);
    assert!(err.is_none());
    vike_secrets::set_venue_setting_in(
        dir.path(),
        "polymarket",
        None,
        &PROXY_HOST,
        "<host>",
        false,
        journal(),
    )
    .unwrap();

    let mut text = String::new();
    for entry in std::fs::read_dir(dir.path().join("state").join("changes")).unwrap().flatten() {
        text.push_str(&std::fs::read_to_string(entry.path()).unwrap());
    }
    assert!(text.contains("venue.polymarket.socks_proxy"), "{text}");
    assert!(text.contains("venue.polymarket.proxy_host") && text.contains("<host>"), "{text}");
    assert!(!text.contains("hunter2"), "a secret value reached the journal: {text}");
}

/// The journalled writer never brings a database into existence.
#[test]
fn a_journalled_write_refuses_a_box_with_no_database_and_creates_none() {
    let dir = tempfile::tempdir().unwrap();
    let journal = vike_secrets::ChangeStamp {
        actor: vike_change_journal::ChangeActor::cli("test"),
        process: vike_change_journal::ChangeProcess::new("test", 1, "0.0.0"),
        now_ms: 1,
    };
    let (e, journal_error) = *vike_secrets::set_venue_setting_in(
        dir.path(),
        "polymarket",
        None,
        &PROXY_HOST,
        "h",
        false,
        journal,
    )
    .expect_err("no database");
    assert_matches!(e.kind, vike_secrets::StoreErrorKind::NoDatabase, "{e}");
    assert!(journal_error.is_none(), "nothing beside a nonexistent database has a journal to open");
    assert!(!vike_secrets::db_path_in(dir.path()).exists(), "a database was created");
}

/// **A REFUSED write's OWN journal record can also fail to append, and that must not be silently
/// dropped either.** Regression guard for the shape `result.map(|previous| (previous,
/// journal_error))` used to have: it is a no-op on `Err`, so a refusal whose own journal record
/// also failed to write reported only the refusal, with no way for the caller to learn the ledger
/// did not record it either. Mirrors `crates/vike-trader/src/cmd/settings_write.rs`'s
/// `set_setting_journalled_within`, which already surfaces both halves for the settings-row case.
///
/// A venue OFF the roster is a REAL refusal `set_venue_setting_in_unjournalled` meets on its own (the row's
/// venue link resolves to no `venue` row, and `venue_id` is `NOT NULL`), reached here directly
/// rather than through `vike-trader`'s own pre-validation, exactly as this function's own doc says a
/// caller besides the CLI (the desktop) can. (It was `tier: Some("any")` until decision 0129 typed
/// the tier, which made that refusal unrepresentable.) The journal directory is a FILE, not a
/// directory, so the append attempt for THAT refusal fails too.
#[test]
fn a_refused_writes_own_journal_failure_is_also_surfaced() {
    let dir = planted();
    std::fs::create_dir_all(dir.path().join("state")).unwrap();
    std::fs::write(dir.path().join("state").join("changes"), b"not a directory").unwrap();
    let journal = vike_secrets::ChangeStamp {
        actor: vike_change_journal::ChangeActor::cli("test"),
        process: vike_change_journal::ChangeProcess::new("test", 1, "0.0.0"),
        now_ms: 1,
    };
    let (e, journal_error) = *vike_secrets::set_venue_setting_in(
        dir.path(),
        "not-a-venue",
        None,
        &PROXY_HOST,
        "h",
        false,
        journal,
    )
    .expect_err("a venue off the roster is refused by the underlying write");
    assert!(!matches!(e.kind, vike_secrets::StoreErrorKind::NoDatabase), "{e}");
    assert!(
        journal_error.is_some(),
        "the refusal's OWN journal record must be reported as failed too, not silently dropped"
    );
}

/// **A REFUSED venue write is itself journalled — as a refusal, naming the key, with a secret
/// field's value redacted.** The `Outcome::Refused` arm of the journalled writer had no test: the
/// only refusal case above never READS the journal (its journal is a file on purpose), and the Ok
/// case never refuses. A venue off the roster is the refusal `set_venue_setting_in_unjournalled` meets on its own;
/// the field is a declared SECRET one, so the attempted value must not reach the ledger even
/// though nothing was stored.
#[test]
fn a_refused_write_is_journalled_as_refused_with_a_secret_value_redacted() {
    const CANARY: &str = "socks5h://u:hunter2-canary@h:1";
    let dir = planted();
    let journal = vike_secrets::ChangeStamp {
        actor: vike_change_journal::ChangeActor::cli("test"),
        process: vike_change_journal::ChangeProcess::new("test", 1, "0.0.0"),
        now_ms: 1,
    };
    let (_refusal, journal_error) = *vike_secrets::set_venue_setting_in(
        dir.path(),
        "not-a-venue",
        None,
        &SOCKS_PROXY,
        CANARY,
        true,
        journal,
    )
    .expect_err("a venue off the roster is refused by the underlying write");
    assert!(journal_error.is_none(), "the journal is writable, so the refusal is recorded");

    let mut text = String::new();
    for entry in std::fs::read_dir(dir.path().join("state").join("changes")).unwrap().flatten() {
        text.push_str(&std::fs::read_to_string(entry.path()).unwrap());
    }
    assert_eq!(text.lines().count(), 1, "one refused attempt is one record: {text}");
    assert!(text.contains("refused"), "the record says the write was refused: {text}");
    assert!(text.contains("socks_proxy"), "…and names the key it was refused for: {text}");
    assert!(!text.contains("hunter2-canary"), "a secret value reached the journal: {text}");
    assert!(
        vike_secrets::venue_setting::load_venue_settings(dir.path())
            .unwrap()
            .get("polymarket")
            .is_none_or(|s| s.rows().next().is_none()),
        "a refused write stored nothing"
    );
}
