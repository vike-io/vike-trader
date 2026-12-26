//! The ACTIVE daemon profile, judged by the daemon's own loader through a stand-in tradehub.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use vike_secrets::profile_store::{
    MountRow, ProfileKind, ProfileOperatorWrite, ProfileRecord, ProfileRow, set_active,
    store_profile,
};

use super::{Case, both, stdout};

/// A one-mount polymarket body: a `symbol` is all a paper mount needs.
fn mount() -> MountRow {
    let mut m = MountRow::new(0, "polymarket", "PredictionMarket");
    m.symbol = Some("TOK".to_string());
    m
}

/// The case's tree: one well-formed settings row, then `mount` (with `params`) stored as the
/// ACTIVE daemon profile `name` through the profile writer — never through `ProfileDaemon`, which
/// would refuse the retired shape before it reached the store.
fn store_active(
    c: &Case,
    name: &str,
    mount: MountRow,
    params: BTreeMap<(i64, String), String>,
) -> ProfileRecord {
    c.seed(&[("policy", "order_value_max", "250")]);
    let db = vike_secrets::db_path_in(&c.settings());
    let stored = ProfileRecord {
        row: ProfileRow {
            name: name.to_string(),
            kind: ProfileKind::Daemon,
            active: false,
            note: None,
        },
        mounts: vec![mount],
        params,
        settings: BTreeMap::new(),
        recorder: None,
    };
    let write = ProfileOperatorWrite::claim("vike-trader config check test");
    store_profile(&db, &stored, &write, 1, vike_model::AssetClass::SQL_WORDS).unwrap();
    set_active(&db, ProfileKind::Daemon, name, &write, 1, vike_model::AssetClass::SQL_WORDS)
        .unwrap();
    stored
}

/// Plant `body` as a stand-in `vike-tradehub` under `<root>/stub/`, settled (see the section
/// note). With no argument it exits 0 at once, which is what the settling run passes; with any
/// argument but `--check-profile`, or a `VIKE_SETTINGS_DIR` other than the case's, it exits 9.
/// Shell builtins only: the shipped binary runs with a cleared environment, so no `PATH`.
fn plant(c: &Case, body: &str) -> PathBuf {
    let dir = c.root.join("stub");
    std::fs::create_dir_all(&dir).unwrap();
    let script = format!(
        "#!/bin/sh\n[ $# -eq 0 ] && exit 0\n\
         [ \"$*\" = \"--check-profile\" ] || {{ echo \"stub: argv $*\" >&2; exit 9; }}\n\
         [ \"$VIKE_SETTINGS_DIR\" = \"{}\" ] || {{ echo \"stub: dir $VIKE_SETTINGS_DIR\" >&2; exit 9; }}\n\
         {body}\n",
        c.settings().display()
    );
    let planted = vike_trader::test_support::plant_engine(&dir, "vike-tradehub", &script);
    let settled = vike_trader::test_support::output_retrying_etxtbsy("settle the stand-in", || {
        Command::new(planted.path())
    });
    assert!(settled.status.success(), "the stand-in's settling run: {settled:?}");
    planted.path().to_path_buf()
}

/// A stand-in that answers as the daemon's own loader does for `stored`.
fn judge_like_the_daemon(c: &Case, stored: &ProfileRecord) -> PathBuf {
    let body = match vike_tradehub::profile_rows::rows_to_daemon_profile(stored) {
        Ok(_) => format!(
            "echo \"vike-tradehub: the ACTIVE daemon profile {} loads\"\nexit 0",
            stored.row.name
        ),
        Err(refusal) => format!(
            "while IFS= read -r l; do printf '%s\\n' \"$l\"; done >&2 <<'WORDS'\n\
             vike-tradehub: bad profile row `{}`: {refusal}\nWORDS\nexit 1",
            stored.row.name
        ),
    };
    plant(c, &body)
}

fn check(c: &Case, tradehub: &Path, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["--tradehub", tradehub.to_str().unwrap()];
    args.extend_from_slice(extra);
    c.run(&args)
}

/// Every file under `dir` with its bytes, in path order, bar `state/logs`: the binary's own log
/// file grows on every run (decision 0306, verdict 8) and is not the settings it checks.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let logs = dir.join("state").join(vike_paths::state_path::LOGS_SUBDIR);
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path == logs {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                out.push((path, bytes));
            }
        }
    }
    out.sort();
    out
}

/// **The deploy question.** A stored ACTIVE profile still setting the retired top-level `qty`
/// FAILS the check, quoting the daemon's own refusal and naming the cure — in both views.
#[test]
fn an_active_daemon_profile_with_a_retired_top_level_quantity_fails_in_the_daemons_own_words() {
    let c = Case::new("daemon-retired").with_settings_dir();
    let mut m = mount();
    m.qty = Some(5.0);
    let stored = store_active(&c, "old-shape", m, BTreeMap::new());
    let refusal = vike_tradehub::profile_rows::rows_to_daemon_profile(&stored)
        .expect_err("the daemon's loader refuses a top-level qty");
    assert!(refusal.contains("this profile sets: qty"), "{refusal}");
    let tradehub = judge_like_the_daemon(&c, &stored);

    let o = check(&c, &tradehub, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", both(&o));
    let out = stdout(&o);
    assert!(out.contains("FAIL  daemon profile"), "{out}");
    assert!(out.contains("the ACTIVE daemon profile `old-shape` is REFUSED"), "{out}");
    assert!(out.contains(&refusal), "the daemon's words, verbatim: {out}");
    assert!(out.contains("vike-trader config profile create daemon old-shape"), "the cure: {out}");
    assert!(out.contains("`[strategy.params]`"), "{out}");

    let o = check(&c, &tradehub, &["--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", both(&o));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("valid JSON");
    let row = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["subject"] == "daemon profile")
        .unwrap_or_else(|| panic!("no daemon profile finding: {doc}"));
    assert_eq!(row["level"], "fail", "{doc}");
    assert!(row["detail"].as_str().unwrap().contains(&refusal), "{doc}");
}

/// The same knob under `[strategy.params]` of the mount's strategy FILE loads, and the check
/// passes, with no retired-selection finding.
#[test]
fn the_same_knob_under_strategy_params_passes() {
    let c = Case::new("daemon-params").with_settings_dir();
    let mut m = mount();
    m.strategy_file = Some("market_making/spread_maker.rs".to_string());
    let params = BTreeMap::from([((0, "qty".to_string()), "5.0".to_string())]);
    let stored = store_active(&c, "new-shape", m, params);
    vike_tradehub::profile_rows::rows_to_daemon_profile(&stored)
        .expect("the daemon's loader takes the knob under [strategy.params]");
    let tradehub = judge_like_the_daemon(&c, &stored);

    let o = check(&c, &tradehub, &[]);
    assert!(o.status.success(), "{}", both(&o));
    let out = stdout(&o);
    assert!(out.contains("OK    daemon profile"), "{out}");
    assert!(out.contains("`new-shape` loads through the daemon's own loader"), "{out}");
    assert!(!out.contains("strategy selection"), "no row names a retired column: {out}");
}

/// **A RETIRED `run` row (decision 0297) WARNS, never fails**: the trading daemon refuses to
/// start on an ACTIVE one, and the check prints the fold line rendered from its own rows; a FAIL
/// would hold every daemon the supervisor runs this verb before.
#[test]
fn an_active_retired_run_row_warns_with_the_fold_line() {
    let c = Case::new("daemon-retired-run").with_settings_dir();
    let mut m = mount();
    m.strategy_file = Some("market_making/spread_maker.rs".to_string());
    let stored = store_active(&c, "tradehub", m, BTreeMap::new());
    let db = vike_secrets::db_path_in(&c.settings());
    let run = ProfileRecord {
        row: ProfileRow {
            name: "run-live".to_string(),
            kind: ProfileKind::Run,
            active: false,
            note: None,
        },
        mounts: Vec::new(),
        params: BTreeMap::new(),
        settings: BTreeMap::from([
            ("risk.order_value_max".to_string(), "100000.0".to_string()),
            ("risk.position_value_max".to_string(), "1000000.0".to_string()),
        ]),
        recorder: None,
    };
    let write = ProfileOperatorWrite::claim("vike-trader config check test");
    store_profile(&db, &run, &write, 1, vike_model::AssetClass::SQL_WORDS).unwrap();
    set_active(&db, ProfileKind::Run, "run-live", &write, 1, vike_model::AssetClass::SQL_WORDS)
        .unwrap();
    let tradehub = judge_like_the_daemon(&c, &stored);

    let o = check(&c, &tradehub, &[]);
    assert!(o.status.success(), "a WARN, never a FAIL: {}", both(&o));
    let out = stdout(&o);
    assert!(out.contains("WARN  run profile"), "{out}");
    assert!(
        out.contains(
            "vike-trader config profile create run tradehub --risk.order_value_max 100000.0 \
             --risk.position_value_max 1000000.0"
        ),
        "the fold line, from the row's own values: {out}"
    );
    assert!(out.contains("vike-trader config profile deactivate run"), "{out}");
}

/// **A mount row still holding a RETIRED selection column FAILS, read-only, with the fix**: a
/// strategy is a file, no load reads `strategy_name`/`strategy_rhai`, so the row mounts nothing by
/// it. The row is planted by SQL (no writer writes those columns any more) on a profile that
/// otherwise loads, so the finding is the column's alone; storing the profile again clears it.
#[test]
fn a_row_holding_a_retired_strategy_column_fails_with_the_fix() {
    let c = Case::new("daemon-retired-column").with_settings_dir();
    let mut m = mount();
    m.strategy_file = Some("market_making/spread_maker.rs".to_string());
    let stored = store_active(&c, "named", m, BTreeMap::new());
    vike_secrets::hold_write_lock(&c.settings())
        .execute_batch(
            "UPDATE mount SET strategy_name = 'spread_maker' WHERE profile = 'named'; COMMIT;",
        )
        .expect("the retired column is planted");
    let tradehub = judge_like_the_daemon(&c, &stored);
    let before = snapshot(&c.settings());

    let o = check(&c, &tradehub, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", both(&o));
    let out = stdout(&o);
    assert!(out.contains("FAIL  strategy selection"), "{out}");
    assert!(out.contains("profile `named` mount 0"), "names the row: {out}");
    assert!(out.contains("`strategy_name`"), "names the column: {out}");
    assert!(out.contains("\"spread_maker\""), "names the value: {out}");
    assert!(out.contains("--strategy"), "the fix: {out}");
    assert!(out.contains("OK    daemon profile"), "the profile itself still loads: {out}");
    assert_eq!(snapshot(&c.settings()), before, "the check rewrote nothing");

    let o = check(&c, &tradehub, &["--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", both(&o));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("valid JSON");
    let row = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["subject"] == "strategy selection")
        .unwrap_or_else(|| panic!("no strategy selection finding: {doc}"));
    assert_eq!(row["level"], "fail", "{doc}");

    // Storing the profile again (any writer) clears the column, and the finding goes.
    store_active(&c, "named", stored.mounts[0].clone(), BTreeMap::new());
    let o = check(&c, &tradehub, &[]);
    assert!(o.status.success(), "{}", both(&o));
    assert!(!stdout(&o).contains("strategy selection"), "{}", stdout(&o));
}

/// The retired script path the two tests below plant; its file name is the cure's.
const RETIRED_SCRIPT: &str = "/srv/rhai/b7_donothing/b7_donothing.rhai";

/// Plant `RETIRED_SCRIPT` in `profile`'s retired `strategy_rhai` column, by SQL: no writer
/// writes it any more.
fn plant_retired_script(c: &Case, profile: &str) {
    vike_secrets::hold_write_lock(&c.settings())
        .execute_batch(&format!(
            "UPDATE mount SET strategy_rhai = '{RETIRED_SCRIPT}' WHERE profile = '{profile}'; \
             COMMIT;"
        ))
        .expect("the retired column is planted");
}

/// The `strategy selection` finding of the JSON view.
fn retired_finding(o: &std::process::Output) -> serde_json::Value {
    let doc: serde_json::Value = serde_json::from_str(&stdout(o)).expect("valid JSON");
    doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["subject"] == "strategy selection")
        .unwrap_or_else(|| panic!("no strategy selection finding: {doc}"))
        .clone()
}

/// **The ACTIVE profile's answer, pinned word for word** (the `strategy_rhai` shape STOP 4 of the
/// v0.1.102 deploy met): a FAIL, exit 1, with the re-store cure and nothing about a delete.
#[test]
fn an_active_profile_naming_a_retired_script_fails_word_for_word() {
    let c = Case::new("daemon-retired-script").with_settings_dir();
    let mut m = mount();
    m.strategy_file = Some("market_making/spread_maker.rs".to_string());
    let stored = store_active(&c, "shadow", m, BTreeMap::new());
    plant_retired_script(&c, "shadow");
    let tradehub = judge_like_the_daemon(&c, &stored);

    let o = check(&c, &tradehub, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", both(&o));
    assert!(stdout(&o).contains("FAIL  strategy selection"), "{}", stdout(&o));
    let o = check(&c, &tradehub, &["--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", both(&o));
    let row = retired_finding(&o);
    assert_eq!(row["level"], "fail", "{row}");
    assert_eq!(
        row["detail"],
        format!(
            "profile `shadow` mount 0 names its strategy by the retired `strategy_rhai` column \
             (\"{RETIRED_SCRIPT}\"), which is no longer read: a strategy is a FILE under the \
             project's `strategies/` folder now. Store the profile again naming the file, \
             which clears the column: `vike-trader config profile create daemon shadow … \
             --strategy <folder>/b7_donothing.rhai` (or any stored-profile writer with \
             `[strategy] file = \"<folder>/b7_donothing.rhai\"`)"
        ),
        "{row}"
    );
}

/// **"Retired names just stop being read": the same row in an INACTIVE profile WARNS and the
/// check passes**, naming the profile, the row and both cures — so a leftover profile no load
/// reads cannot hold every daemon behind the supervisor's pre-flight (STOP 4 of the v0.1.102
/// deploy). `--strict` still counts it, and activating the profile turns it back into the FAIL.
#[test]
fn an_inactive_profile_naming_a_retired_script_warns_and_passes() {
    let c = Case::new("daemon-retired-inactive").with_settings_dir();
    let mut m = mount();
    m.strategy_file = Some("market_making/spread_maker.rs".to_string());
    store_active(&c, "tradehub-oanda-shadow", m.clone(), BTreeMap::new());
    plant_retired_script(&c, "tradehub-oanda-shadow");
    // Activating `tradehub` deactivates the shadow: one active row per kind.
    store_active(&c, "tradehub", m, BTreeMap::new());
    let tradehub = plant(&c, "echo \"vike-tradehub: the ACTIVE daemon profile loads\"\nexit 0");

    let o = check(&c, &tradehub, &[]);
    assert!(o.status.success(), "an inactive leftover holds no daemon: {}", both(&o));
    let out = stdout(&o);
    assert!(out.contains("WARN  strategy selection"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    let o = check(&c, &tradehub, &["--json"]);
    assert!(o.status.success(), "{}", both(&o));
    let row = retired_finding(&o);
    assert_eq!(row["level"], "warn", "{row}");
    let detail = row["detail"].as_str().unwrap();
    let value = format!("\"{RETIRED_SCRIPT}\"");
    for needle in [
        "INACTIVE daemon profile `tradehub-oanda-shadow` mount 0",
        "`strategy_rhai`",
        value.as_str(),
        "--strategy <folder>/b7_donothing.rhai",
        "`vike-trader config profile rm daemon tradehub-oanda-shadow --dry-run`, then `--yes`",
    ] {
        assert!(detail.contains(needle), "missing {needle:?}: {detail}");
    }
    assert_eq!(check(&c, &tradehub, &["--strict"]).status.code(), Some(1), "--strict counts it");

    let db = vike_secrets::db_path_in(&c.settings());
    let write = ProfileOperatorWrite::claim("vike-trader config check test");
    set_active(
        &db,
        ProfileKind::Daemon,
        "tradehub-oanda-shadow",
        &write,
        1,
        vike_model::AssetClass::SQL_WORDS,
    )
    .unwrap();
    let o = check(&c, &tradehub, &["--json"]);
    assert_eq!(o.status.code(), Some(1), "the ACTIVE profile still fails: {}", both(&o));
    assert_eq!(retired_finding(&o)["level"], "fail");
}

/// A store with no daemon profile is no finding, as before, and no daemon is asked: the
/// stand-in would fail the check and leave a mark.
#[test]
fn a_store_with_no_daemon_profile_asks_no_daemon_and_reports_nothing() {
    let c = Case::new("daemon-none").with_settings_dir();
    c.seed(&[("policy", "order_value_max", "250")]);
    let mark = c.root.join("asked");
    let tradehub = plant(&c, &format!(": > \"{}\"\nexit 1", mark.display()));

    let o = check(&c, &tradehub, &["--strict"]);
    assert!(o.status.success(), "{}", both(&o));
    assert!(!stdout(&o).contains("daemon profile"), "{}", stdout(&o));
    assert!(!mark.exists(), "the daemon was asked about a store that holds no daemon profile");
}

/// **Read-only.** A check of a store holding an ACTIVE daemon profile leaves every byte of the
/// settings directory as it found it — the profile read, the settings read and the credential
/// read alike.
#[test]
fn the_check_writes_nothing_into_the_settings_directory() {
    let c = Case::new("daemon-readonly").with_settings_dir();
    let mut m = mount();
    m.qty = Some(5.0);
    let stored = store_active(&c, "old-shape", m, BTreeMap::new());
    let tradehub = judge_like_the_daemon(&c, &stored);
    let before = snapshot(&c.settings());
    assert!(!before.is_empty(), "the store is there to be read");

    for args in [&[][..], &["--json"][..], &["--strict"][..]] {
        let o = check(&c, &tradehub, args);
        assert_eq!(o.status.code(), Some(1), "{}", both(&o));
        assert_eq!(snapshot(&c.settings()), before, "`config check {args:?}` wrote");
    }
}

/// A daemon that cannot be run leaves the profile NOT JUDGED: a warning, which `--strict`
/// counts, never a pass that says it was looked at.
#[test]
fn a_daemon_that_cannot_be_run_leaves_the_profile_not_judged() {
    let c = Case::new("daemon-missing").with_settings_dir();
    let mut m = mount();
    m.qty = Some(5.0);
    store_active(&c, "old-shape", m, BTreeMap::new());
    let missing = c.root.join("no-such-dir").join("vike-tradehub");

    let o = check(&c, &missing, &[]);
    assert!(o.status.success(), "not judged is not refused: {}", both(&o));
    let out = stdout(&o);
    assert!(out.contains("WARN  daemon profile"), "{out}");
    assert!(out.contains("`old-shape` is NOT JUDGED"), "{out}");
    assert_eq!(check(&c, &missing, &["--strict"]).status.code(), Some(1));

    // …and so does a daemon older than the flag, whose argument parser refuses it (exit 2).
    let old = plant(&c, "echo \"error: unexpected argument '--check-profile' found\" >&2\nexit 2");
    let o = check(&c, &old, &[]);
    assert!(o.status.success(), "{}", both(&o));
    let out = stdout(&o);
    assert!(out.contains("NOT JUDGED") && out.contains("exited 2"), "{out}");
    assert!(out.contains("unexpected argument '--check-profile'"), "its words: {out}");
}
