//! The gate on `vike_config::boot` — the startup disclosure a daemon logs after `vike_log::init`.
//!
//! The incident it answers is in `crates/vike-config/src/boot.rs`'s module doc: on the CI box the
//! project-root walk answered with an unrelated directory, the daemon loaded no policy and NO
//! CREDENTIALS, and every venue silently dropped to paper. Nothing was wrong with the code that
//! knew all of it; nothing rendered it.
//!
//! So the properties asserted here are the ones an operator reads the block FOR:
//!
//! 1. the settings DIRECTORY is always named, and its absence is named LOUDLY rather than by
//!    omission — `settings dir: NONE` is the whole diagnosis of the incident;
//! 2. every `policy.*` row appears whether or not anything set it — they are the risk ceilings;
//! 3. the CREDENTIAL STORE's presence is reported, and its permission finding with it;
//! 4. **no credential-shaped value is ever printed**, and no credential is ever READ to produce
//!    the block: [`the_banner_never_opens_the_database_either`] plants a store with a real-looking
//!    key and asserts neither the name nor the value appears anywhere in the output.
//!
//! There is one source (`docs/decisions/0086`): every non-default row is a `db` row,
//! unconditionally, and the block reports the ROWS that are actually in force, never a store-blind
//! resolution wearing their clothes.

use std::path::Path;

use vike_config::write::synthetic_seal;
use vike_config::{StoreLayer, boot_lines};
use vike_secrets::{SettingRow, StoredSettings};

#[path = "common/store_layer.rs"]
mod store_layer;
use store_layer::no_store;

/// The whole block as one string — every assertion below is about what an operator can read in it.
fn block(settings_dir: Option<&Path>) -> String {
    block_with(settings_dir, no_store(file!()))
}

/// [`block`] with an explicit store arm — the parameter the shipped disclosure carries.
fn block_with(settings_dir: Option<&Path>, source: StoreLayer<'_>) -> String {
    let lines: Vec<String> = boot_lines(settings_dir, source).into_iter().map(|l| l.text).collect();
    lines.join("\n")
}

/// The one `setting: <key> = …` line, or a panic naming the key.
///
/// Assertions go through this rather than through a whole-block `contains` of a rendered value:
/// how `toml` spells a float is that crate's business (`2` vs `2.0`), and a test that pins it is
/// testing the wrong thing while looking like it tests provenance.
fn setting(text: &str, key: &str) -> String {
    let needle = format!("setting: {key} = ");
    text.lines()
        .find(|l| l.starts_with(&needle))
        .unwrap_or_else(|| panic!("no `{needle}` line in:\n{text}"))
        .to_string()
}

/// The the CI box shape: a process whose walk found no project at all. Every downstream symptom is
/// silence, so this ONE line has to be loud — and it has to say why the venues went paper.
#[test]
fn no_settings_directory_is_reported_loudly_not_by_omission() {
    let text = block(None);
    assert!(text.contains("settings dir: NONE"), "{text}");
    assert!(text.contains("compiled-in default"), "{text}");
    assert!(text.contains("paper"), "the consequence must be named: {text}");
    assert!(text.contains("VIKE_SETTINGS_DIR"), "and the fix: {text}");
    // Nothing to look for, and it must not claim otherwise.
    assert!(text.contains("credential store: NOT LOOKED FOR"), "{text}");
    // …and it names what `secrets init` would create, a born-split store, never the pre-split file.
    let line = store_line(&text);
    assert!(line.contains("rows/settings.db and db/keys.db"), "{line}");
    assert!(!line.contains("vike.db"), "{line}");
}

/// The one `credential store:` disclosure line (not a `⚠` finding), or a panic.
fn store_line(text: &str) -> &str {
    text.lines()
        .find(|l| l.starts_with("credential store:") && !l.starts_with("credential store: ⚠"))
        .unwrap_or_else(|| panic!("no `credential store:` line in:\n{text}"))
}

/// A row value is attributed to the layer that set it — the provenance half, seen through this
/// renderer rather than through `config show`.
#[test]
fn a_set_value_names_the_layer_that_set_it() {
    let dir = tempfile::tempdir().unwrap();
    let rows = StoredSettings {
        settings: vec![
            SettingRow {
                section: "policy".into(),
                key: "leverage_max".into(),
                value: "2.0".into(),
            },
            SettingRow { section: "flags".into(), key: "reconcile".into(), value: "true".into() },
        ],
        ..Default::default()
    };

    let text = block_with(Some(dir.path()), StoreLayer::Rows { rows: &rows, adopted: None });

    let leverage = setting(&text, "policy.leverage_max");
    assert!(leverage.contains('2'), "the row's value: {leverage}");
    assert!(leverage.ends_with("[db]"), "attributed to the store: {leverage}");

    let reconcile = setting(&text, "flags.reconcile");
    assert!(reconcile.contains("true"), "the effective value: {reconcile}");
    assert!(reconcile.ends_with("[db]"), "attributed to the store: {reconcile}");
}

/// **Every `policy.*` row is printed even at its default**, while an untouched flag is not.
///
/// The ceilings are the reason a daemon logs anything at all here; the flags are 27 rows of noise
/// nobody reads. The tally line is what keeps the omission honest.
#[test]
fn the_risk_ceilings_are_always_printed_and_the_rest_are_counted() {
    let dir = tempfile::tempdir().unwrap();
    let text = block(Some(dir.path()));

    for ceiling in [
        "policy.leverage_max",
        "policy.order_value_max",
        "policy.market_slippage",
        "policy.halt_admit",
    ] {
        assert!(setting(&text, ceiling).ends_with("[default]"), "{ceiling}: {text}");
    }
    assert!(
        !text.contains("setting: flags.reconcile"),
        "an untouched flag is counted, not printed: {text}"
    );
    assert!(text.contains("at their compiled-in default"), "{text}");
    assert!(text.contains("vike-trader config show"), "the full dump must be pointed at: {text}");
}

/// An unset `Option` reads `<unset>`, never an empty value or a missing row — the two look the same
/// in a log and mean different things.
#[test]
fn an_unset_ceiling_reads_unset() {
    let dir = tempfile::tempdir().unwrap();
    let text = block(Some(dir.path()));
    assert_eq!(
        setting(&text, "policy.order_value_max"),
        "setting: policy.order_value_max = <unset> [default]"
    );
    // ⚠ The leverage ceiling too: it was `1.0 [default]` while it was a number nobody enforced, and
    // reading `1.0` on a box that never wrote the row would now read as a 1x CAP that does not
    // exist. Absent is NO ceiling, and the boot block says so with the same word as its siblings.
    assert_eq!(
        setting(&text, "policy.leverage_max"),
        "setting: policy.leverage_max = <unset> [default]"
    );
}

/// The fact that was invisible: is there a credential store in the settings directory?
#[test]
fn the_credential_store_is_reported_present_or_absent() {
    let dir = tempfile::tempdir().unwrap();

    let absent = block(Some(dir.path()));
    assert!(absent.contains("credential store:"), "{absent}");
    assert!(absent.contains("ABSENT"), "{absent}");
    assert!(absent.contains("no account is running"), "the consequence: {absent}");
    // The files `secrets init` creates (a store is born split), never the pre-split `vike.db`.
    let born = format!(
        "{} ABSENT + {} ABSENT",
        vike_secrets::split_db_path_in(dir.path()).display(),
        vike_secrets::keys_db_path_in(dir.path()).display()
    );
    let line = store_line(&absent);
    assert!(line.contains(&born), "{line}\nwanted: {born}");
    assert!(!line.contains("vike.db"), "{line}");

    // The store is the settings DATABASE.
    plant_database(dir.path());
    let present = block(Some(dir.path()));
    assert!(present.contains("credential store:"), "{present}");
    assert!(present.contains("PRESENT"), "{present}");
}

/// A settings key whose LEAF is credential-shaped is redacted by shape, not by an allowlist.
///
/// No settings field is credential-shaped today, so this asserts the mechanism on the boundary the
/// model would cross: the shapes come from `vike_config::redact`, which `vike-trader config show`
/// shares, and the day a `bot_token` field lands both surfaces already hide it.
#[test]
fn the_redaction_shapes_cover_a_credential_shaped_settings_key() {
    assert!(vike_config::is_secret_key("config.bot_token"));
    assert!(vike_config::is_secret_key("preferences.api_key"));
    assert!(!vike_config::is_secret_key("policy.order_value_max"));
    // …and the model really is clean today, so the check above is insurance rather than dead code.
    let dir = tempfile::tempdir().unwrap();
    let description = vike_config::describe(Some(dir.path())).unwrap();
    assert!(
        description.rows.iter().all(|r| !vike_config::is_secret_key(&r.key)),
        "a settings field is now credential-shaped — the redaction above stops being insurance"
    );
}

/// A load failure is a LINE, never a panic. `vike-recorder` is the reason: this is the first (and
/// only) loader in that process, and a disclosure that could stop a recorder from starting would be
/// a strictly worse trade than the silence it replaces.
///
/// A bad ROW is MARKED (`Settings::seal_refusal`), never a hard `Err` (see
/// `crate::mirror::apply_rows`'s own doc for why). The one load failure this loader can still raise
/// is the removed per-project override file (`<project>/vike.toml`, an independently-decided
/// refusal — see `crate::removed`), which is what this fixture drives.
#[test]
fn a_present_removed_project_file_is_reported_and_does_not_panic() {
    let project = tempfile::tempdir().unwrap();
    let settings_dir = project.path().join("settings");
    std::fs::create_dir(&settings_dir).unwrap();
    std::fs::write(
        project.path().join(vike_config::REMOVED_PROJECT_FILE),
        "[config]\nlog_dir = \"/from/project\"\n",
    )
    .unwrap();

    let text = block(Some(&settings_dir));
    assert!(text.contains("settings: COULD NOT BE LOADED"), "{text}");
    assert!(text.contains("compiled-in defaults"), "{text}");
    // The store half still runs: a load failure must not take the credential disclosure with it.
    assert!(text.contains("credential store:"), "{text}");
}

/// The tally line's two numbers are the real sums over `describe`'s rows, not just a line whose
/// shape looks right. An operator reading "N set by the settings database, M at their compiled-in
/// default" is trusting those are actual counts.
#[test]
fn the_tally_counts_are_exact() {
    let dir = tempfile::tempdir().unwrap();
    let rows = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "leverage_max".into(),
            value: "2.0".into(),
        }],
        ..Default::default()
    };
    let arm = StoreLayer::Rows { rows: &rows, adopted: None };

    let description = vike_config::describe_with_source(Some(dir.path()), arm).unwrap();
    let configured =
        description.rows.iter().filter(|r| r.origin != vike_config::Origin::Default).count();
    let defaulted = description.rows.len() - configured;
    assert_eq!(configured, 1, "the one row value counts: {configured}");
    assert!(defaulted > 0, "most rows are still default in this fixture: {defaulted}");

    let text = block_with(Some(dir.path()), arm);
    let expected = format!(
        "settings: {configured} set by the settings database, {defaulted} at their compiled-in \
         default"
    );
    assert!(text.contains(&expected), "{text}\nwanted substring: {expected}");
}

/// The store's stat-only permission finding actually reaches the block, not just the mode itself.
#[cfg(unix)]
#[test]
fn an_exposed_store_permission_is_reported_as_a_finding() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    // Asked of the DATABASE, the one store.
    let store = plant_database(dir.path());
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o644)).unwrap();

    let text = block(Some(dir.path()));
    assert!(text.contains("credential store: ⚠"), "{text}");
    assert!(text.contains("chmod 600"), "the fix must be named: {text}");
    assert!(text.contains("0644"), "the offending mode must be named: {text}");

    // …and tightening it to owner-only makes the finding go away.
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o600)).unwrap();
    let clean = block(Some(dir.path()));
    assert!(!clean.contains("chmod 600"), "an owner-only store must not warn: {clean}");
}

/// Plant a settings database where the real one lives, so `vike_secrets::database_present`'s
/// `is_file` answers yes. Its CONTENT is irrelevant to every probe under test — all of them are
/// stat-only, which is the property `the_banner_never_opens_the_database_either` pins.
fn plant_database(dir: &std::path::Path) -> std::path::PathBuf {
    let db = vike_secrets::db_path_in(dir);
    std::fs::create_dir_all(db.parent().expect("the db lives in a directory")).unwrap();
    std::fs::write(&db, b"not a real sqlite file, and nothing here opens it").unwrap();
    db
}

/// ⚠ **THE BANNER MUST NAME THE STORE THAT ANSWERS, and that is the DATABASE.**
#[test]
fn the_store_line_names_the_database() {
    let dir = tempfile::tempdir().unwrap();
    plant_database(dir.path());

    let text = block(Some(dir.path()));
    let line = text
        .lines()
        .find(|l| l.starts_with("credential store:") && l.contains("PRESENT"))
        .expect("a store line");
    assert!(line.contains("vike.db"), "the line must name the DATABASE: {line}");
    assert!(line.contains("only credential store"), "…and say it is the only store: {line}");
}

/// A planted SPLIT store (both files): stat-only, so the bytes are irrelevant.
fn plant_split(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let (rows, keys) = (vike_secrets::split_db_path_in(dir), vike_secrets::keys_db_path_in(dir));
    for file in [&rows, &keys] {
        std::fs::create_dir_all(file.parent().expect("a store file lives in a directory")).unwrap();
        std::fs::write(file, b"not a real sqlite file, and nothing here opens it").unwrap();
    }
    (rows, keys)
}

/// **A split store's line names both of its files**, `rows/settings.db` + `db/keys.db`, and no `vike.db`.
#[test]
fn the_store_line_names_both_files_of_a_split_store() {
    let dir = tempfile::tempdir().unwrap();
    let (rows, keys) = plant_split(dir.path());

    let text = block(Some(dir.path()));
    let line = store_line(&text);
    let both = format!("{} PRESENT + {} PRESENT", rows.display(), keys.display());
    assert!(line.contains(&both), "{line}\nwanted: {both}");
    assert!(!line.contains("vike.db"), "{line}");

    // Each file carries its OWN presence: a split store that lost its `keys.db` never reads as both present.
    std::fs::remove_file(&keys).unwrap();
    let text = block(Some(dir.path()));
    let line = store_line(&text);
    let one = format!("{} PRESENT + {} ABSENT", rows.display(), keys.display());
    assert!(line.contains(&one), "{line}\nwanted: {one}");
}

/// **An orphan `keys.db` (its `settings.db` lost) is the store's refusal, never "ABSENT, `secrets init` creates it"**:
/// the line names the cure, and its exposure is still asked — it is every venue key.
#[test]
fn an_orphan_keys_db_is_reported_as_the_missing_settings_db() {
    let dir = tempfile::tempdir().unwrap();
    let (rows, keys) = plant_split(dir.path());
    std::fs::remove_file(&rows).unwrap();
    assert!(keys.is_file());

    let text = block(Some(dir.path()));
    let line = store_line(&text);
    assert!(line.contains("MISSING"), "{line}");
    assert!(line.contains("settings/db/backups/"), "the cure must be named: {line}");
    assert!(!line.contains("secrets init"), "a creation refuses here: {line}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o644)).unwrap();
        let text = block(Some(dir.path()));
        let fix = format!("chmod 600 {}", keys.display());
        assert!(text.contains("credential store: ⚠"), "{text}");
        assert!(text.contains(&fix), "the orphan keys.db's fix must be named: {text}");
    }
}

/// **A split store's 0644 `keys.db` — every venue key — reaches the block**, beside an owner-only `settings.db`.
#[cfg(unix)]
#[test]
fn an_exposed_keys_db_is_reported_as_a_finding() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (rows, keys) = plant_split(dir.path());
    std::fs::set_permissions(&rows, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o644)).unwrap();

    let text = block(Some(dir.path()));
    let fix = format!("chmod 600 {}", keys.display());
    assert!(text.contains("credential store: ⚠"), "{text}");
    assert!(text.contains(&fix), "the keys.db fix must be named: {text}");
}

/// ⚠ **The stat-only rule survives the change**, and this asserts it on the DATABASE path rather
/// than trusting that the new branch kept it. A value planted in the file the banner now names must
/// not reach a log line.
#[test]
fn the_banner_never_opens_the_database_either() {
    const VALUE: &str = "s3cr3t-value-that-must-never-be-logged";
    let dir = tempfile::tempdir().unwrap();
    let db = plant_database(dir.path());
    std::fs::write(&db, format!("ACME_LIVE_API_KEY={VALUE}\n")).unwrap();

    let text = block(Some(dir.path()));
    assert!(!text.contains(VALUE), "a credential VALUE reached the boot block: {text}");
    assert!(!text.contains("ACME_LIVE_API_KEY"), "a credential NAME reached it: {text}");
}

// ------------------------------------------------------------------------------------------------
// THE BLOCK DESCRIBES THE RESOLUTION THIS PROCESS IS RUNNING ON
// ------------------------------------------------------------------------------------------------

/// **The rows really are what the block reports — a live ceiling, attributed to the store.**
///
/// ⚠ A store-blind `describe` would credit nothing for a value the rows supplied; this asserts
/// directly that the block reports the rows, unconditionally.
#[test]
fn the_block_reports_the_rows_in_force_not_compiled_in_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let rows = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "order_value_max".into(),
            value: "100.0".into(),
        }],
        ..Default::default()
    };
    let sealed = synthetic_seal(&rows);
    let arm = StoreLayer::Rows { rows: &rows, adopted: Some(&sealed) };

    let text = block_with(Some(dir.path()), arm);

    // The ceiling the daemon is really enforcing, attributed to the layer that really set it.
    let ceiling = setting(&text, "policy.order_value_max");
    assert!(ceiling.contains("100"), "the ROW's value, not the compiled-in default: {ceiling}");
    assert!(ceiling.ends_with("[db]"), "attributed to the rows: {ceiling}");
    assert!(
        !ceiling.contains("<unset>"),
        "this is the exact line a live order-signing daemon would have announced as UNCAPPED while \
         enforcing 100.0: {ceiling}"
    );

    // …and no per-venue arming line: an account's tier is its `account` row, which this block does
    // not read (the `venue_mounted` journal names what each account actually mounted at).
    assert!(
        !text.contains("policy.venues"),
        "the settings rows state no venue ceiling any more, so the block must not print one: {text}"
    );
}
