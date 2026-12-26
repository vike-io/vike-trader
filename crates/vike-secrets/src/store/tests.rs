use super::*;

fn sample() -> CredentialMap {
    let mut m = BTreeMap::new();
    m.insert("ACME_LIVE_API_KEY".to_string(), "key-abcd".to_string());
    m.insert("ACME_LIVE_API_SECRET".to_string(), "sup3r-s3cr3t".to_string());
    CredentialMap::new(m)
}

/// A file holding `value` — the bytes the two permission probes below stat and must never print.
#[cfg(unix)]
fn put(path: &Path, value: &str) {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(path, value).unwrap();
}

fn value(r: &CredentialRead) -> String {
    r.secrets.clone().into_map().get("ACME_LIVE_API_KEY").cloned().unwrap_or_default()
}

#[test]
fn debug_shows_key_names_but_never_a_value() {
    let shown = format!("{:?}", sample());
    assert!(shown.contains("ACME_LIVE_API_KEY=***"));
    assert!(shown.contains("2 entries"));
    assert!(!shown.contains("sup3r-s3cr3t"));
    assert!(!shown.contains("key-abcd"));
}

#[test]
fn debug_of_an_empty_map_is_harmless() {
    assert_eq!(format!("{:?}", CredentialMap::default()), "CredentialMap(0 entries: [])");
}

/// Bring a settings database into existence the one way that is allowed — `secrets init`'s
/// parameter — so a test can exercise the arm that answers.
fn plant_store(settings: &Path) {
    crate::create_store(Some(settings.to_str().expect("utf-8 tempdir")))
        .expect("secrets init creates the empty store");
}

/// The handle over `settings`, unscoped — what every read in this module asks.
fn store_in(settings: &Path) -> CredentialStore {
    CredentialStore::open(Some(StoreLocation::new(settings)), CredentialScope::Full)
}

/// The handle a root that runs no boot opens: the walk's (or the override's) directory.
fn store_from(override_dir: Option<&str>) -> CredentialStore {
    CredentialStore::open(
        Some(StoreLocation::new(crate::workspace_settings_dir_from(override_dir))),
        CredentialScope::Full,
    )
}

fn write_one(settings: &Path, value: &str) -> std::io::Result<StoreBackend> {
    save_credentials_to_store_unjournalled(
        settings,
        crate::db::StoreTable::Credential,
        &[("ACME_LIVE_API_KEY".to_string(), value.to_string())],
        crate::CredentialUpsertIntent::Add,
    )
}

/// **A box with NO database: an empty map, [`CredentialSource::None`] — the live gate — and nothing else.**
#[test]
fn no_store_at_all_is_an_empty_map_not_an_error() {
    let d = tempfile::tempdir().unwrap();
    let settings = d.path().join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    let r = store_in(&settings).read_all().unwrap();
    assert!(r.secrets.is_empty());
    assert_eq!(r.source, CredentialSource::None);
    assert_eq!(r.warning, None);
    assert_eq!(r.health, StoreHealth::Readable);
    // …and a handle opened over NO location answers the same, never an error.
    let none = CredentialStore::open(None, CredentialScope::Full).read_all().unwrap();
    assert!(none.secrets.is_empty());
    assert_eq!(none.source, CredentialSource::None);
    // The account-addressed reads answer the live gate the same way: an EMPTY book, no field.
    let store = store_in(&settings);
    assert_eq!(
        store.credential_registry().expect("no store reads an empty book, never an error"),
        crate::account_credentials::CredentialRegistry::new()
    );
    let field = store
        .account_field(
            "binance",
            &vike_model::accounts::account_keys::AccountLabel::Default,
            vike_model::AccountTier::Demo,
            "API_KEY",
        )
        .expect("no store reads no field, never an error");
    assert!(field.is_none(), "no store holds no account's field");
    // Every other read of the handle answers its own empty value the same way.
    let present = store
        .account_field_present(
            "binance",
            &vike_model::accounts::account_keys::AccountLabel::Default,
            vike_model::AccountTier::Demo,
            "API_KEY",
        )
        .unwrap();
    assert!(!present, "no store holds a present field");
    assert_eq!(
        store.credential_registry_for(None, "binance").unwrap(),
        crate::account_credentials::CredentialRegistry::new()
    );
    assert!(store.deployment_names().unwrap().is_empty());
    assert!(store.watch().unwrap().is_none(), "no store, nothing to watch");
    let keys = CredentialKeyScope::of(["ACME_DEMO_API_KEY"]);
    assert_eq!(store.read(&keys).unwrap().source, CredentialSource::None);
    assert!(store.present_names(&keys).unwrap().is_empty());
    assert!(matches!(store.accounts().unwrap(), crate::db::AccountRows::Unanswerable(_)));
    assert!(store.account_keys().unwrap().is_none());
    assert_eq!(store.hub_keys(|_| true).unwrap().source, CredentialSource::None);
}

/// **A WRITE with no database is REFUSED and lands nowhere** — no database is created, so a key
/// cannot vanish into a store nobody asked for.
#[test]
fn a_write_with_no_database_is_refused_and_creates_nothing() {
    let d = tempfile::tempdir().unwrap();
    let settings = d.path().join("settings");
    std::fs::create_dir_all(&settings).unwrap();

    let e = write_one(&settings, "nowhere-at-all").expect_err("no store, no write");
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
    let msg = e.to_string();
    assert!(msg.contains("secrets init"), "the refusal must name the way in: {msg}");
    assert!(!msg.contains("nowhere-at-all"), "a refusal must never echo the value: {msg}");
    assert!(!crate::db_path_in(&settings).exists(), "no database may be created");
}

/// A credential is ONE line — refused before any store is touched.
#[test]
fn a_multiline_value_is_refused_first() {
    let e = journal::refuse_multiline(&[("K".to_string(), "a\nb".to_string())]).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
    assert!(journal::refuse_multiline(&[("K".to_string(), "ab".to_string())]).is_ok());
}

/// **A store that EXISTS and cannot be opened is an ERROR, never a silent empty map.**
///
/// A file of non-database bytes where the database should be: `database_present` finds a file, so
/// the backend says there IS a store, and the open must then fail out loud rather than read as
/// "not configured" — the conflation the live gate must never wear.
#[test]
fn an_unreadable_store_errors_instead_of_reporting_no_credentials() {
    let d = tempfile::tempdir().unwrap();
    let settings = d.path().join("settings");
    let db = crate::db_path_in(&settings);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, b"this is not a sqlite database, and it is not empty either").unwrap();

    let store = store_in(&settings);
    store.read_all().expect_err("an unopenable store must not read as `not configured`");
    // Every read of the handle is loud the same way: none folds the error into an empty answer.
    let keys = CredentialKeyScope::of(["ACME_DEMO_API_KEY"]);
    store.read(&keys).expect_err("the scoped read is loud too");
    store.present_names(&keys).expect_err("the presence read is loud too");
    store.accounts().expect_err("the account read is loud too");
    store.account_keys().expect_err("the account-key read is loud too");
    store.credential_registry().expect_err("the credential-book read is loud too");
    store
        .account_field(
            "binance",
            &vike_model::accounts::account_keys::AccountLabel::Default,
            vike_model::AccountTier::Demo,
            "API_KEY",
        )
        .expect_err("the one-field read is loud too");
    store
        .account_field_present(
            "binance",
            &vike_model::accounts::account_keys::AccountLabel::Default,
            vike_model::AccountTier::Demo,
            "API_KEY",
        )
        .expect_err("the one-field presence read is loud too");
    store.credential_registry_for(None, "binance").expect_err("the one-account book is loud too");
    store.deployment_names().expect_err("the deployment-name read is loud too");
    store.watch().expect_err("the watcher is loud too");
    store.hub_keys(|_| true).expect_err("the hub-key read is loud too");
}

/// The project entry point resolves through the settings-directory override, with no
/// environment read anywhere in this crate.
#[test]
fn the_project_entry_point_honours_an_explicit_settings_dir() {
    let d = tempfile::tempdir().unwrap();
    let settings = d.path().join("settings");
    plant_store(&settings);
    write_one(&settings, "deployed").unwrap();

    let r = store_from(settings.to_str()).read_all().unwrap();
    assert_eq!(r.source, CredentialSource::Database(crate::db_path_in(&settings)));
    assert_eq!(value(&r), "deployed");

    // …and a blank override falls through to the walk rather than resolving to `""`.
    assert_eq!(store_from(Some("  ")), store_from(None));
}

/// Two projects, two stores, one process — no global state is involved in pointing at either.
#[test]
fn two_stores_coexist_in_one_process() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (a.path(), b.path());
    plant_store(a);
    plant_store(b);
    write_one(a, "first").unwrap();
    write_one(b, "second").unwrap();

    assert_eq!(value(&store_in(a).read_all().unwrap()), "first");
    assert_eq!(value(&store_in(b).read_all().unwrap()), "second");
}

/// **The permission probe fires on a too-open path and not on 0600** — asked directly, because it
/// is a stat that never opens the file (what `vike-trader secrets path` and `config check` rely on).
///
/// `0o640` (group-readable) and `0o604` (other-readable) are the two shapes a `cp` or a shared
/// deploy actually produces; `0o620` proves the check is not read-only — a group-WRITABLE store
/// lets somebody substitute the keys an order is signed with.
#[cfg(unix)]
#[test]
fn a_group_or_world_accessible_store_warns() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("vike.db");
    put(&store, "s3cr3t-key-material");

    for mode in [0o644u32, 0o640, 0o604, 0o620, 0o666] {
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(mode)).unwrap();
        let Some(w) = permission_warning(&store) else { panic!("mode {mode:04o} must warn") };
        assert_eq!(w.findings, vec![(store.clone(), StorePermissionFinding::ExposedMode(mode))]);
        let msg = w.to_string();
        assert!(msg.contains("chmod 600"), "the warning must say how to fix it: {msg}");
        // Group bits may be an ACL mask (a named grant), which that chmod would revoke: said, only then.
        assert_eq!(msg.contains("getfacl"), mode & 0o070 != 0, "{mode:04o}: {msg}");
        assert!(
            !msg.contains("s3cr3t-key-material"),
            "the warning must never print a credential VALUE"
        );
    }

    // …and 0600 is silent.
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(permission_warning(&store), None, "an owner-only store must not warn");
}

/// **A SYMLINKED store is reported — and the check is the one that can see it.**
///
/// The stat is `symlink_metadata`, so the indirection is visible; the reported mode is the
/// FOLLOWED target's, masked to the permission bits (a sweep that replaced the `& 0o777` mask with
/// `|` or `^` once left every message-only assertion green).
#[cfg(unix)]
#[test]
fn a_symlinked_store_is_reported_even_when_the_file_it_points_at_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let real = d.path().join("shared-vike.db");
    put(&real, "s3cr3t-key-material");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = d.path().join("vike.db");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let w = permission_warning(&link)
        .expect("a symlinked credential store must be reported, whatever its target's mode");
    assert_eq!(
        w.findings,
        vec![(
            link.clone(),
            StorePermissionFinding::Symlink {
                target: Some(real.clone()),
                target_mode: Some(0o600)
            }
        )],
        "the reported mode is the target's, masked to the permission bits"
    );
    let msg = w.to_string();
    assert!(msg.to_lowercase().contains("symlink"), "{msg}");
    assert!(msg.contains(&real.display().to_string()), "{msg}");
    assert!(!msg.contains("s3cr3t-key-material"), "{msg}");
}

/// **A split store's finding covers `db/keys.db`, the file holding every venue key**: asked of `db_path_in`'s
/// answer (`rows/settings.db`), as every caller asks it. A 0644 `keys.db` beside an owner-only `settings.db` once
/// warned nowhere; now it warns, and both files exposed are both named, in layout order.
#[cfg(unix)]
#[test]
fn a_split_stores_exposed_keys_db_warns() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let (rows, keys) = (crate::split_db_path_in(d.path()), crate::keys_db_path_in(d.path()));
    put(&rows, "rows");
    put(&keys, "s3cr3t-key-material");
    let chmod = |p: &Path, mode| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    chmod(&rows, 0o600);
    chmod(&keys, 0o644);
    let db = crate::db_path_in(d.path());
    assert_eq!(db, rows, "premise: the layout's answer is the split store's settings.db");

    let w = permission_warning(&db).expect("a 0644 keys.db must warn");
    assert_eq!(w.findings, vec![(keys.clone(), StorePermissionFinding::ExposedMode(0o644))]);
    let msg = w.to_string();
    assert!(msg.contains(&format!("chmod 600 {}", keys.display())), "{msg}");
    // The file holding the key values is the one called plaintext credentials.
    let plaintext = format!("{} holds live venue credentials in PLAINTEXT", keys.display());
    assert!(msg.contains(&plaintext), "{msg}");
    // secret-absent: the finding never quotes a stored value
    assert!(!msg.contains("s3cr3t-key-material"), "{msg}");

    chmod(&rows, 0o640);
    let both = permission_warning(&db).expect("both files exposed");
    assert_eq!(
        both.findings,
        vec![
            (rows.clone(), StorePermissionFinding::ExposedMode(0o640)),
            (keys.clone(), StorePermissionFinding::ExposedMode(0o644)),
        ]
    );
    assert!(!both.to_string().contains('\n'), "one line: {both}");
    let msg = both.to_string();
    assert!(msg.contains(&plaintext), "{msg}");
    // Both files hold plaintext credentials, each its own: one PLAINTEXT per file.
    assert_eq!(msg.matches("PLAINTEXT").count(), 2, "{msg}");

    // `settings.db` alone exposed: named, and worded as what it holds — the deployment's own credentials.
    chmod(&keys, 0o600);
    let w = permission_warning(&db).expect("a 0640 settings.db warns");
    assert_eq!(w.findings, vec![(rows.clone(), StorePermissionFinding::ExposedMode(0o640))]);
    let msg = w.to_string();
    let rows_words = format!(
        "{} holds the accounts, settings and access keys, and the deployment's own credentials in PLAINTEXT \
         (the archive download keys, alert webhooks, bot tokens, data-provider API keys; the venue key values \
         are in keys.db) and is readable beyond its owner (mode 0640); run `chmod 600 {}`",
        rows.display(),
        rows.display()
    );
    assert!(msg.starts_with(&rows_words), "{msg}\nwanted: {rows_words}");

    chmod(&rows, 0o600);
    chmod(&keys, 0o600);
    assert_eq!(permission_warning(&db), None, "an owner-only split store must not warn");
}

/// **A SYMLINKED `keys.db` is reported** beside an owner-only, regular `settings.db`, with its target and the
/// target's mode.
#[cfg(unix)]
#[test]
fn a_split_stores_symlinked_keys_db_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let (rows, keys) = (crate::split_db_path_in(d.path()), crate::keys_db_path_in(d.path()));
    put(&rows, "rows");
    std::fs::set_permissions(&rows, std::fs::Permissions::from_mode(0o600)).unwrap();
    let real = d.path().join("elsewhere-keys.db");
    put(&real, "s3cr3t-key-material");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::create_dir_all(keys.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &keys).unwrap();

    let w =
        permission_warning(&crate::db_path_in(d.path())).expect("a symlinked keys.db is reported");
    assert_eq!(
        w.findings,
        vec![(
            keys.clone(),
            StorePermissionFinding::Symlink {
                target: Some(real.clone()),
                target_mode: Some(0o600)
            }
        )]
    );
    let msg = w.to_string();
    assert!(msg.contains(&real.display().to_string()), "{msg}");
    assert!(msg.contains("which holds live venue credentials in PLAINTEXT"), "{msg}");
}

/// **A frozen `db/vike.db` left beside a split store is reported AS that copy**: it holds every key of the split day
/// in plaintext, so an exposed one is a finding even when the live pair is owner-only, worded so nobody takes it for
/// the live store. (No `vike.db`, the born-split case, is the `None` at the end of
/// `a_split_stores_exposed_keys_db_warns`.)
#[cfg(unix)]
#[test]
fn a_frozen_vike_db_beside_a_split_store_is_reported_as_the_frozen_copy() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let legacy = crate::legacy_db_path_in(d.path());
    for (file, mode) in [
        (crate::split_db_path_in(d.path()), 0o600),
        (crate::keys_db_path_in(d.path()), 0o600),
        (legacy.clone(), 0o640),
    ] {
        put(&file, "s3cr3t-key-material");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    let w = permission_warning(&crate::db_path_in(d.path())).expect("an exposed frozen copy warns");
    assert!(w.findings.is_empty(), "the live pair is owner-only: {w:?}");
    assert_eq!(w.frozen_copy, Some((legacy.clone(), StorePermissionFinding::ExposedMode(0o640))));
    let msg = w.to_string();
    assert!(msg.starts_with("the FROZEN pre-split copy of the store"), "{msg}");
    assert!(msg.contains(&format!("chmod 600 {}", legacy.display())), "{msg}");
    let words =
        format!("{} holds every venue credential of the split day in PLAINTEXT", legacy.display());
    assert!(msg.contains(&words), "{msg}");
    // secret-absent: the finding never quotes a stored value
    assert!(!msg.contains("s3cr3t-key-material"), "{msg}");
}

/// **Before the split the store is `db/vike.db` alone, and its finding is unchanged**: that one file's mode.
#[cfg(unix)]
#[test]
fn a_pre_split_store_is_asked_of_vike_db_alone() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let legacy = crate::legacy_db_path_in(d.path());
    put(&legacy, "s3cr3t-key-material");
    std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o644)).unwrap();
    let db = crate::db_path_in(d.path());
    assert_eq!(db, legacy, "premise: no split store here");

    let w = permission_warning(&db).expect("a 0644 vike.db warns");
    assert_eq!(w.findings, vec![(legacy.clone(), StorePermissionFinding::ExposedMode(0o644))]);
    assert_eq!(
        w.frozen_copy, None,
        "before the split vike.db IS the live store, never a frozen copy"
    );
    let words = format!("{} holds live venue credentials in PLAINTEXT", legacy.display());
    assert!(w.to_string().contains(&words), "{w}");
    std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(permission_warning(&db), None);
}

/// **A smoke whose `VIKE_SETTINGS_DIR` NAMES a directory holding no settings database refuses,
/// naming the path it looked at**, where it once read an absent store and self-skipped (2026-11-23:
/// a shell-rewritten path made the IBKR smoke print `skip: no demo ibkr account`). The refusal only
/// stats: the directory stays empty. Unset or blank, the smoke opens the walk's store as before.
#[cfg(feature = "test-support")]
#[test]
fn a_smoke_refuses_a_named_settings_directory_that_holds_no_database() {
    use super::smoke::smoke_store_from;
    let d = tempfile::tempdir().unwrap();
    let named = d.path().to_str().expect("utf-8 tempdir");
    assert_eq!(
        smoke_store_from(None, Some(named)),
        Err(format!(
            "VIKE_SETTINGS_DIR names {}, which holds no settings store (neither rows/settings.db \
             nor db/vike.db is there): a smoke refuses rather than skip as if the store held no \
             credentials. Point VIKE_SETTINGS_DIR at the settings directory holding \
             rows/settings.db (db/vike.db before the split), or unset it to read the project of \
             the working directory",
            d.path().display()
        ))
    );
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0, "the refusal created nothing");

    plant_store(d.path());
    assert_eq!(smoke_store_from(None, Some(named)), Ok(store_in(d.path())));
    assert_eq!(smoke_store_from(None, None), Ok(store_from(None)));
    assert_eq!(smoke_store_from(None, Some("  ")), Ok(store_from(None)));
    assert_eq!(
        smoke_store_from(Some("yes"), Some(named)),
        Err(CredentialScopeError { value: "yes".to_string() }.to_string())
    );
}
