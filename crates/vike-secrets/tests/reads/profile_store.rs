//! **The profile store's own mechanics** — the half of 0057 Phase 3 that touches a real database.
//!
//! The PURE half (the arming-outcome preservation proof, the explicit primary, the #1866 refusal
//! vocabulary, the body round trip) lives in `crates/vike-tradehub/tests/daemon/profile_rows.rs`,
//! because it needs `ProfileDaemon` and that type is one crate up. What is here is everything a
//! `vike.db` on disk has to be true of:
//!
//! * **absence, no-tables and empty all answer the same** — the arming-preservation property at the
//!   read layer, and the reason a box that never migrates cannot be changed by this landing;
//! * **storing a BODY does not select one**, and re-storing a body does not deselect the live
//!   profile;
//! * **a write REFUSES to create the store**, which is a live-gate refusal rather than tidiness;
//! * **the read works with `settings/db` READ-ONLY** — the shape `ProtectSystem=strict` with
//!   `ReadWritePaths=settings/state` puts the deployed daemon in, so 0057's *"the entire READ half
//!   of this migration is reachable today with no unit change whatsoever"* is checked and not
//!   assumed;
//! * **a write from inside that same shape does not succeed** — the runtime half of *who may write*.
//!   The source half is `crates/vike-ops/tests/settings_secrets/profile_writer_gate.rs`.
//!
//! The store is built the way a real box builds one: `vike_secrets::create_store` and then the
//! account and credential writers, because a profile write may not bring a database into
//! existence and a test that reached around that would be testing a path production does not have.

use std::assert_matches;
use std::collections::BTreeMap;

use vike_secrets::profile_store::{
    MountPrimary, MountRow, ProfileKind, ProfileOperatorWrite, ProfileRecord, ProfileRecorderBody,
    ProfileRecorderRow, ProfileRecorderSubscriptionRow, ProfileRow, ProfileStoreError, ProfileTxn,
    clear_active, delete_profile, edit_profiles, read_profiles, render_recorder_toml, set_active,
    store_profile, toml_string_array, update_profile,
};

use crate::support::Fixture;

/// **The asset-class vocabulary a production caller passes** (`vike_model::AssetClass::
/// SQL_WORDS`), spelled here BY CHOICE. ⚠ The reason this used to give — *"because this crate
/// cannot link the crate that owns it — the same seam, and the same reason, as `classify` below"* —
/// is false on both halves since
/// `docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md` (accepted
/// 2026-09-20): `vike-model` is a normal dependency of this crate, so a test target can name
/// `AssetClass` outright, and `classify`'s seam rests on a rank-25 bound this one never had.
/// `vike_secrets::profile_store::profile_ddl`'s doc carries the ruling on why the parameter stays
/// regardless. The two `classify` copies the old sentence grouped this with are gone with the
/// credential-name classifier itself (decision 0156 item 6).
///
/// ⚠ **This copy is not an authority and must never become one.** It is a FIXTURE: these tests
/// exercise the schema mechanism (`NOT NULL`, the `CHECK`, the round trip), not the vocabulary. The
/// cross-crate pin — that the words the DDL is rendered from really are the enum's — lives in
/// `crates/vike-tradehub/tests/daemon/profile_rows.rs`, and that is where a drift between them
/// fails. ⚠ It used to be sited there as *the one place that can see both crates*; since 0072
/// this crate can see both too, and the pin's surviving reason is that it is the one place that
/// can see the enum and the production SUPPLIER together.
const VOCABULARY: &[&str] = &[
    "Equity",
    "Etf",
    "CryptoSpot",
    "CryptoPerp",
    "CryptoFuture",
    "Option",
    "Fx",
    "Future",
    "Index",
    "PredictionMarket",
    "Cfd",
];

/// A settings directory carrying a SEEDED store — the state a configured box is in: one bybit demo
/// account the operator created, its two keys attached by field. Nothing below asserts anything
/// about credentials. No hub keys either — the `hub_key` namespace is 0051's and nothing here
/// touches it.
fn seeded() -> Fixture {
    let fx = Fixture::initialised();
    fx.account_with("bybit", vike_model::AccountTier::Demo, None, &["API_KEY", "API_SECRET"]);
    fx
}

fn body(name: &str, venue: &str) -> ProfileRecord {
    ProfileRecord {
        row: ProfileRow {
            name: name.to_string(),
            kind: ProfileKind::Daemon,
            active: false,
            note: None,
        },
        mounts: vec![{
            let mut m = MountRow::new(0, venue, "CryptoSpot");
            m.symbol = Some("BTCUSDT".to_string());
            m
        }],
        params: BTreeMap::new(),
        settings: BTreeMap::new(),
        recorder: None,
    }
}

// ---------------------------------------------------------------------------------------------
// Absence, emptiness, and the property they share
// ---------------------------------------------------------------------------------------------

/// **A box with no database, a box whose database predates the profile tables, and a box whose
/// tables are empty all answer the same thing.** That is the arming-preservation property at the
/// read layer: nothing this landing adds can change a box that has not been migrated into it.
#[test]
fn an_absent_store_and_a_pre_phase3_store_both_answer_nothing() {
    let none = Fixture::empty();
    let p = read_profiles(&none.db()).expect("an absent store is not an error, it is unconfigured");
    assert!(p.all().is_empty());
    assert_eq!(p.active(ProfileKind::Daemon), None);
    assert!(!p.tables_present());

    // A credential store with no profile tables — what the credential writers alone leave behind.
    let old = seeded();
    let p = read_profiles(&old.db()).expect("a credential store with no profile tables reads fine");
    assert!(p.all().is_empty(), "a pre-Phase-3 store holds no profiles");
    assert_eq!(p.active(ProfileKind::Daemon), None, "and selects nothing");
    assert!(
        !p.tables_present(),
        "…and says the tables are absent rather than pretending they are empty — the two are the \
         same ANSWER and a different FACT, and only the fact is worth reporting"
    );
}

/// **Storing a BODY is not selecting one.** The separation the whole phase rests on: a migration can
/// run on a live box and change nothing about what it trades.
#[test]
fn storing_a_body_does_not_select_it() {
    let fx = seeded();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&fx.db(), &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store the body");

    let p = read_profiles(&fx.db()).expect("read");
    assert!(p.tables_present(), "the tables exist now");
    assert!(p.by_name("tradehub").is_some(), "the body is there");
    assert_eq!(
        p.active(ProfileKind::Daemon),
        None,
        "STORING A BODY MUST NOT ARM ANYTHING — a migration that stored a body and selected it is \
         0057 Question 3's hazard performed by accident"
    );
}

/// Selecting is the separate act, and a body edit does not undo it.
#[test]
fn selecting_is_a_separate_act_and_a_re_store_preserves_it() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store");
    set_active(&db, ProfileKind::Daemon, "tradehub", &w, 2, VOCABULARY).expect("activate");
    assert_eq!(
        read_profiles(&db).expect("read").active(ProfileKind::Daemon).map(|p| p.row.name.clone()),
        Some("tradehub".to_string())
    );

    store_profile(&db, &body("tradehub", "okx"), &w, 3, VOCABULARY).expect("re-store the body");
    let after = read_profiles(&db).expect("read");
    assert_eq!(
        after.active(ProfileKind::Daemon).map(|p| p.row.name.clone()),
        Some("tradehub".to_string()),
        "editing WHAT a profile is must not change WHETHER it is the one running"
    );
    assert_eq!(after.by_name("tradehub").expect("body").mounts[0].venue, "okx", "the edit landed");

    clear_active(&db, ProfileKind::Daemon, &w, 4, VOCABULARY).expect("deselect");
    assert_eq!(
        read_profiles(&db).expect("read").active(ProfileKind::Daemon),
        None,
        "and an operator can put the box back in the state every box is in today"
    );
}

/// At most one active row per kind, and switching is one act rather than two.
#[test]
fn exactly_one_profile_of_a_kind_is_active() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("a", "bybit"), &w, 1, VOCABULARY).expect("store a");
    store_profile(&db, &body("b", "okx"), &w, 1, VOCABULARY).expect("store b");
    set_active(&db, ProfileKind::Daemon, "a", &w, 2, VOCABULARY).expect("activate a");
    set_active(&db, ProfileKind::Daemon, "b", &w, 3, VOCABULARY).expect("activate b");
    let p = read_profiles(&db).expect("read");
    let active: Vec<&str> =
        p.all().iter().filter(|s| s.row.active).map(|s| s.row.name.as_str()).collect();
    assert_eq!(active, vec!["b"], "switching must not leave two rows claiming the box");
}

/// The explicit primary is stored, read back, and survives a stored reordering of the ordinals.
#[test]
fn the_declared_primary_round_trips_through_the_store() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    let mut b = body("two", "bybit");
    let mut second = MountRow::new(1, "okx", "CryptoSpot");
    second.symbol = Some("BTC-USDT".to_string());
    second.is_primary = true;
    b.mounts.push(second);
    store_profile(&db, &b, &w, 1, VOCABULARY).expect("store");

    let p = read_profiles(&db).expect("read");
    let stored = p.by_name("two").expect("the profile");
    assert_eq!(stored.primary(), MountPrimary::Declared(1));
    assert_eq!(stored.primary_mount().expect("a primary").venue, "okx");

    // Store the SAME two mounts with their ordinals swapped. A table has no inherent order; the
    // declaration is what survives, and that is the whole reason the column exists.
    let mut swapped = body("two", "okx");
    swapped.mounts[0].symbol = Some("BTC-USDT".to_string());
    swapped.mounts[0].is_primary = true;
    let mut other = MountRow::new(1, "bybit", "CryptoSpot");
    other.symbol = Some("BTCUSDT".to_string());
    swapped.mounts.push(other);
    store_profile(&db, &swapped, &w, 2, VOCABULARY).expect("re-store swapped");

    let p = read_profiles(&db).expect("read");
    let stored = p.by_name("two").expect("the profile");
    assert_eq!(
        stored.primary_mount().expect("a primary").venue,
        "okx",
        "the primary is the mount that DECLARED it, whatever ordinal it now sits at"
    );
}

// ---------------------------------------------------------------------------------------------
// One namespace, three kinds
// ---------------------------------------------------------------------------------------------

/// **the CI box's own shape**: an ACTIVE `recorder` profile called `default`, carrying subscriptions.
/// `deploy/vike-datahub.service` runs `--recorder-profile default`, so this is not a contrived
/// collision — it is the name one flag on the mirror verb reaches.
fn active_recorder_named_default(db: &std::path::Path, w: &ProfileOperatorWrite) {
    let stored = ProfileRecord {
        row: ProfileRow {
            name: "default".to_string(),
            kind: ProfileKind::Recorder,
            active: false,
            note: None,
        },
        mounts: Vec::new(),
        params: BTreeMap::new(),
        settings: BTreeMap::new(),
        recorder: Some(ProfileRecorderBody {
            row: ProfileRecorderRow {
                store: "/srv/vike-<unit>/market_data/hist".to_string(),
                interval_secs: Some(300),
                min_parts: Some(4),
                target_mb: Some(384),
                max_merge_rows: Some(1_000_000),
                retention_days: None,
                alert_webhooks: None,
                alert_repeat_secs: None,
                alert_series_prefix: None,
                note: None,
            },
            subscriptions: vec![ProfileRecorderSubscriptionRow {
                ord: 0,
                venue: "polymarket".to_string(),
                family: Some("btc-updown-5m".to_string()),
                symbols: None,
                note: None,
                streams: None,
            }],
        }),
    };
    store_profile(db, &stored, w, 1, VOCABULARY).expect("store the recorder body");
    set_active(db, ProfileKind::Recorder, "default", w, 2, VOCABULARY).expect("activate it");
}

/// A `run` body under the same name — the CI box's live `run-live.toml` with `--profile-name default`.
fn run_body_named_default() -> ProfileRecord {
    ProfileRecord {
        row: ProfileRow {
            name: "default".to_string(),
            kind: ProfileKind::Run,
            active: false,
            note: None,
        },
        mounts: Vec::new(),
        params: BTreeMap::new(),
        settings: [
            ("risk.max_notional_per_order".to_string(), "100.0".to_string()),
            ("risk.max_total_exposure".to_string(), "500.0".to_string()),
        ]
        .into_iter()
        .collect(),
        recorder: None,
    }
}

/// **⚠ THE KILL PROOF: a name already held by ANOTHER KIND is refused, and the refusal is what
/// stands between one CLI flag and an armed, un-activated run plane.**
///
/// `profile.name` is `TEXT PRIMARY KEY` — ONE namespace across all three kinds — and
/// [`store_profile`] replaces a body with `DELETE` + `INSERT` while deliberately PRESERVING the
/// `active` bit it finds. Without this refusal,
/// `vike-trader config mirror --no-settings --profile settings/run-live.toml --profile-name default`
/// against the CI box's store would have:
///
/// 1. deleted the ACTIVE `recorder` body and cascaded its `subscription` rows away — the datahub's
///    venue feeds, gone, with the unit still passing `--recorder-profile default`;
/// 2. re-inserted the name as `kind = 'run'` with `active = 1` INHERITED, so `vike-tradehub` would
///    build its `vike_model::ProfileRisk` from that body at the next boot — the crossing
///    `vike-trader config profile activate` exists to make deliberate, reached with no deliberate act.
///
/// Every one of those two is asserted below as a thing that did NOT happen.
#[test]
fn a_name_held_by_another_kind_is_refused_and_nothing_it_held_is_touched() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    active_recorder_named_default(&db, &w);

    let e = store_profile(&db, &run_body_named_default(), &w, 3, VOCABULARY)
        .expect_err("a `run` body may not be stored under a name a `recorder` row holds");
    assert_matches!(
        &e, ProfileStoreError::NameHeldByAnotherKind { name, held, wanted }
        if name == "default" && held == "recorder" && *wanted == ProfileKind::Run,
        "{e:?}"
    );
    let text = e.to_string();
    for needle in ["recorder", "run", "default", "NOTHING WAS WRITTEN"] {
        assert!(text.contains(needle), "the refusal must name {needle:?}: {text}");
    }

    // 1 — the recorder body and its subscriptions are still there.
    let back = read_profiles(&db).expect("read back");
    let got = back.by_name("default").expect("the recorder profile must still exist");
    assert_eq!(got.row.kind, ProfileKind::Recorder, "the kind was not rewritten");
    let recorder = got.recorder.as_ref().expect("the recorder body must survive the refusal");
    assert_eq!(recorder.subscriptions.len(), 1, "the subscription rows were not cascaded away");
    assert_eq!(recorder.subscriptions[0].family.as_deref(), Some("btc-updown-5m"));
    assert!(got.settings.is_empty(), "and no `run` setting rows landed beside it");

    // 2 — the `active` bit still belongs to the recorder, and NOTHING is active on the run plane.
    assert!(got.row.active, "the recorder row is still the active one");
    assert_eq!(back.active(ProfileKind::Recorder).map(|p| p.row.name.as_str()), Some("default"));
    assert_eq!(
        back.active(ProfileKind::Run),
        None,
        "THE ONE THAT MATTERS: no run row was armed by a verb that only stores bodies"
    );
}

/// The same name, the same KIND, is still a replacement — the refusal above may not have turned an
/// ordinary body edit into a refusal, which is what `store_profile` is for.
#[test]
fn the_same_name_of_the_same_kind_still_replaces_the_body() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store");
    set_active(&db, ProfileKind::Daemon, "tradehub", &w, 2, VOCABULARY).expect("activate");
    store_profile(&db, &body("tradehub", "okx"), &w, 3, VOCABULARY)
        .expect("a same-kind re-store is an EDIT and must still be allowed");
    let back = read_profiles(&db).expect("read");
    let got = back.by_name("tradehub").expect("still there");
    assert_eq!(got.mounts[0].venue, "okx", "the edit landed");
    assert!(got.row.active, "…and the active bit it held is still preserved");
}

/// **A kind word this binary cannot PARSE still holds the name.** The refusal compares the raw
/// column word rather than a [`ProfileKind`], because a guard that first had to understand the
/// squatter would let through exactly the rows nobody can reason about — one written by a schema
/// this binary predates, or by hand.
#[test]
fn an_unparseable_kind_word_holds_the_name_just_as_firmly() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    // The `profile` table, created here WITHOUT the three-word `kind` CHECK and then left alone by
    // `profile_ddl`'s `CREATE TABLE IF NOT EXISTS` — the shape a store written by a schema this
    // binary predates is in. Creating it before anything else is what makes the plant possible at
    // all: the shipped CHECK would refuse the row, which is exactly why this state can only arrive
    // from a schema change or a hand edit.
    {
        let conn = fx.conn();
        conn.execute_batch(
            "CREATE TABLE profile (\
                 name TEXT PRIMARY KEY NOT NULL, \
                 kind TEXT NOT NULL, \
                 active INTEGER NOT NULL DEFAULT 0, \
                 note TEXT, \
                 updated_utc INTEGER, \
                 updated_by TEXT\
             ) STRICT; \
             INSERT INTO profile (name, kind, active) VALUES ('future', 'backtest', 1);",
        )
        .expect("plant a row of a kind this binary does not read");
    }
    let e = store_profile(&db, &body("future", "bybit"), &w, 4, VOCABULARY)
        .expect_err("an unreadable kind still holds the name");
    assert_matches!(
        &e, ProfileStoreError::NameHeldByAnotherKind { held, .. } if held == "backtest",
        "{e:?}"
    );
    let conn = fx.conn();
    let (kind, active): (String, i64) = conn
        .query_row("SELECT kind, active FROM profile WHERE name = 'future'", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .expect("the planted row is still there");
    assert_eq!((kind.as_str(), active), ("backtest", 1), "untouched, bit and all");
}

/// **The delete is the cure for a name held by the wrong kind** (the container proof's finding: a
/// daemon profile called `default` took the name the datahub's recorder profile is stored under).
/// It refuses the active profile of its kind, a name it does not hold and a name held by another
/// kind, touching nothing; it deletes one body with its mounts (the schema's cascade, so a body
/// stored next under the name inherits no orphan row) and leaves every other profile alone.
#[test]
fn a_delete_takes_one_inactive_body_and_its_rows_and_refuses_the_rest() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("default", "bybit"), &w, 1, VOCABULARY).expect("store");
    store_profile(&db, &body("keep", "okx"), &w, 1, VOCABULARY).expect("store");
    set_active(&db, ProfileKind::Daemon, "default", &w, 2, VOCABULARY).expect("activate");

    let e = delete_profile(&db, ProfileKind::Daemon, "default", &w).expect_err("active");
    assert_matches!(&e, ProfileStoreError::DeleteActive { name, .. } if name == "default", "{e:?}");
    assert!(e.to_string().contains("config profile activate daemon"), "{e}");
    let e = delete_profile(&db, ProfileKind::Daemon, "nonsuch", &w).expect_err("unknown");
    assert_matches!(&e, ProfileStoreError::NoSuchProfile { held: None, .. }, "{e:?}");
    let e = delete_profile(&db, ProfileKind::Recorder, "keep", &w).expect_err("another kind");
    assert_matches!(&e, ProfileStoreError::NoSuchProfile { held: Some(k), .. } if k == "daemon", "{e:?}");
    assert_eq!(read_profiles(&db).expect("read").all().len(), 2, "every refusal touched nothing");

    set_active(&db, ProfileKind::Daemon, "keep", &w, 3, VOCABULARY).expect("activate another");
    delete_profile(&db, ProfileKind::Daemon, "default", &w).expect("an inactive body deletes");
    let back = read_profiles(&db).expect("read");
    assert!(back.by_name("default").is_none(), "the body is gone");
    assert_eq!(back.active(ProfileKind::Daemon).map(|p| p.row.name.as_str()), Some("keep"));
    assert_eq!(back.by_name("keep").expect("untouched").mounts[0].venue, "okx");

    active_recorder_named_default(&db, &w);
    let got = read_profiles(&db).expect("read");
    let recorder = got.by_name("default").expect("the freed name stores a recorder body");
    assert!(recorder.mounts.is_empty(), "no orphan mount row survived the delete");
}

// ---------------------------------------------------------------------------------------------
// Who may write
// ---------------------------------------------------------------------------------------------

/// **A profile write REFUSES to create the store**, and the refusal names why.
///
/// SQLite's default open creates a database when the path is absent, and
/// `vike_secrets::StoreBackend` decides which store answers credentials from ONE `is_file` on that path.
/// An empty database brought into existence by a profile write would become the credential store,
/// and every venue on the box would drop to paper.
#[test]
fn a_profile_write_will_not_bring_a_settings_database_into_existence() {
    let fx = Fixture::empty();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    let e = store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY)
        .expect_err("a profile write must not create the store");
    assert_matches!(e, ProfileStoreError::NoStore { .. }, "{e}");
    let text = e.to_string();
    assert!(text.contains("secrets init"), "names the one command that may create one: {text}");
    assert!(text.contains("paper"), "says what creating one would cost: {text}");
    assert!(!db.exists(), "AND NOTHING WAS CREATED — this is the assertion that matters");
    assert!(
        !vike_secrets::database_present(&db).expect("stat"),
        "the backend probe must still answer Files for this box"
    );
}

/// Make `dir` and `file` read-only, returning the directory's previous permissions, or `None` when
/// this box cannot host the fence (root, or a mode-blind filesystem).
///
/// ⚠ **The probe is not caution, it is the difference between a proof and a coincidence.** Running
/// as root makes a 0555 directory refuse nothing, and a test that asserted a refusal there would
/// pass or fail for a reason unrelated to the code under it.
#[cfg(unix)]
fn make_read_only(dir: &std::path::Path, file: &std::path::Path) -> Option<std::fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    let restore = std::fs::metadata(dir).expect("meta").permissions();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o444)).expect("chmod file");
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).expect("chmod dir");
    let probe = dir.join(".write-probe");
    if std::fs::write(&probe, b"x").is_ok() {
        let _ = std::fs::remove_file(&probe);
        restore_read_write(dir, file, restore);
        return None;
    }
    Some(restore)
}

#[cfg(unix)]
fn restore_read_write(
    dir: &std::path::Path,
    file: &std::path::Path,
    restore: std::fs::Permissions,
) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, restore).expect("restore dir");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).expect("restore file");
}

/// **The read half needs no unit change.** The deployed daemon runs under `ProtectSystem=strict`
/// with `ReadWritePaths=settings/state`, so `settings/db` is read-only inside its own namespace.
/// This reproduces that shape and proves the active row still answers.
#[cfg(unix)]
#[test]
fn the_active_row_is_readable_with_the_settings_db_read_only() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store");
    set_active(&db, ProfileKind::Daemon, "tradehub", &w, 2, VOCABULARY).expect("activate");

    let db_dir = db.parent().expect("db dir").to_path_buf();
    let Some(restore) = make_read_only(&db_dir, &db) else {
        eprintln!(
            "skipped: a 0555 directory refused nothing on this box (root, or a mode-blind fs)"
        );
        return;
    };
    let read = read_profiles(&db);
    restore_read_write(&db_dir, &db, restore);

    let read = read.expect("a read-only settings/db must still answer");
    assert_eq!(
        read.active(ProfileKind::Daemon).map(|p| p.row.name.clone()),
        Some("tradehub".to_string()),
        "0057: \"the entire READ half of this migration is reachable today with no unit change \
         whatsoever\" — if this fails, that sentence is wrong and the phase needs a unit edit"
    );
}

/// **A write from inside the daemon's own read-only shape does not succeed**, and the store is
/// unchanged afterwards.
#[cfg(unix)]
#[test]
fn a_write_from_inside_the_daemons_read_only_namespace_does_not_succeed() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store");

    let db_dir = db.parent().expect("db dir").to_path_buf();
    let Some(restore) = make_read_only(&db_dir, &db) else {
        eprintln!(
            "skipped: a 0555 directory refused nothing on this box (root, or a mode-blind fs)"
        );
        return;
    };
    let wrote = set_active(&db, ProfileKind::Daemon, "tradehub", &w, 2, VOCABULARY);
    restore_read_write(&db_dir, &db, restore);

    let err = wrote.expect_err(
        "a write into a read-only settings/db must FAIL — if it succeeds, the daemon's own \
         namespace is not the fence 0057 measures it to be",
    );
    assert!(!err.to_string().is_empty(), "the refusal must say something an operator can act on");
    assert_eq!(
        read_profiles(&db).expect("read").active(ProfileKind::Daemon),
        None,
        "and the selection is exactly what it was before the attempt"
    );
}

/// `recorder` PARSES since the owner overruled 0057's NO on 2026-09-16.
///
/// ⚠ This test used to be `a_recorder_profile_kind_is_refused_by_name` and asserted the opposite,
/// citing 0057. It is inverted rather than deleted: the word was already in the schema's `CHECK`
/// and only the Rust side refused it, so the property worth holding is that the two AGREE — a word
/// the `CHECK` admits and `parse` refuses is a row nothing can read, and a word `parse` admits and
/// the `CHECK` refuses is a write that fails at the database.
#[test]
fn a_recorder_profile_kind_is_readable_since_the_ruling_was_overturned() {
    assert_eq!(
        ProfileKind::parse("recorder").expect("the owner overruled 0057's NO on 2026-09-16"),
        ProfileKind::Recorder
    );
    assert_eq!(ProfileKind::Recorder.sql_word(), "recorder");
    // …and a word neither side knows is still a NAMED refusal rather than a silent drop.
    let e = ProfileKind::parse("sweeper").expect_err("an unknown kind must not read as anything");
    assert!(e.to_string().contains("sweeper"), "names the word it could not read: {e}");
}

/// A recorder BODY round-trips through the store, and the rendered document is the file's shape.
///
/// This is the property the whole migration rests on: `crates/vike-datahub/src/recorder.rs` feeds
/// [`render_recorder_toml`]'s output to `RecorderProfile::from_toml`, so if the rows do not
/// round-trip, a row-loaded daemon records something the operator never wrote.
#[test]
fn a_recorder_body_round_trips_and_renders_the_document_it_came_from() {
    let fx = seeded();
    let path = fx.db();
    let write = ProfileOperatorWrite::claim("test");
    let body = ProfileRecorderBody {
        row: ProfileRecorderRow {
            store: "/srv/vike-<unit>/market_data/hist".to_string(),
            interval_secs: Some(300),
            min_parts: Some(4),
            target_mb: Some(384),
            max_merge_rows: Some(1_000_000),
            // ⚠ ABSENT, not zero: `retention_days = 0` is a refusal in the profile validator, and
            // an absent key means "keep forever". The column must be able to say the difference.
            retention_days: None,
            alert_webhooks: Some(toml_string_array(&["telegram".to_string()])),
            alert_repeat_secs: None,
            alert_series_prefix: None,
            note: Some("max_merge_rows: 202MB peak at 1e6 rows (measured)".to_string()),
        },
        subscriptions: vec![
            ProfileRecorderSubscriptionRow {
                ord: 0,
                venue: "polymarket".to_string(),
                family: Some("btc-updown-5m".to_string()),
                symbols: None,
                note: None,
                streams: None,
            },
            ProfileRecorderSubscriptionRow {
                ord: 1,
                venue: "binance".to_string(),
                family: None,
                symbols: Some(toml_string_array(&["BTCUSDT.P".to_string()])),
                note: Some("the only venue whose L2 for this exists anywhere".to_string()),
                streams: Some(toml_string_array(&["trades".to_string(), "depth".to_string()])),
            },
        ],
    };
    let stored = ProfileRecord {
        row: ProfileRow {
            name: "default".to_string(),
            kind: ProfileKind::Recorder,
            active: false,
            note: None,
        },
        mounts: Vec::new(),
        params: BTreeMap::new(),
        settings: BTreeMap::new(),
        recorder: Some(body.clone()),
    };
    store_profile(&path, &stored, &write, 1, VOCABULARY).expect("store the recorder body");

    let back = read_profiles(&path).expect("read back");
    let got = back.by_name("default").expect("the profile is there");
    assert_eq!(got.row.kind, ProfileKind::Recorder);
    assert_eq!(got.recorder.as_ref(), Some(&body), "the body round-trips column for column");

    let doc = render_recorder_toml(got.recorder.as_ref().expect("body"));
    // The keys the rows CARRY, and nothing else: `retention_days` and `repeat_secs` were absent in
    // the profile and must stay absent in the rendering, or a re-rendered document would differ
    // from the file it was migrated from and the migration's fence could never pass.
    assert!(doc.contains("store = \"/srv/vike-<unit>/market_data/hist\""), "{doc}");
    assert!(doc.contains("family = \"btc-updown-5m\""), "{doc}");
    assert!(doc.contains("symbols = [\"BTCUSDT.P\"]"), "{doc}");
    assert!(
        doc.contains("streams = [\"trades\", \"depth\"]"),
        "a chosen stream set renders: {doc}"
    );
    assert_eq!(doc.matches("streams =").count(), 1, "a NULL set renders no key: {doc}");
    assert!(!doc.contains("backfill"), "the retired key is never rendered: {doc}");
    assert!(doc.contains("webhooks = [\"telegram\"]"), "{doc}");
    assert!(!doc.contains("retention_days"), "an absent key must not be rendered: {doc}");
    assert!(!doc.contains("repeat_secs"), "an absent key must not be rendered: {doc}");
    // …and storing a BODY still selects nothing, which is the separation the whole phase rests on.
    assert!(!got.row.active, "storing a recorder body must not activate it");
}

/// **A store created before the `backfill` column was dropped from the DDL keeps working, with no
/// migration.** `CREATE TABLE IF NOT EXISTS` never alters the old `subscription` table, so it still
/// carries `backfill TEXT` and its `CHECK`. The writer names its columns (the new row lands NULL,
/// which the `CHECK` admits), the reader names its columns (an old row's value is never fetched)
/// and the renderer never emits the key, so the daemon's `deny_unknown_fields` parse never sees it.
#[test]
fn a_store_whose_subscription_table_still_has_the_backfill_column_keeps_working() {
    let fx = seeded();
    let path = fx.db();
    let write = ProfileOperatorWrite::claim("test");
    // Create every profile table, then swap `subscription` for the shape an older store has.
    store_profile(&path, &body("live", "bybit"), &write, 1, VOCABULARY)
        .expect("store a daemon body");
    {
        let conn = fx.conn();
        conn.execute_batch(
            "DROP TABLE subscription; \
             CREATE TABLE subscription (\
                 profile TEXT NOT NULL REFERENCES profile(name) ON DELETE CASCADE, \
                 ord INTEGER NOT NULL, \
                 venue TEXT NOT NULL, \
                 family TEXT, \
                 symbols TEXT, \
                 backfill TEXT, \
                 note TEXT, \
                 PRIMARY KEY (profile, ord), \
                 CHECK (backfill IS NULL OR backfill IN ('venue', 'archive', 'off'))\
             ) STRICT;",
        )
        .expect("plant the older subscription table");
    }
    let recorder = ProfileRecorderBody {
        row: ProfileRecorderRow {
            store: "/srv/vike-<unit>/market_data/hist".to_string(),
            interval_secs: None,
            min_parts: None,
            target_mb: None,
            max_merge_rows: None,
            retention_days: None,
            alert_webhooks: None,
            alert_repeat_secs: None,
            alert_series_prefix: None,
            note: None,
        },
        subscriptions: vec![ProfileRecorderSubscriptionRow {
            ord: 0,
            venue: "polymarket".to_string(),
            family: Some("btc-updown-5m".to_string()),
            symbols: None,
            note: None,
            streams: None,
        }],
    };
    let stored = ProfileRecord {
        row: ProfileRow {
            name: "default".to_string(),
            kind: ProfileKind::Recorder,
            active: false,
            note: None,
        },
        mounts: Vec::new(),
        params: BTreeMap::new(),
        settings: BTreeMap::new(),
        recorder: Some(recorder.clone()),
    };
    store_profile(&path, &stored, &write, 2, VOCABULARY)
        .expect("the older table admits a row that omits `backfill`");
    {
        let conn = fx.conn();
        let filled: i64 = conn
            .query_row("SELECT count(*) FROM subscription WHERE backfill IS NOT NULL", [], |r| {
                r.get(0)
            })
            .expect("count");
        assert_eq!(filled, 0, "the writer leaves the leftover column NULL");
        // A row an OLD binary wrote, carrying a value.
        conn.execute(
            "INSERT INTO subscription (profile, ord, venue, family, backfill) \
             VALUES ('default', 1, 'binance', '*USDT-PERP', 'archive')",
            [],
        )
        .expect("an old-shape row");
    }
    let back = read_profiles(&path).expect("an older-shaped store still reads");
    let got = back.by_name("default").expect("the profile is there");
    let body = got.recorder.as_ref().expect("the recorder body");
    assert_eq!(body.subscriptions.len(), 2, "the old-shape row is read too");
    assert_eq!(body.subscriptions[1].family.as_deref(), Some("*USDT-PERP"));
    let doc = render_recorder_toml(body);
    assert!(!doc.contains("backfill"), "the leftover value never reaches the document: {doc}");
}

/// **A store whose `subscription` table was born before `streams`** (`profile_ddl`'s deviation 11, decision 0334)
/// reads every subscription as recording every stream its venue serves, READ-ONLY (the read adds no column), and
/// gains the column at its next profile write with no row converted: the older row reads NULL and keeps its note,
/// and a chosen set written beside it round-trips.
#[test]
fn an_older_subscription_table_reads_every_stream_and_gains_the_column_at_the_next_write() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    active_recorder_named_default(&db, &w);
    fx.conn()
        .execute_batch(
            "ALTER TABLE subscription DROP COLUMN streams; \
             UPDATE subscription SET note = 'kept by the next write' WHERE ord = 0;",
        )
        .expect("plant the older subscription table");
    let has_streams = || {
        fx.conn()
            .query_row(
                "SELECT count(*) FROM pragma_table_info('subscription') WHERE name = 'streams'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .expect("table info")
            == 1
    };
    assert!(!has_streams(), "the planted store is OLD");

    let back = read_profiles(&db).expect("an older subscription table still reads");
    let mut stored = back.by_name("default").expect("the profile").clone();
    let body = stored.recorder.as_mut().expect("the recorder body");
    assert_eq!(body.subscriptions[0].streams, None, "an older row records every stream");
    assert!(!has_streams(), "the read altered nothing");

    body.subscriptions.push(ProfileRecorderSubscriptionRow {
        ord: 1,
        venue: "binance".to_string(),
        family: None,
        symbols: Some(toml_string_array(&["ETHUSDT.P".to_string()])),
        note: None,
        streams: Some(toml_string_array(&["quotes".to_string(), "depth".to_string()])),
    });
    store_profile(&db, &stored, &w, 3, VOCABULARY).expect("the next write");
    assert!(has_streams(), "the write added the column");
    let back = read_profiles(&db).expect("read");
    let subs = &back
        .by_name("default")
        .expect("the profile")
        .recorder
        .as_ref()
        .expect("body")
        .subscriptions;
    assert_eq!(subs[0].streams, None, "no row was converted");
    assert_eq!(subs[0].note.as_deref(), Some("kept by the next write"));
    assert_eq!(subs[1].streams.as_deref(), Some("[\"quotes\", \"depth\"]"));
}

/// A store written before the recorder tables existed still reads its daemon and run profiles.
///
/// ⚠ **This is the regression the presence probe nearly shipped.** `read_profiles` answers
/// `Profiles::none()` when the profile tables are absent; widening that probe to the two NEW tables
/// would have made every already-migrated box report as un-migrated — its daemon and run profiles
/// gone from the read path, with no error anywhere. Two boxes are in that state today.
#[test]
fn a_store_without_the_recorder_tables_still_reads_its_other_profiles() {
    let fx = seeded();
    let path = fx.db();
    let write = ProfileOperatorWrite::claim("test");
    store_profile(&path, &body("live", "bybit"), &write, 1, VOCABULARY)
        .expect("store a daemon body");
    // Drop the recorder tables, reproducing a store written by the pre-2026-09-16 schema.
    {
        let conn = fx.conn();
        conn.execute_batch("DROP TABLE subscription; DROP TABLE recorder;").expect("drop");
    }
    let back = read_profiles(&path).expect("a pre-recorder store must still read");
    let got = back.by_name("live").expect("the daemon profile is still there");
    assert_eq!(got.mounts.len(), 1, "and its mounts came with it");
    assert!(got.recorder.is_none(), "with no recorder body, which is what absence means");
}

// ---------------------------------------------------------------------------------------------
// The mount's asset class — 0061 phase 5
// ---------------------------------------------------------------------------------------------

/// The class a row was STORED with is the class it READS BACK with — the round trip the migration
/// depends on, since a mount that silently changed product on a store/load cycle would be worse
/// than one that never carried the field.
#[test]
fn the_mount_asset_class_round_trips() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    let mut b = body("tradehub", "bybit");
    b.mounts[0].asset_class = "CryptoPerp".to_string();
    b.mounts.push({
        let mut m = MountRow::new(1, "deribit", "Option");
        m.symbol = Some("BTC-27JUN25-60000-C".to_string());
        m
    });
    store_profile(&db, &b, &w, 1, VOCABULARY).expect("store");

    let stored = read_profiles(&db).expect("read");
    let p = stored.by_name("tradehub").expect("the profile");
    assert_eq!(p.mounts[0].asset_class, "CryptoPerp");
    assert_eq!(p.mounts[1].asset_class, "Option");
}

// ---------------------------------------------------------------------------------------------
// The mount's strategy FILE, and the two retired selection columns
// ---------------------------------------------------------------------------------------------

/// Whether the store's `mount` table carries `column`, asked of the live schema.
fn mount_has_column(fx: &Fixture, column: &str) -> bool {
    let conn = fx.conn();
    let mut stmt = conn.prepare("PRAGMA table_info(mount)").expect("table info");
    let names: Vec<String> = stmt
        .query_map([], |r| r.get(1))
        .expect("rows")
        .map(|n| n.expect("a column name"))
        .collect();
    names.iter().any(|n| n == column)
}

/// **The strategy file a mount names round-trips through the store and renders as `[strategy]
/// file`**, the one selection key the daemon's loader reads.
#[test]
fn the_mount_strategy_file_round_trips_and_renders() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    let mut b = body("tradehub", "bybit");
    b.mounts[0].strategy_file = Some("trend/momentum.rs".to_string());
    store_profile(&db, &b, &w, 1, VOCABULARY).expect("store");

    let stored = read_profiles(&db).expect("read");
    let p = stored.by_name("tradehub").expect("the profile");
    assert_eq!(p.mounts[0].strategy_file.as_deref(), Some("trend/momentum.rs"));
    let doc = vike_secrets::profile_store::render_daemon_toml(p).expect("renders");
    assert!(doc.contains("[strategy]\nfile = \"trend/momentum.rs\""), "{doc}");
    assert!(!doc.contains("name =") && !doc.contains("rhai ="), "no retired key: {doc}");
}

/// **A store whose `mount` table was born before `strategy_file`** reads every mount as naming no
/// file, READ-ONLY (the read adds no column), lists the row still holding a retired selection
/// column, and gains the column at its next profile write — which also clears the retired values.
#[test]
fn an_older_mount_table_reads_without_the_file_and_gains_it_at_the_next_write() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("live", "bybit"), &w, 1, VOCABULARY).expect("store a daemon body");
    // The shape an older store has: no `strategy_file`, and the selection in the retired columns.
    fx.conn()
        .execute_batch(
            "ALTER TABLE mount DROP COLUMN strategy_file; \
             UPDATE mount SET strategy_name = 'spread_maker', strategy_rhai = 'u/x.rhai' \
             WHERE profile = 'live';",
        )
        .expect("plant the older mount table");
    assert!(!mount_has_column(&fx, "strategy_file"));

    let back = read_profiles(&db).expect("an older mount table still reads");
    let got = back.by_name("live").expect("the profile is there");
    assert_eq!(got.mounts[0].strategy_file, None, "an older row names no file");
    assert!(!mount_has_column(&fx, "strategy_file"), "the read altered nothing");

    let retired =
        vike_secrets::profile_store::read_retired_strategy_selections(&db).expect("read retired");
    assert_eq!(
        retired,
        vec![vike_secrets::profile_store::RetiredStrategySelection {
            profile: "live".to_string(),
            ord: 0,
            strategy_name: Some("spread_maker".to_string()),
            strategy_rhai: Some("u/x.rhai".to_string()),
        }]
    );

    let mut again = body("live", "bybit");
    again.mounts[0].strategy_file = Some("market_making/spread_maker.rs".to_string());
    store_profile(&db, &again, &w, 2, VOCABULARY).expect("the next write");
    assert!(mount_has_column(&fx, "strategy_file"), "the write added the column");
    let back = read_profiles(&db).expect("read");
    assert_eq!(
        back.by_name("live").expect("the profile").mounts[0].strategy_file.as_deref(),
        Some("market_making/spread_maker.rs")
    );
    assert_eq!(
        vike_secrets::profile_store::read_retired_strategy_selections(&db).expect("read retired"),
        Vec::new(),
        "storing the profile again cleared both retired columns"
    );
}

/// **A mount's own leverage cap round-trips through the store and renders as the mount key
/// `max_leverage`**, and the schema's `CHECK` refuses a figure under 1x with nothing written.
#[test]
fn the_mount_max_leverage_round_trips_renders_and_refuses_under_one() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    let mut b = body("tradehub", "bybit");
    b.mounts[0].max_leverage = Some(3.0);
    store_profile(&db, &b, &w, 1, VOCABULARY).expect("store");
    let stored = read_profiles(&db).expect("read");
    let p = stored.by_name("tradehub").expect("the profile");
    assert_eq!(p.mounts[0].max_leverage, Some(3.0));
    let doc = vike_secrets::profile_store::render_daemon_toml(p).expect("renders");
    assert!(doc.contains("max_leverage = 3.0\n"), "{doc}");

    b.mounts[0].max_leverage = Some(0.5);
    assert!(store_profile(&db, &b, &w, 2, VOCABULARY).is_err(), "the CHECK refuses under 1x");
    let back = read_profiles(&db).expect("read");
    assert_eq!(back.by_name("tradehub").expect("the profile").mounts[0].max_leverage, Some(3.0));
}

/// **A store whose `mount` table was born before `max_leverage`** reads every mount as stating no
/// cap, READ-ONLY, and gains the column, with its `CHECK`, at its next profile write.
#[test]
fn an_older_mount_table_reads_no_leverage_cap_and_gains_the_column_at_the_next_write() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("live", "bybit"), &w, 1, VOCABULARY).expect("store a daemon body");
    fx.conn()
        .execute_batch("ALTER TABLE mount DROP COLUMN max_leverage;")
        .expect("plant the older mount table");
    assert!(!mount_has_column(&fx, "max_leverage"));

    let back = read_profiles(&db).expect("an older mount table still reads");
    assert_eq!(back.by_name("live").expect("the profile").mounts[0].max_leverage, None);
    assert!(!mount_has_column(&fx, "max_leverage"), "the read altered nothing");

    let mut again = body("live", "bybit");
    again.mounts[0].max_leverage = Some(0.5);
    assert!(store_profile(&db, &again, &w, 2, VOCABULARY).is_err(), "the added CHECK refuses");
    again.mounts[0].max_leverage = Some(2.0);
    store_profile(&db, &again, &w, 3, VOCABULARY).expect("the next write");
    assert!(mount_has_column(&fx, "max_leverage"), "the write added the column");
    let back = read_profiles(&db).expect("read");
    assert_eq!(back.by_name("live").expect("the profile").mounts[0].max_leverage, Some(2.0));
}

/// **A mount's not-active policy round-trips through the store as its word and renders as the mount key
/// `not_active_policy`**; a word the enum does not have reads as an unreadable row, and a store whose
/// `mount` table was born before the column reads every mount as stating none and gains it at the next
/// write.
#[test]
fn the_mount_not_active_policy_round_trips_renders_and_is_added_to_an_older_table() {
    use vike_model::NotActivePolicy;
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    let mut b = body("tradehub", "bybit");
    b.mounts[0].not_active_policy = Some(NotActivePolicy::KeepRunning);
    store_profile(&db, &b, &w, 1, VOCABULARY).expect("store");
    let stored = read_profiles(&db).expect("read");
    let p = stored.by_name("tradehub").expect("the profile");
    assert_eq!(p.mounts[0].not_active_policy, Some(NotActivePolicy::KeepRunning));
    let doc = vike_secrets::profile_store::render_daemon_toml(p).expect("renders");
    assert!(doc.contains("not_active_policy = \"keep_running\"\n"), "{doc}");
    fx.conn().execute("UPDATE mount SET not_active_policy = 'flatten'", []).expect("no CHECK");
    assert!(read_profiles(&db).is_err(), "a word the enum does not have is an unreadable row");
    fx.conn().execute("UPDATE mount SET not_active_policy = 'keep_running'", []).expect("put back");

    fx.conn()
        .execute_batch("ALTER TABLE mount DROP COLUMN not_active_policy;")
        .expect("plant the older mount table");
    let back = read_profiles(&db).expect("an older mount table still reads");
    assert_eq!(back.by_name("tradehub").expect("the profile").mounts[0].not_active_policy, None);
    assert!(!mount_has_column(&fx, "not_active_policy"), "the read altered nothing");
    b.mounts[0].not_active_policy = Some(NotActivePolicy::Stop);
    store_profile(&db, &b, &w, 2, VOCABULARY).expect("the next write");
    assert!(mount_has_column(&fx, "not_active_policy"), "the write added the column");
    let back = read_profiles(&db).expect("read");
    let mount = &back.by_name("tradehub").expect("the profile").mounts[0];
    assert_eq!(mount.not_active_policy, Some(NotActivePolicy::Stop));
}

/// No store, and a store with no profile tables, list no retired selection.
#[test]
fn no_store_and_no_profile_tables_list_no_retired_selection() {
    let none = Fixture::empty();
    let read = vike_secrets::profile_store::read_retired_strategy_selections;
    assert_eq!(read(&none.db()).expect("an absent store"), Vec::new());
    assert_eq!(read(&seeded().db()).expect("a store with no profile tables"), Vec::new());
}

/// **Two edits of ONE body, interleaved, lose neither** (decision 0297: a daemon body's mount part
/// and its run part have two writers). Edit A holds the write lock while edit B, started on another
/// thread from the same stored body, waits on it; B then edits what A stored, because
/// `update_profile` reads the body inside its own transaction. A read-then-`store_profile` writer
/// would have stored B's stale copy over A's mount.
#[test]
fn two_interleaved_edits_of_one_body_lose_neither() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store");

    let (a_holds_the_lock, b_may_start) = std::sync::mpsc::channel();
    let b = std::thread::spawn({
        let db = db.clone();
        move || {
            b_may_start.recv().expect("A signals");
            let w = ProfileOperatorWrite::claim("b");
            update_profile(&db, "tradehub", &w, 2, VOCABULARY, |held| {
                let mut held = held.expect("the body is stored");
                held.settings.insert("risk.max_total_exposure".into(), "500.0".into());
                Ok(Some(held))
            })
            .expect("B writes")
        }
    });
    let wrote = update_profile(&db, "tradehub", &w, 2, VOCABULARY, |held| {
        let mut held = held.expect("the body is stored");
        a_holds_the_lock.send(()).expect("B listens");
        std::thread::sleep(std::time::Duration::from_millis(300));
        held.mounts[0].symbol = Some("ETHUSDT".to_string());
        Ok(Some(held))
    })
    .expect("A writes");
    assert!(wrote && b.join().expect("B joins"), "both edits wrote");

    let stored = read_profiles(&db).expect("read");
    let t = stored.by_name("tradehub").expect("the body");
    assert_eq!(t.mounts[0].symbol.as_deref(), Some("ETHUSDT"), "A's edit survived B's");
    assert_eq!(t.settings.get("risk.max_total_exposure").map(String::as_str), Some("500.0"));
}

/// **`edit_profiles` commits everything it did, or nothing**: a store and a selection made inside
/// it are both rolled back by an `Err` after them, and both land on `Ok`.
#[test]
fn an_edit_of_several_bodies_commits_all_of_it_or_none() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store");
    let before = read_profiles(&db).expect("read");

    let both = |t: &ProfileTxn<'_>| -> Result<(), ProfileStoreError> {
        t.store(&body("other", "bybit"))?;
        t.set_active(ProfileKind::Daemon, "other")
    };
    let e = edit_profiles(&db, &w, 2, VOCABULARY, |t| {
        both(t)?;
        Err::<(), _>(ProfileStoreError::EditRefused("stop".to_string()))
    })
    .expect_err("refused");
    assert_matches!(e, ProfileStoreError::EditRefused(_));
    assert_eq!(read_profiles(&db).expect("read"), before, "neither the body nor the bit landed");

    edit_profiles(&db, &w, 3, VOCABULARY, both).expect("commits");
    let after = read_profiles(&db).expect("read");
    assert_eq!(after.active(ProfileKind::Daemon).map(|p| p.row.name.as_str()), Some("other"));
}

/// An edit that writes nothing writes nothing, an edit's refusal is the store's error in the edit's
/// own words, and an edit cannot rename the body it was handed.
#[test]
fn an_edit_may_write_nothing_refuse_or_not_rename() {
    let fx = seeded();
    let db = fx.db();
    let w = ProfileOperatorWrite::claim("test");
    store_profile(&db, &body("tradehub", "bybit"), &w, 1, VOCABULARY).expect("store");
    let before = read_profiles(&db).expect("read");

    assert!(!update_profile(&db, "tradehub", &w, 2, VOCABULARY, |_| Ok(None)).expect("no write"));
    let e = update_profile(&db, "tradehub", &w, 2, VOCABULARY, |_| Err("not today".to_string()))
        .expect_err("refused");
    assert_matches!(&e, ProfileStoreError::EditRefused(why) if why == "not today");
    let e = update_profile(&db, "tradehub", &w, 2, VOCABULARY, |held| {
        let mut held = held.expect("stored");
        held.row.name = "other".to_string();
        Ok(Some(held))
    })
    .expect_err("a renamed body is refused");
    assert!(e.to_string().contains("answered a body named `other`"), "{e}");
    assert_eq!(read_profiles(&db).expect("read"), before, "nothing was written");
}
