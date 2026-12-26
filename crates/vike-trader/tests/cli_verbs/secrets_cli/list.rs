//! `ls` and `path` over a case's settings database — the key names, the account rows and the
//! names no account owns — the permission findings, and a leftover `.env` that is no finding at
//! all.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use super::{BIN, Case, SAMPLE, SAMPLE_ACCOUNT, stderr, stdout};

/// The indented lines under the human listing's heading that contains `heading`, up to the next
/// flush-left line. Every heading `ls` prints is flush left and every entry under one is
/// indented, so this is ONE section and nothing of its neighbours — what lets a case assert a
/// section EXACTLY rather than search the whole text for a name that may sit in another one.
pub(super) fn section<'a>(text: &'a str, heading: &str) -> Vec<&'a str> {
    text.lines()
        .skip_while(|l| !l.contains(heading))
        .skip(1)
        .take_while(|l| l.starts_with(' '))
        .collect()
}

/// `ls` names the store it read, prints every key NAME — the deployment's and an account's,
/// the latter by the name the store filed it under — and no value.
#[test]
fn list_prints_key_names_and_never_a_value() {
    let c = Case::new("list");
    c.write_store(SAMPLE);
    let id = c.seed_accounts(&[SAMPLE_ACCOUNT])[0];
    let before = std::fs::read(c.db()).unwrap();

    let out = c.run("ls");
    assert!(out.status.success(), "ls failed: {}", stderr(&out));
    let (text, err) = (stdout(&out), stderr(&out));
    assert!(text.contains("TARDIS_API_KEY"), "{text}");
    assert!(text.contains("DATABENTO_API_KEY"), "{text}");
    let account_key = vike_secrets::account_credential_name("binance", id, "API_KEY");
    assert!(text.contains(&account_key), "the account's key, by its row name: {text}");
    assert!(text.contains("5 secret(s)"), "{text}");
    assert!(text.contains("settings DATABASE"), "ls must name the store it read: {text}");
    assert!(text.contains(&c.db().display().to_string()), "{text}");
    // The store is split (`create_store`), so the hub keys' table is in keys.db, not settings.db.
    let keys = vike_secrets::keys_db_path_in(c.dir()).display().to_string();
    assert!(err.contains(&format!("the `hub_key` table of {keys}")), "{err}");
    for value in
        ["sup3r-s3cr3t-value", "key-abcd1234", "quoted-pass", "acct-key-5678", "acct-s3cr3t"]
    {
        assert!(
            // secret-absent: a stored credential value never reaches a stream
            !text.contains(value) && !err.contains(value),
            "a VALUE reached a stream: {text}{err}"
        );
    }

    // Reading is read-only: the store is byte-identical afterwards.
    assert_eq!(std::fs::read(c.db()).unwrap(), before);
}

/// No store is not an error — it is the live gate, and `ls` says so in words an operator can act
/// on rather than failing. A box with no store has no account table either: both headings print,
/// at zero.
#[test]
fn list_with_no_store_reports_the_live_gate() {
    let c = Case::new("list-absent");
    let out = c.run("ls");
    assert!(out.status.success(), "an absent store must not be an error: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("no store found"), "{text}");
    assert!(text.contains("no account is running"), "decision 0156: {text}");
    assert!(!text.contains("paper"), "an account never becomes paper: {text}");
    assert!(text.contains("0 secret(s)"), "{text}");
    assert!(text.contains("0 account(s) in the account table:"), "{text}");
    assert!(text.contains("0 name(s) no account owns"), "{text}");
}

/// `path` is the command an operator runs when they cannot tell where the store is. It opens
/// nothing, so it works whatever state the store is in, and it says how to create one.
#[test]
fn path_reports_the_store_and_how_to_create_it() {
    let c = Case::new("path");

    let out = c.run("path");
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    // The files `secrets init` creates: a store is born split. The case's directory IS the settings directory.
    for file in [vike_secrets::split_db_path_in(c.dir()), vike_secrets::keys_db_path_in(c.dir())] {
        assert!(text.contains(&format!("{} (absent)", file.display())), "{text}");
    }
    assert!(text.contains("secrets init"), "the hint must say how to create one: {text}");
    assert!(!c.db().exists(), "`path` must not have created anything");

    c.write_store(SAMPLE);
    let out = c.run("path");
    let text = stdout(&out);
    assert!(text.contains("present"), "{text}");
    assert!(!text.contains("secrets init"), "the create hint must not persist once it exists");
    assert!(!text.contains("sup3r-s3cr3t-value"), "a VALUE reached stdout: {text}");
}

/// **A split store that LOST its `settings.db` gets the store's refusal, never the create-one hint**: `secrets init`
/// refuses there, and the cure is the backups. The boot refuses it before `path` runs (`vike_boot`'s
/// `SettingsDbMissing` step), so the command fails, and `path`'s own arm says the same should it ever run there.
#[test]
fn path_on_an_orphan_keys_db_names_the_missing_settings_db() {
    let c = Case::new("path-orphan");
    let keys = vike_secrets::keys_db_path_in(c.dir());
    std::fs::create_dir_all(keys.parent().expect("keys.db lives in a directory")).unwrap();
    std::fs::write(&keys, b"not a real sqlite file, and nothing here opens it").unwrap();

    let out = c.run("path");
    assert!(!out.status.success(), "a store with no settings.db is a refusal: {}", stdout(&out));
    let (text, err) = (stdout(&out), stderr(&out));
    assert!(err.contains("MISSING"), "{err}");
    assert!(err.contains("settings/db/backups/"), "the cure must be named: {err}");
    assert!(!text.contains("secrets init"), "a creation refuses here: {text}");
}

/// **Both subcommands report an exposed store, at every mode that exposes it** — the settings
/// database, the one store, asked through `vike_secrets::permission_warning`, which `stat`s the file
/// without reading a byte of it.
///
/// The loop is the point: any single mode would pass with a predicate as wrong as `mode == 0o666`.
/// 0640 (group READ) and 0620 (group WRITE — the worse one, since it lets somebody substitute the
/// keys an order is signed with) both have to fire, and 0600 has to stay SILENT.
///
/// ⚠ Unix only: the finding is an `st_mode` question, and `permission_warning` is a `None`-returning
/// no-op on Windows.
#[cfg(unix)]
#[test]
fn both_subcommands_warn_about_a_store_readable_beyond_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let c = Case::new("perms");
    c.write_store(SAMPLE);

    for mode in [0o640, 0o604, 0o620, 0o644, 0o666] {
        std::fs::set_permissions(c.db(), std::fs::Permissions::from_mode(mode)).unwrap();
        for sub in ["path", "ls"] {
            let out = c.run(sub);
            let err = stderr(&out);
            assert!(
                out.status.success(),
                "a finding is never a refusal — `{sub}` must still succeed at {mode:04o}: {err}"
            );
            assert!(
                err.contains("readable beyond its owner") && err.contains(&format!("{mode:04o}")),
                "`secrets {sub}` must warn at mode {mode:04o}, got: {err:?}"
            );
            assert!(err.contains("chmod 600"), "the warning must say the fix: {err:?}");
            // secret-absent: the permission warning never quotes a stored value
            assert!(!err.contains("sup3r-s3cr3t-value"), "a VALUE reached stderr: {err}");
        }
    }

    std::fs::set_permissions(c.db(), std::fs::Permissions::from_mode(0o600)).unwrap();
    for sub in ["path", "ls"] {
        let err = stderr(&c.run(sub));
        assert!(!err.contains("readable beyond its owner"), "0600 must not warn on `{sub}`: {err}");
    }
}

/// The probe must not become a disguised READ: `path` opens nothing, so it keeps working on a store
/// this process could not read at all.
#[cfg(unix)]
#[test]
fn path_still_opens_nothing_when_it_warns() {
    use std::os::unix::fs::PermissionsExt;

    let c = Case::new("perms-noread");
    c.write_store(SAMPLE);
    std::fs::set_permissions(c.db(), std::fs::Permissions::from_mode(0o007)).unwrap();

    let out = c.run("path");
    let (text, err) = (stdout(&out), stderr(&out));
    assert!(out.status.success(), "`path` must not need read access: {err}");
    assert!(text.contains("present"), "{text}");
    assert!(err.contains("readable beyond its owner"), "{err:?}");
    // secret-absent: `path` opens nothing, so no stored value can reach a stream
    assert!(!text.contains("sup3r-s3cr3t-value") && !err.contains("sup3r-s3cr3t-value"));

    // Restore before `Drop`'s `remove_dir_all` runs.
    std::fs::set_permissions(c.db(), std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// **A split store's 0644 `keys.db` — every venue key — is reported by both subcommands**, beside an owner-only
/// `settings.db`: the finding covers every file of the store, not only the one `db_path_in` answers.
#[cfg(unix)]
#[test]
fn both_subcommands_warn_about_an_exposed_keys_db() {
    use std::os::unix::fs::PermissionsExt;

    let c = Case::new("perms-keys");
    c.write_store(SAMPLE);
    let keys = vike_secrets::keys_db_path_in(c.dir());
    assert!(keys.is_file(), "premise: the store is born split");
    std::fs::set_permissions(c.db(), std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o644)).unwrap();

    for sub in ["path", "ls"] {
        let out = c.run(sub);
        let err = stderr(&out);
        assert!(out.status.success(), "a finding is never a refusal — `{sub}`: {err}");
        assert!(
            err.contains(&format!("chmod 600 {}", keys.display())),
            "`secrets {sub}` must name the exposed keys.db: {err:?}"
        );
        // secret-absent: the permission warning never quotes a stored value
        assert!(!err.contains("sup3r-s3cr3t-value"), "a VALUE reached stderr: {err}");
    }
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// A store that EXISTS and cannot be read is a clean failure, never a silent "no credentials".
/// Bytes that are not a database where the database belongs are the portable stand-in.
#[test]
fn an_unreadable_store_is_a_clean_error() {
    let c = Case::new("unreadable");
    std::fs::create_dir_all(c.db().parent().unwrap()).unwrap();
    std::fs::write(c.db(), b"this is not a sqlite database, and it is not empty either").unwrap();

    let out = c.run("ls");
    assert!(!out.status.success(), "an unopenable store must fail");
    assert!(stderr(&out).contains("could not be read"), "{}", stderr(&out));
    assert!(!stdout(&out).contains("secret(s)"), "partial output leaked");
}

/// Help is normal output, on stdout — `tests/cli_verbs/help_cli.rs` is the gate that says so for every
/// surface — its `Commands:` table is the plane's roster, the account table's verbs moved to
/// `account` — and it names the one store.
#[test]
fn help_is_listed_at_the_top_level_and_succeeds() {
    let out = Command::new(BIN).arg("--help").output().unwrap();
    assert!(out.status.success());
    assert!(stdout(&out).contains("secrets"), "the top-level help must list the command");

    let out = Command::new(BIN).args(["secrets", "--help"]).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success());
    let page = stdout(&out);
    let rows: Vec<&str> = page
        .lines()
        .skip_while(|l| l.trim() != "Commands:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    for verb in ["ls", "path", "set", "rm", "init", "copy-hub-keys", "ibc-start", "ibkr-cp-login"] {
        assert!(rows.contains(&verb), "`secrets --help` must list `{verb}`: {rows:?}");
    }
    for gone in ["list", "delete", "accounts", "account", "set-book", "confirm"] {
        assert!(!rows.contains(&gone), "`{gone}` is retired or moved, never listed: {rows:?}");
    }
    assert!(page.contains("settings/rows/settings.db"), "{page}");
}

/// A DEPLOYMENT-shaped case: `<dir>/settings/` is the settings directory and `<dir>/.env` is the
/// pre-#1084 credential store sitting beside it. `VIKE_SETTINGS_DIR` names the directory outright,
/// which is what every shipped unit does.
///
/// ⚠ **A BOUND `tempfile::TempDir`** — see [`Case`] for why.
struct Deployment {
    /// BOUND, so its `Drop` removes the tree even on the panic path.
    root: tempfile::TempDir,
}

impl Deployment {
    fn new(tag: &str) -> Self {
        let root = tempfile::Builder::new()
            .prefix(&format!("vike-trader-legacy-{tag}-"))
            .tempdir()
            .expect("tempdir");
        std::fs::create_dir_all(root.path().join("settings")).unwrap();
        Deployment { root }
    }

    /// The project root — the directory `settings/` and the legacy `.env` sit in.
    fn dir(&self) -> &std::path::Path {
        self.root.path()
    }

    /// The pre-#1084 store: `<project>/.env`.
    fn legacy(&self) -> PathBuf {
        self.dir().join(".env")
    }

    /// Make the settings DATABASE hold `text` — see `super::support::seed_store`.
    fn write_store(&self, text: &str) {
        super::support::seed_store(&self.dir().join("settings"), text);
    }

    fn run(&self, sub: &str) -> Output {
        Command::new(BIN)
            .args(["secrets", sub])
            .stdin(Stdio::null())
            .env("VIKE_SETTINGS_DIR", self.dir().join("settings"))
            .output()
            .expect("the vike-trader binary must run")
    }
}

/// **The POSITIVE proof for both fixture shapes in this file**: dropping the handle removes the
/// tree, and the PROJECT [`Deployment`] resolves is its own root (a `vike.toml` planted there is
/// what the shipped binary refuses, naming the planted path).
#[test]
fn the_fixtures_are_owned_and_the_deployment_project_is_its_own_tempdir() {
    let case_path;
    {
        let c = Case::new("hermetic");
        case_path = c.dir().to_path_buf();
        c.write_store(SAMPLE);
        assert!(c.db().starts_with(&case_path), "the store must be inside this case's own dir");
    }
    assert!(
        !case_path.exists(),
        "`Case` must remove itself when it goes out of scope: {} survived",
        case_path.display()
    );

    let deployment_path;
    {
        let d = Deployment::new("hermetic");
        deployment_path = d.dir().to_path_buf();
        assert!(d.run("path").status.success(), "an unplanted deployment runs normally");

        let planted = deployment_path.join("vike.toml");
        std::fs::write(&planted, "").expect("plant the refused file");
        let out = d.run("path");
        assert!(!out.status.success(), "a `vike.toml` beside the settings directory is refused");
        let err = stderr(&out);
        assert!(
            err.contains(&planted.display().to_string()),
            "the refusal must name the file this fixture planted: {err}"
        );
    }
    assert!(
        !deployment_path.exists(),
        "`Deployment` must remove itself when it goes out of scope: {} survived",
        deployment_path.display()
    );
}

/// The value inside the leftover `.env`. Distinctive so "never reads the contents" is a real assert.
const LEGACY_BODY: &str = "BINANCE_LIVE_API_SECRET=leftover-s3cr3t-never-printed\n";

/// **A leftover pre-#1084 `<project>/.env` is no finding at all** — nothing reads a credential from
/// a file since the credential FILE store was removed (2026-10-07), and that `.env` is every daemon
/// unit's systemd `EnvironmentFile=`. Both verbs succeed, name nothing about it, never read its
/// contents and create nothing.
#[test]
fn a_project_env_file_beside_an_absent_store_is_no_finding() {
    let d = Deployment::new("absent");
    std::fs::write(d.legacy(), LEGACY_BODY).unwrap();

    for sub in ["path", "ls"] {
        let out = d.run(sub);
        let (text, err) = (stdout(&out), stderr(&out));
        assert!(out.status.success(), "`{sub}` must succeed: {err}");
        assert!(
            // secret-absent: the leftover file's planted credential value is never read out
            !err.contains("leftover-s3cr3t") && !text.contains("leftover-s3cr3t"),
            "the file's CONTENTS were read: {err:?} / {text:?}"
        );
    }

    assert_eq!(std::fs::read_to_string(d.legacy()).unwrap(), LEGACY_BODY);
    assert!(!d.dir().join("settings").join("db").exists(), "a READ verb created a store");
}

/// **A `.env` beside a store that EXISTS is silent** — that is a systemd `EnvironmentFile`, not a
/// leftover, and the CI box's recorder ships one.
#[test]
fn a_project_env_file_beside_a_present_store_is_no_finding() {
    let d = Deployment::new("present");
    std::fs::write(d.legacy(), LEGACY_BODY).unwrap();
    d.write_store(SAMPLE);

    // Nothing in the workspace builds a `.env` path any more, so there is no report to deny: what
    // must hold is that the verb answers from the store that loaded, and names it.
    let db = vike_secrets::db_path_in(&d.dir().join("settings")).display().to_string();
    for sub in ["path", "ls"] {
        let out = d.run(sub);
        assert!(out.status.success(), "`{sub}` must succeed: {}", stderr(&out));
        assert!(stdout(&out).contains(&db), "`{sub}` names the store: {}", stdout(&out));
    }
}

/// **Neither present ⇒ the create-one hint alone.** A fresh install is the common case and must not
/// grow a warning about a file that is not there.
#[test]
fn no_store_and_no_leftover_keeps_the_create_one_hint_alone() {
    let d = Deployment::new("neither");

    let out = d.run("path");
    let (text, err) = (stdout(&out), stderr(&out));
    assert!(out.status.success(), "{err}");
    assert!(text.contains("no credential store here"), "{text}");
    assert!(text.contains("secrets init"), "{text}");
}

#[test]
fn an_unknown_subcommand_fails_without_touching_any_file() {
    let c = Case::new("unknown");
    c.write_store(SAMPLE);
    let before = std::fs::read(c.db()).unwrap();
    let out = c.run_raw(&["frobnicate"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unrecognized subcommand"));
    assert_eq!(std::fs::read(c.db()).unwrap(), before);
}

/// **`ls` prints the ACCOUNT ROWS, each with the key names filed against it, and the names no
/// account owns** — read off the account table (decision 0156 item 6), never derived from a name.
///
/// Every shape a row takes is here: the unlabelled account (`(default)`), a labelled one, an
/// INACTIVE one (still a row, its names still its own) and one that holds no credential yet. Beside
/// them, a name planted BY NAME and spelled exactly as the retired `{VENUE}_{TIER}_{FIELD}` grammar
/// spelled the unlabelled bybit demo key: it is a deployment row, so it is listed under the names no
/// account owns and under NO account — a name makes no account, whatever it spells.
#[test]
fn list_prints_the_account_rows_and_the_names_each_owns() {
    let c = Case::new("accounts");
    let ids = c.seed_accounts(&[
        ("bybit", "demo", None, &[("API_KEY", "key-default"), ("API_SECRET", "secret-default")]),
        ("bybit", "demo", Some("ALT"), &[("API_KEY", "key-alt"), ("API_SECRET", "secret-alt")]),
        ("okx", "live", Some("SPARE"), &[]),
    ]);
    let (unlabelled, alt, spare) = (ids[0], ids[1], ids[2]);
    vike_secrets::edit_account_in_unjournalled(
        c.dir(),
        vike_secrets::AccountEdit::SetActive { id: alt, active: false },
    )
    .expect("deactivate the ALT row");
    c.write_store("BYBIT_DEMO_API_KEY=key-by-name\nTARDIS_API_KEY=key-tardis\n");

    let out = c.run("ls");
    let (text, err) = (stdout(&out), stderr(&out));
    assert!(out.status.success(), "{err}");

    let filed = |id: i64, field: &str| {
        format!("      {}", vike_secrets::account_credential_name("bybit", id, field))
    };
    assert!(text.contains("3 account(s) in the account table:"), "{text}");
    assert_eq!(
        section(&text, "account(s) in the account table:"),
        vec![
            format!("  #{unlabelled} bybit/demo (default)"),
            filed(unlabelled, "API_KEY"),
            filed(unlabelled, "API_SECRET"),
            format!("  #{alt} bybit/demo ALT  INACTIVE"),
            filed(alt, "API_KEY"),
            filed(alt, "API_SECRET"),
            format!("  #{spare} okx/live SPARE"),
            "      (no credential stored yet)".to_string(),
        ],
        "every row, by id, with the names filed against it: {text}"
    );
    assert!(text.contains("2 name(s) no account owns"), "{text}");
    assert_eq!(
        section(&text, "name(s) no account owns"),
        vec!["  BYBIT_DEMO_API_KEY", "  TARDIS_API_KEY"],
        "a name filed against no account is no account's, whatever it spells: {text}"
    );
    assert!(text.contains("6 secret(s)"), "the key list is every live name: {text}");

    for value in
        ["key-default", "secret-default", "key-alt", "secret-alt", "key-by-name", "key-tardis"]
    {
        assert!(
            // secret-absent: a stored credential value never reaches a stream
            !text.contains(value) && !err.contains(value),
            "a credential VALUE reached a stream: {text}{err}"
        );
    }
    assert!(!text.contains(" DEFAULT"), "the refused label spelling must not be printed: {text}");
}

/// A store whose names are filed against NO account row still prints both headings: zero accounts
/// — names make none — and every name as no account's.
#[test]
fn a_store_with_no_account_row_lists_zero_accounts_and_every_name_unowned() {
    let c = Case::new("no-accounts");
    // An attribution code and a sidecar path: real store contents, and neither is an account's.
    c.write_store("OKX_BROKER_CODE=abc\nJFOREX_BRIDGE_JAR=/tmp/x.jar\n");
    let out = c.run("ls");
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains("0 account(s) in the account table:"), "{text}");
    assert!(section(&text, "account(s) in the account table:").is_empty(), "{text}");
    assert_eq!(
        section(&text, "name(s) no account owns"),
        vec!["  JFOREX_BRIDGE_JAR", "  OKX_BROKER_CODE"],
        "{text}"
    );
}
