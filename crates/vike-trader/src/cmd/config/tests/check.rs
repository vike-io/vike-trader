use super::*;

fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// A temp PROJECT root and its `settings/` child, both created. Every path these tests depend on
/// is one they created.
fn project(tag: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "vike-trader-check-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let settings = root.join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    (root, settings)
}

/// Make a credential store holding `body`'s `KEY=value` lines — the settings DATABASE, the only
/// store, created the way a fresh box creates it (`vike_secrets::create_store`
///, the library half of `vike-trader secrets init`)
/// and then written through the production writer's own upsert,
/// `vike_secrets::save_credentials_to_store_unjournalled` (the body `save_credentials_to_store` runs
/// before its record: a fixture needs no ledger), with the intent `vike-trader secrets set` passes.
/// The database is created 0600 in a 0700 directory, so no permission finding rides along with
/// what a test asserts.
fn write_store(settings: &Path, body: &str) {
    vike_secrets::create_store(settings.to_str()).unwrap();
    let rows: Vec<(String, String)> = body
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    vike_secrets::save_credentials_to_store_unjournalled(
        settings,
        vike_secrets::StoreTable::Credential,
        &rows,
        vike_secrets::CredentialUpsertIntent::Add,
    )
    .unwrap();
}

/// A credential store that EXISTS and cannot be read: bytes that are not a database where the
/// database belongs. Portable (a `chmod 000` proves nothing as root, which CI is).
fn plant_unreadable_store(settings: &Path) {
    let db = vike_secrets::db_path_in(settings);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, b"this is not a sqlite database, and it is not empty either").unwrap();
}

/// Plant settings ROWS into a real database, then chmod it OWNER-ONLY — `plant_settings_rows`
/// creates the file at whatever the OS umask gives it (MEASURED group-readable on the the CI box
/// lane), which is a real exposed-permission finding no fixture in this module wants to
/// exercise by accident.
fn plant_rows(settings: &Path, stored: &vike_secrets::StoredSettings) {
    vike_secrets::plant_settings_rows(settings, stored).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let db = vike_secrets::db_path_in(settings);
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// Write ONE credential into the settings DATABASE, for a case that has already planted rows via
/// `plant_settings_rows`. Routed through the production writer's own upsert,
/// `vike_secrets::save_credentials_to_store_unjournalled`, with the same intent `vike-trader secrets set`
/// passes — so this test drives the real write path rather than a hand-rolled one. Chmods the
/// database 0600 afterwards: a mode `vike_secrets::permission_warning` would otherwise correctly
/// report as exposed, which is not the property this fixture exists to test.
fn write_credential_row(settings: &Path, key: &str, value: &str) {
    vike_secrets::save_credentials_to_store_unjournalled(
        settings,
        vike_secrets::StoreTable::Credential,
        &[(key.to_string(), value.to_string())],
        vike_secrets::CredentialUpsertIntent::Add,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let db = vike_secrets::db_path_in(settings);
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// The daemon these cases hand `inspect`: a path that is not there. None of their stores holds a
/// daemon profile, so none is asked; the daemon-profile cases are the shipped binary's
/// (`crates/vike-trader/tests/shipped_cli/config_check_cli.rs`'s `daemon_profile`).
fn no_tradehub() -> EngineCommand {
    engine::locate_tradehub(Some("/nonexistent/vike-tradehub"), None)
}

fn find_of<'a>(report: &'a Report, subject: &str) -> &'a Finding {
    report
        .findings
        .iter()
        .find(|f| f.subject == subject)
        .unwrap_or_else(|| panic!("no `{subject}` finding in {report:#?}"))
}

fn level_of(report: &Report, subject: &str) -> Level {
    find_of(report, subject).level
}

// -- the origin rule -------------------------------------------------------------------------

#[test]
fn the_origin_words_are_pinned() {
    assert_eq!(DirOrigin::Named.as_str(), "named");
    assert_eq!(DirOrigin::Walk.as_str(), "walk");
    assert_eq!(DirOrigin::Unresolved.as_str(), "none");
}

#[test]
fn an_unresolved_directory_reports_unresolved_whatever_the_override_says() {
    assert_eq!(dir_origin(None, None), DirOrigin::Unresolved);
    assert_eq!(dir_origin(Some("/x/settings"), None), DirOrigin::Unresolved);
}

/// **The blank-override rule is `vike_paths::state_path::project_settings_dir_from`'s, and
/// this holds the
/// two to it.** A whitespace-only `VIKE_SETTINGS_DIR` falls THROUGH to the walk there — so
/// calling it [`DirOrigin::Named`] here would report a rung that did not answer AND take the
/// FAIL disposition on a directory nobody named. Driven through the REAL resolver, so the two
/// cannot drift apart with only this file's opinion to notice.
#[test]
fn a_blank_override_is_the_walk_in_both_the_resolver_and_the_report() {
    let cwd = std::env::current_dir().unwrap();
    let walked = vike_paths::state_path::project_settings_dir_from(None, &cwd);
    for blank in ["", "  ", "\t"] {
        assert_eq!(
            vike_paths::state_path::project_settings_dir_from(Some(blank), &cwd),
            walked,
            "the resolver ignores a blank override"
        );
        assert_eq!(
            dir_origin(Some(blank), walked.as_deref()),
            if walked.is_some() { DirOrigin::Walk } else { DirOrigin::Unresolved },
            "…and so must the report"
        );
    }
    assert_eq!(dir_origin(Some(" /x/settings "), Some(Path::new("/x/settings"))), DirOrigin::Named);
}

// -- the disposition table -------------------------------------------------------------------

#[test]
fn a_clean_tree_with_a_real_store_is_all_ok() {
    let (root, settings) = project("clean");
    plant_rows(
        &settings,
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "policy".to_string(),
                key: "order_value_max".to_string(),
                value: "250".to_string(),
            }],
            ..Default::default()
        },
    );
    write_credential_row(&settings, "ACME_LIVE_API_KEY", "k");

    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(r.worst(), Level::Ok, "{r:#?}");
    assert!(!r.failed(false) && !r.failed(true));
    assert!(
        !r.findings.iter().any(|f| f.subject == "settings rows" || f.subject == "settings seal"),
        "a freshly-planted, unbroken store names no rows/seal finding at all: {r:#?}"
    );
    assert_eq!(level_of(&r, "credential store"), Level::Ok);
    let _ = std::fs::remove_dir_all(&root);
}

/// **The live gate.** An absent store is the designed state of an unconfigured box, so it is
/// `Ok` and not even a warning — `crates/vike-secrets/src/store/backend.rs`'s `read_all` takes the `Backend::Absent`
/// arm as an ANSWER (an empty map) and is deliberately silent about it. This is also the row that decides
/// whether a shipped unit can run this verb at all: every shipped daemon is a PAPER deployment
/// with an empty store, and a failure here would make a correct fresh install unstartable.
#[test]
fn an_absent_credential_store_is_not_even_a_warning() {
    let (root, settings) = project("nostore");
    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(level_of(&r, "credential store"), Level::Ok, "{r:#?}");
    assert_eq!(r.worst(), Level::Ok);
    assert!(!r.failed(true), "not even --strict may fail a paper deployment");
    let _ = std::fs::remove_dir_all(&root);
}

/// …and a `<project>/.env` beside that absent store changes nothing: no credential is read from a
/// file since the credential FILE store was removed (2026-10-07), and that `.env` is every daemon
/// unit's systemd `EnvironmentFile=`. Not even `--strict` may fail it.
#[test]
fn a_project_env_file_beside_an_absent_store_is_no_finding() {
    let (root, settings) = project("env-file");
    std::fs::write(root.join(".env"), "ACME_LIVE_API_KEY=never-shown\n").unwrap();

    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(r.worst(), Level::Ok, "{r:#?}");
    assert!(!r.failed(true), "not even --strict reads a file nothing reads: {r:#?}");
    assert!(!format!("{r:#?}").contains("never-shown"), "a VALUE reached the report: {r:#?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// …and its opposite, which is the ONE row whose level is computed. On a box with nothing armed
/// for live, a store that exists and cannot be opened is the DEGRADE
/// `docs/decisions/0013-degrade-vs-refuse.md` records for the daemon itself — no order was going
/// to reach a venue anyway — so it warns and `--strict` counts it. Refusing here
/// unconditionally would stop a working paper daemon over a file it never opens.
///
/// ⚠ Since the credential FILE store was removed (2026-10-07) the credential store and the
/// settings rows are ONE file, so an unreadable credential store is an unreadable settings
/// database too — and THAT row refuses on its own, armed or not (see
/// `a_genuinely_unreadable_store_degrades_settings_and_credentials_together`). What this test
/// still pins is the credential row's OWN computed level: `Warn`, never a `Fail` it cannot justify.
#[test]
fn an_unreadable_credential_store_degrades_when_nothing_is_armed_for_live() {
    let (root, settings) = project("badstore");
    plant_unreadable_store(&settings);
    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(level_of(&r, "credential store"), Level::Warn, "{r:#?}");
    assert!(r.failed(true), "…and --strict is the audience that wants it counted");
    let _ = std::fs::remove_dir_all(&root);
}

/// The disposition itself, driven directly — no filesystem, every branch, and the property that
/// makes the FAIL branch actionable: it names every arming source in one pass.
#[test]
fn the_unreadable_store_disposition_is_decided_by_the_arming_verdict_alone() {
    use vike_config::LiveIntentVerdict as V;
    assert_eq!(unreadable_store_finding("boom", &V::Unarmed).level, Level::Warn);

    // Every source at once, from the REAL verdict function rather than a hand-built list, so a
    // source added there is named here without an edit.
    let every = vike_config::Flags {
        tradehub_live: true,
        poly_exec: true,
        poly_reconcile: true,
        ..Default::default()
    };
    let all = vike_config::armed_for_live(Some(every));
    assert!(all.evidence().len() > 1, "{all:?}");
    let f = unreadable_store_finding("boom", &all);
    assert_eq!(f.level, Level::Fail);
    for s in all.evidence() {
        assert!(f.detail.contains(s.source), "every source in ONE pass: {f:?}");
    }
    assert!(
        f.detail.contains(vike_config::TRADEHUB_LIVE_ARMING.source),
        "…including the NODE-scoped source, which is the one a switchless venue has: {f:?}"
    );
    assert!(f.detail.contains("boom"), "the store layer's own message survives: {f:?}");

    // ⚠ …and the third state. "Could not tell" refuses like an arm, and says WHY rather than
    // borrowing the armed wording, which would name a live venue nobody established.
    let u = unreadable_store_finding("boom", &V::Undetermined);
    assert_eq!(u.level, Level::Fail, "unknown must not degrade: {u:?}");
    assert!(u.detail.contains("could not be determined"), "{u:?}");
    assert_eq!(
        u.detail,
        "boom. …and whether this box is ARMED FOR LIVE could not be determined, because the \
         settings tree did not load — so `flags.tradehub_live` and the other arming rows have no \
         resolved value. An unreadable store is only a tolerable degrade on a box known to be \
         paper, and this one is not known to be anything. Fix the settings failure reported \
         above first; this row is a consequence of it.",
        "it must not claim evidence: {u:?}"
    );
}

/// **THE RESIDUAL THIS CHANGE CLOSED is now structurally UNREACHABLE, and this proves the
/// stronger property that replaced it.** The residual: a box armed ONLY by `flags.tradehub_live`
/// — no `{VENUE}_MAINNET` anywhere, the shape of every box live on one of the nine SWITCHLESS
/// venues — with its credential store unreadable, used to WARN and start all-paper instead of
/// refusing, because the node-scoped flag was invisible to the disposition that decided.
///
/// ⚠ **`docs/decisions/0086` retired the fixture that reproduced it, not the property.** The
/// scenario required `flags.tradehub_live` to be READABLE (a row) while the credential store was
/// UNREADABLE (a broken credential FILE) — two INDEPENDENT files under the old design. Under one
/// database (0054/0086) they are the SAME file: the settings rows and the credential table sit
/// in one `vike.db`, opened by one connection, so "the flag row reads fine but the credential
/// read fails" cannot be constructed at all any more — a store that will not open loses BOTH at
/// once: the `tradehub_live` row that would have proven the box armed is exactly as unreadable
/// as the credential it would have armed. The credential disposition therefore degrades to its
/// SAFE default (no provable arming ⇒ `Warn`, never a `Fail` it cannot actually justify) — and
/// the box still refuses to start, but for the honest reason: the settings database itself could
/// not be opened, a problem no box may run past, armed or not.
#[test]
fn a_genuinely_unreadable_store_degrades_settings_and_credentials_together() {
    let (root, settings) = project("badstore-node-armed");
    plant_rows(
        &settings,
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "flags".to_string(),
                key: "tradehub_live".to_string(),
                value: "true".to_string(),
            }],
            ..Default::default()
        },
    );
    // Corrupt the ONE file AFTER the plant closed it — the write already landed; this
    // simulates a box whose database has since gone bad (disk corruption, a botched restore),
    // not a fixture that never wrote one.
    std::fs::write(vike_secrets::db_path_in(&settings), b"not a sqlite file").unwrap();

    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    // The settings half fails outright — the store genuinely could not be opened, and that is
    // unconditional: no armed-state computation can rescue it.
    let rows = find_of(&r, "settings database");
    assert_eq!(rows.level, Level::Fail, "{r:#?}");
    assert!(r.failed(false), "an unopenable settings database must refuse, armed or not");
    assert_eq!(
        exit_rung(&r, false),
        Exit::Failed,
        "a broken store cures nothing by itself: a refusal"
    );
    // The credential half's OWN disposition is COMPUTED from the armed-state, and the
    // armed-state is unknowable now — the very row that would have proven it is behind the
    // same unopenable file. It degrades to the safe default rather than claiming evidence it
    // does not have.
    let cred = find_of(&r, "credential store");
    assert_eq!(cred.level, Level::Warn, "{r:#?}");
    // …and, crucially, nothing here can be misread as the row's `true` having been honoured:
    // the row is unreadable, not merely absent, and no finding claims otherwise.
    assert!(
        !r.findings.iter().any(|f| f.detail.contains("tradehub_live")),
        "an unopenable store names no row from it: {r:#?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// …and the flag arms the disposition ONLY when the store is unreadable. An armed box whose
/// store is fine is a correctly configured live node, not a finding — this verb detects a false
/// belief, it does not object to going live.
#[test]
fn the_node_scoped_flag_is_not_itself_a_finding() {
    let (root, settings) = project("node-armed-ok");
    plant_rows(
        &settings,
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "flags".to_string(),
                key: "tradehub_live".to_string(),
                value: "true".to_string(),
            }],
            ..Default::default()
        },
    );
    write_credential_row(&settings, "ACME_DEMO_API_KEY", "k");

    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(r.worst(), Level::Ok, "arming is a configuration, not a defect: {r:#?}");
    assert!(!r.failed(true), "not even --strict");
    let _ = std::fs::remove_dir_all(&root);
}

/// A broken settings file is the same refusal the daemon performs, and the message names the
/// file — a check that passed here would contradict the binary it is checking.
#[test]
fn a_broken_settings_row_fails_and_names_the_key() {
    let (root, settings) = project("brokenrow");
    plant_rows(
        &settings,
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "policy".to_string(),
                key: "leverage_max".to_string(),
                value: "\"not a number\"".to_string(),
            }],
            ..Default::default()
        },
    );
    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    // ⚠ A row that will not parse is MARKED, never a hard load error — see the enforcement point
    // this test now proves: `describe_with_source` never `Err`s for it, so the ONLY place this
    // verb can catch it is the explicit `seal_refusal` check above, as a `"settings rows"` FAIL.
    let f = find_of(&r, "settings rows");
    assert_eq!(f.level, Level::Fail, "{r:#?}");
    assert!(f.detail.contains("leverage_max"), "the offending key must be named: {f:?}");
    assert!(r.failed(false));
    let _ = std::fs::remove_dir_all(&root);
}

/// **The cure is printed ROW BY ROW** (decision 0161): a refused row gets a finding naming the exact
/// `config unset` line that removes it, so an operator never composes `section.key` from the
/// loader's pseudo-path. A row that is fine alone gets none.
#[test]
fn a_refused_row_is_named_with_the_line_that_removes_it() {
    let (root, settings) = project("unsetline");
    let row = |section: &str, key: &str, value: &str| vike_secrets::SettingRow {
        section: section.to_string(),
        key: key.to_string(),
        value: value.to_string(),
    };
    plant_rows(
        &settings,
        &vike_secrets::StoredSettings {
            settings: vec![
                row("policy", "max_total_exposure", "500.0"),
                row("preferences", "log_level", "\"info\""),
            ],
            ..Default::default()
        },
    );
    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    let lines: Vec<&str> = r
        .findings
        .iter()
        .filter(|f| f.subject == "settings rows" && f.level == Level::Fail)
        .map(|f| f.detail.as_str())
        .collect();
    assert!(
        lines
            .iter()
            .any(|d| d
                .contains("Remove it with: vike-trader config unset policy.max_total_exposure")),
        "the retired row must come with its removal line: {lines:#?}"
    );
    assert!(
        !lines.iter().any(|d| d.contains("config unset preferences.log_level")),
        "a legal row must not be offered for removal: {lines:#?}"
    );
    assert!(r.failed(false));
    let _ = std::fs::remove_dir_all(&root);
}

/// …and NOT while the seal's row COUNT is off: `config unset` refuses that state (it would hide
/// the erase), so offering its line would be a command that fails. The mark already names the
/// backup as the cure for it.
#[test]
fn no_unset_line_is_offered_while_the_seal_count_is_off() {
    let (root, settings) = project("unsetline-count");
    plant_rows(
        &settings,
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "policy".to_string(),
                key: "max_total_exposure".to_string(),
                value: "500.0".to_string(),
            }],
            ..Default::default()
        },
    );
    // A seal over NINE rows on a table of one: the count the erase detector refuses.
    vike_secrets::hold_write_lock(&settings)
        .execute_batch(
            "INSERT INTO settings_adoption \
             (id, adopted_at, tool_version, files_present, venues_declared, setting_rows, \
              arming_rows) VALUES (1, 'x', 'x', '', 0, 9, 0); COMMIT;",
        )
        .unwrap();
    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    let details: Vec<&str> = r.findings.iter().map(|f| f.detail.as_str()).collect();
    assert!(
        details.iter().any(|d| d.contains("CHANGED since this store was last written to")),
        "precondition: the count mismatch is reported: {details:#?}"
    );
    assert!(
        !details.iter().any(|d| d.contains("Remove it with: vike-trader config unset")),
        "an unset line was offered for a store the verb would refuse: {details:#?}"
    );
    assert!(r.failed(false));
    let _ = std::fs::remove_dir_all(&root);
}

/// **Set-but-unhonoured is a REFUSAL** (ADR 0013 question 2): the operator named the directory,
/// it is not there, and everything downstream degrades to defaults with no error anywhere.
#[test]
fn a_named_settings_directory_that_is_not_there_fails() {
    let (root, settings) = project("named-missing");
    std::fs::remove_dir_all(&settings).unwrap();

    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    let f = find_of(&r, "settings directory");
    assert_eq!(f.level, Level::Fail, "{r:#?}");
    assert!(r.failed(false));
    assert!(
        f.detail.contains(SETTINGS_DIR_ENV),
        "the refusal must name the variable that promised it: {f:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// …and the SAME missing directory reached by the WALK is only a warning. Nobody claimed it was
/// there: a checkout that has never configured anything is the ordinary state of this repo.
#[test]
fn the_same_directory_reached_by_the_walk_is_only_a_warning() {
    let (root, settings) = project("walk-missing");
    std::fs::remove_dir_all(&settings).unwrap();

    let r = inspect(
        Some(&settings),
        DirOrigin::Walk,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(level_of(&r, "settings directory"), Level::Warn, "{r:#?}");
    assert!(!r.failed(false), "an unconfigured checkout is not a failure");
    assert!(r.failed(true), "…but --strict is exactly the audience that wants it to be");
    let _ = std::fs::remove_dir_all(&root);
}

/// No project at all: a warning, and no credential-store row — the directory row already said
/// no account is running, and a second warning for the same fact teaches people to scroll.
#[test]
fn no_settings_directory_warns_once() {
    let r = inspect(
        None,
        DirOrigin::Unresolved,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(level_of(&r, "settings directory"), Level::Warn, "{r:#?}");
    assert!(!r.findings.iter().any(|f| f.subject == "credential store"), "{r:#?}");
    assert!(!r.failed(false));
    assert!(r.failed(true));
}

/// The removed-variable row. ⚠ Unreachable through the shipped binary — `crate::run` refuses
/// first — so it is driven directly here, and the END-TO-END refusal is gated in
/// `crates/vike-trader/tests/shipped_cli/config_check_cli.rs`.
///
/// ⚠ The variable is taken FROM the real table rather than spelled, for two reasons. It keys the
/// assertion on the MECHANISM (whatever is removed is refused, and the refusal carries the line
/// to paste) rather than on one name that a later phase will retire — and a bare `VIKE_*`
/// literal in a `src/` file is harvested as a READ by `crates/vike-model/src/scan.rs`'s literal
/// sweep, which would demand a `vike-trader` `SETTINGS` row for a variable this crate does not read.
#[test]
fn a_removed_variable_is_a_failure_carrying_its_replacement() {
    let removed = vike_config::REMOVED_ENV
        .iter()
        .find(|r| r.key.is_some() && r.echo_value)
        .expect("a removed variable whose value moved to a named key");

    let r = inspect(
        None,
        DirOrigin::Unresolved,
        &map(&[(removed.var, "250")]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    assert_eq!(level_of(&r, "removed environment"), Level::Fail, "{r:#?}");
    let detail = &r.findings[0].detail;
    // `removed.file` holds the SECTION word (`docs/decisions/0086`: there is no settings file to
    // name), and the printed remedy is a `vike-trader config set` row write.
    let section = removed.file;
    assert!(detail.contains(&format!("vike-trader config set {section}.")), "{detail}");
    assert!(detail.contains(removed.key.unwrap()), "…and the key: {detail}");
    assert!(detail.contains("250"), "…with the operator's own value pasted in: {detail}");
}

// -- the exit-code rule ------------------------------------------------------------------------

#[test]
fn strict_promotes_warnings_and_nothing_promotes_an_ok() {
    let ok = Report {
        settings_dir: None,
        origin: DirOrigin::Unresolved,
        findings: vec![finding("a", Level::Ok, "x")],
        store_cures_itself: false,
    };
    assert!(!ok.failed(false) && !ok.failed(true));

    let warn = Report { findings: vec![finding("a", Level::Warn, "x")], ..ok.clone() };
    assert!(!warn.failed(false));
    assert!(warn.failed(true));

    let fail = Report { findings: vec![finding("a", Level::Fail, "x")], ..ok.clone() };
    assert!(fail.failed(false) && fail.failed(true));
}

/// A refusal is 1, the code the server install's supervisor PARKS a daemon on; a settings store that could not be read
/// NOW (it cures itself) is 3, the rung it retries, whatever else failed beside it; a pass stays 0 either way.
#[test]
fn a_store_that_cures_itself_is_the_retry_rung_and_only_a_refusal_is_one() {
    let ok = Report {
        settings_dir: None,
        origin: DirOrigin::Unresolved,
        findings: vec![finding("a", Level::Ok, "x")],
        store_cures_itself: false,
    };
    let fail = Report { findings: vec![finding("a", Level::Fail, "x")], ..ok.clone() };
    let busy = Report { store_cures_itself: true, ..fail.clone() };
    assert_eq!(exit_rung(&ok, false), Exit::Ok);
    assert_eq!(exit_rung(&fail, false), Exit::Failed);
    assert_eq!(Exit::Failed as u8, 1, "the supervisor parks on exactly this number");
    assert_eq!(exit_rung(&busy, false), Exit::Connect);
    assert_eq!(exit_rung(&busy, true), Exit::Connect);
    assert_eq!(Exit::Connect as u8, 3, "the after_help names it");
    assert_eq!(exit_rung(&Report { store_cures_itself: true, ..ok }, true), Exit::Ok);
}

#[test]
fn the_level_words_are_pinned() {
    assert_eq!(Level::Ok.as_str(), "ok");
    assert_eq!(Level::Warn.as_str(), "warn");
    assert_eq!(Level::Fail.as_str(), "fail");
    // The human column is derived from the wire word: the bytes the old hand table printed.
    assert_eq!([Level::Ok.tag(), Level::Warn.tag(), Level::Fail.tag()], ["OK  ", "WARN", "FAIL"]);
    assert!(Level::Ok < Level::Warn && Level::Warn < Level::Fail, "worst() depends on this");
}

// -- redaction ---------------------------------------------------------------------------------

/// No credential VALUE reaches a finding, whatever the store holds — the store is disclosed by
/// COUNT, and no key NAME is printed either.
#[test]
fn no_finding_carries_a_credential() {
    const LEAK: &str = "sk-do-not-print-me";
    let (root, settings) = project("redact");
    write_store(&settings, &format!("ACME_LIVE_API_KEY={LEAK}\nOKX_DEMO_API_PASSPHRASE={LEAK}\n"));

    let r = inspect(
        Some(&settings),
        DirOrigin::Named,
        &map(&[]),
        vike_secrets::CredentialScope::Full,
        &no_tradehub(),
    );
    let rendered = format!("{r:#?}");
    assert!(!rendered.contains(LEAK), "a credential VALUE leaked: {rendered}");
    assert!(!rendered.contains("ACME_LIVE_API_KEY"), "a credential NAME leaked: {rendered}");
    assert!(rendered.contains("2 key(s)"), "…and the count is what IS disclosed: {rendered}");
    // …and the same property on the SERIALIZED document, which is what a monitor scrapes.
    let json = serde_json::to_string(&report_json(&r, false)).unwrap();
    assert!(!json.contains(LEAK) && !json.contains("ACME_LIVE_API_KEY"), "{json}");
    let _ = std::fs::remove_dir_all(&root);
}

// -- arg parsing + the printers ----------------------------------------------------------------

#[test]
fn flags_parse_and_default_to_the_human_non_strict_view() {
    assert_eq!(parse_args(std::iter::empty()).unwrap(), CheckCommand::default());
    let a = parse_args(["--json", "--strict"].map(String::from).into_iter()).unwrap();
    assert!(a.json && a.strict);
}

#[test]
fn a_bad_flag_is_a_clean_error() {
    assert!(parse_args(["--nope".to_string()].into_iter()).unwrap_err().contains("--nope"));
    assert!(parse_args(["--json=1".to_string()].into_iter()).unwrap_err().contains("--json"));
    assert!(parse_args(["-h".to_string()].into_iter()).unwrap_err().is_help());
}

#[test]
fn usage_documents_both_flags_and_the_exit_contract() {
    let usage = crate::cmd::config::help_of("check");
    for needle in ["Usage:", "--json", "--strict", "exit 0", "exit 1"] {
        assert!(usage.contains(needle), "the help must mention {needle}");
    }
}

#[test]
fn both_printers_render_every_level_without_panicking() {
    let r = Report {
        settings_dir: Some(PathBuf::from("/srv/x/settings")),
        origin: DirOrigin::Named,
        findings: vec![
            finding("ok row", Level::Ok, "fine"),
            finding("warn row", Level::Warn, "a degrade"),
            // a MULTI-LINE detail, the shape `refuse_removed_env` returns
            finding("fail row", Level::Fail, "first line\nsecond line\n"),
        ],
        store_cures_itself: false,
    };
    print_human(&r, false);
    print_human(&r, true);
    let doc = report_json(&r, false);
    for field in
        ["settings_dir", "settings_dir_origin", "strict", "ok", "failures", "warnings", "findings"]
    {
        assert!(doc.get(field).is_some(), "missing {field}");
    }
    assert_eq!(doc["ok"], serde_json::Value::Bool(false));
    assert_eq!(doc["failures"], serde_json::json!(1));
    assert_eq!(doc["warnings"], serde_json::json!(1));
    // …and the empty-directory header path.
    print_human(
        &Report {
            settings_dir: None,
            origin: DirOrigin::Unresolved,
            findings: vec![],
            store_cures_itself: false,
        },
        false,
    );
}

/// ⚠ A killed writer's journal and a busy store cure themselves: told to restore, an operator would lose every commit since
/// the backup, right after the same line said nothing is corrupt. A store that truly will not open is still told.
#[test]
fn a_store_that_cures_itself_is_never_told_to_restore_and_a_broken_one_still_is() {
    let of = |kind| {
        store_unreadable_words(&vike_secrets::StoreError {
            path: PathBuf::from("/x/vike.db"),
            kind,
        })
    };
    let journal = of(vike_secrets::StoreErrorKind::ReadOnlyRollback);
    assert!(!journal.contains("from the box's nightly backup"), "{journal}");
    assert!(journal.contains("vike-trader secrets ls"), "{journal}");
    assert!(!of(vike_secrets::StoreErrorKind::StoreBusy).contains("from the box's nightly backup"));
    assert!(
        of(vike_secrets::StoreErrorKind::ForeignKeys).contains("from the box's nightly backup")
    );
}
