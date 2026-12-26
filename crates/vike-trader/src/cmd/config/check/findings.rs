//! The per-subject findings `inspect` gathers: the daemon profile, the retired mount and run rows, the settings directory and the credential store.

use std::path::Path;

use vike_secrets::SETTINGS_DIR_ENV;

use super::{DirOrigin, Finding, Level, finding, unreadable_store_finding};
use crate::cmd::engine::{self, EngineCommand};

/// What a daemon-profile finding is about, as the operator names it.
const DAEMON_PROFILE: &str = "daemon profile";

/// The ACTIVE daemon profile, judged by `vike-tradehub --check-profile` (`tradehub`) over this
/// command's settings directory — the module doc's section on it is the argument.
///
/// The daemon is asked only when there is something to judge: an ACTIVE daemon row. No active row is
/// no finding. The read is `vike_secrets::profile_store::read_profiles`, the one a daemon's boot
/// makes: read-only by flag, and it creates nothing. Profile rows that will not read are this row's
/// FAIL only while the settings store itself opened (`store_opened`): the daemon cannot learn what to
/// mount and refuses to start; a store that will not open at all is the `settings database` row's
/// one failure, not a second one here.
pub(super) fn daemon_profile_findings(
    settings_dir: Option<&Path>,
    store_opened: bool,
    tradehub: &EngineCommand,
) -> Vec<Finding> {
    use vike_secrets::profile_store::{ProfileKind, read_profiles};

    let Some(dir) = settings_dir else { return Vec::new() };
    let active = match read_profiles(&vike_secrets::db_path_in(dir)) {
        Ok(profiles) => profiles.active(ProfileKind::Daemon).map(|p| p.row.name.clone()),
        Err(e) if store_opened => {
            return vec![finding(
                DAEMON_PROFILE,
                Level::Fail,
                format!(
                    "the settings store's profile rows could not be read ({e}), so `vike-tradehub` \
                     cannot learn what to mount and will not start"
                ),
            )];
        }
        Err(_) => None,
    };
    let Some(name) = active else { return Vec::new() };
    let what = format!("the ACTIVE daemon profile `{name}`");
    let tool = tradehub.display();
    let out = match engine::output(
        tradehub,
        &["--check-profile"],
        &[(SETTINGS_DIR_ENV, dir.as_os_str())],
    ) {
        Ok(out) => out,
        Err(why) => {
            return vec![finding(
                DAEMON_PROFILE,
                Level::Warn,
                format!("{what} is NOT JUDGED: {why}"),
            )];
        }
    };
    // The daemon's words, verbatim: a refusal is on stderr, the verdict line on stdout.
    let words = [&out.stderr, &out.stdout]
        .into_iter()
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let (level, detail) = match out.status.code() {
        Some(0) => (Level::Ok, format!("{what} loads through the daemon's own loader ({tool})")),
        Some(1) => (
            Level::Fail,
            format!(
                "{what} is REFUSED by the daemon's own loader ({tool} --check-profile), so \
                 `vike-tradehub` will not start on this store. Its words:\n{words}\nThe cure is to \
                 store the profile again in a shape the daemon loads. For the retired top-level \
                 `qty`, `half_spread` and `resolution_ts_ms`, that is with them under \
                 `[strategy.params]` (as `qty`, `half_spread`, `resolution_ts`): `vike-trader config \
                 profile create daemon {name} --venue <venue> --asset-class <class> --symbol <sym> \
                 --strategy <path> --qty <n> --half-spread <n>` replaces the body in place and \
                 writes the two knobs there; any other stored-profile writer must do the same."
            ),
        ),
        other => (
            Level::Warn,
            format!(
                "{what} is NOT JUDGED: {tool} --check-profile {}. A daemon older than \
                 `--check-profile` refuses the flag (exit 2), and 78 means it found no ACTIVE row, \
                 so the row changed under this check. The daemon still judges the row at its own \
                 start.{}",
                other.map_or("was terminated by a signal".to_string(), |c| format!("exited {c}")),
                if words.is_empty() { String::new() } else { format!("\nIts words:\n{words}") }
            ),
        ),
    };
    vec![finding(DAEMON_PROFILE, level, detail)]
}

/// The subject of a mount row that still names its strategy the retired way.
const RETIRED_STRATEGY: &str = "strategy selection";

/// **A mount row whose RETIRED `strategy_name` or `strategy_rhai` column still holds a value** —
/// READ-ONLY (`vike_secrets::profile_store::read_retired_strategy_selections`), one finding per row:
/// a strategy is a FILE now, no load reads those columns, so the row mounts nothing by them (the
/// daemon refuses a mount naming no file). A row of an ACTIVE profile is a FAIL; a row of an INACTIVE
/// profile is a WARN, because no load reads an inactive profile and the supervisor runs this verb
/// before every daemon (STOP 4 of the v0.1.102 deploy: one leftover held them all). When the profile
/// rows themselves will not read, every row stays a FAIL. The fix is to store the profile again naming
/// its `strategy_file`, which clears both columns, or to delete an inactive one; nothing here rewrites
/// a row. A store that cannot be read is the `settings database` row's failure, not one here.
pub(super) fn retired_strategy_findings(settings_dir: Option<&Path>) -> Vec<Finding> {
    let Some(dir) = settings_dir else { return Vec::new() };
    let db = vike_secrets::db_path_in(dir);
    let rows =
        vike_secrets::profile_store::read_retired_strategy_selections(&db).unwrap_or_default();
    let profiles = vike_secrets::profile_store::read_profiles(&db).ok();
    rows.into_iter()
        .map(|row| {
            let (column, value, file) = match (&row.strategy_name, &row.strategy_rhai) {
                (Some(name), _) => {
                    ("strategy_name", name.clone(), format!("<folder>/{name}.rs"))
                }
                (None, Some(path)) => (
                    "strategy_rhai",
                    path.clone(),
                    format!(
                        "<folder>/{}",
                        Path::new(path).file_name().unwrap_or_default().to_string_lossy()
                    ),
                ),
                (None, None) => unreachable!("the read selects only rows holding one"),
            };
            let restore = format!(
                "Store the profile again naming the file, which clears the column: `vike-trader \
                 config profile create daemon {} … --strategy {file}` (or any stored-profile writer \
                 with `[strategy] file = \"{file}\"`)",
                row.profile
            );
            // An unreadable profile set keeps today's FAIL: activity unknown is never "inactive".
            let inactive = profiles
                .as_ref()
                .and_then(|set| set.by_name(&row.profile))
                .and_then(|p| (!p.row.active).then_some(p.row.kind.sql_word()));
            let Some(kind) = inactive else {
                return finding(
                    RETIRED_STRATEGY,
                    Level::Fail,
                    format!(
                        "profile `{}` mount {} names its strategy by the retired `{column}` column \
                         ({value:?}), which is no longer read: a strategy is a FILE under the \
                         project's `strategies/` folder now. {restore}",
                        row.profile, row.ord
                    ),
                );
            };
            finding(
                RETIRED_STRATEGY,
                Level::Warn,
                format!(
                    "INACTIVE {kind} profile `{}` mount {} names its strategy by the retired \
                     `{column}` column ({value:?}), which is no longer read: a strategy is a FILE \
                     under the project's `strategies/` folder now. Nothing loads an inactive \
                     profile, so no daemon is held by it, but activating it would mount nothing by \
                     that column. {restore}, or delete the profile: `vike-trader config profile rm \
                     {kind} {} --dry-run`, then `--yes`",
                    row.profile, row.ord, row.profile
                ),
            )
        })
        .collect()
}

/// The subject of a stored body of the retired `run` kind.
const RETIRED_RUN: &str = "run profile";

/// **A stored body of the RETIRED `run` kind** (decision 0297: the run document is the RUN part of
/// the daemon body now) — READ-ONLY, one WARN per body. An ACTIVE one carries the fold line, rendered
/// from its own rows (`vike_config::fold_command`), because the trading daemon refuses to start
/// until it is folded and deselected; an inactive one is read by nothing. Never a FAIL: the module
/// doc's table says why. Profile rows that will not read are other rows' findings.
pub(super) fn retired_run_findings(settings_dir: Option<&Path>) -> Vec<Finding> {
    use vike_secrets::profile_store::{ProfileKind, read_profiles};

    let Some(dir) = settings_dir else { return Vec::new() };
    let Ok(profiles) = read_profiles(&vike_secrets::db_path_in(dir)) else { return Vec::new() };
    let daemon =
        profiles.active(ProfileKind::Daemon).map_or("<daemon profile>", |p| p.row.name.as_str());
    profiles
        .all()
        .iter()
        .filter(|p| p.row.kind == ProfileKind::Run)
        .map(|run| {
            let name = &run.row.name;
            let detail = if run.row.active {
                format!(
                    "the RETIRED `run` profile `{name}` is ACTIVE, and `vike-tradehub` refuses to \
                     start until it is folded into the daemon profile (decision 0297: its ceilings \
                     are the daemon profile's run part now). Fold it, then deselect it:\n    {}\n    \
                     vike-trader config profile deactivate run",
                    vike_config::fold_command(run, daemon)
                )
            } else {
                format!(
                    "the RETIRED `run` profile `{name}` is stored, inactive, and this build reads \
                     nothing from it, nor keeps it in step with the live run part (decision \
                     0297). `vike-trader config profile rm run {name} --yes` removes it."
                )
            };
            finding(RETIRED_RUN, Level::Warn, detail)
        })
        .collect()
}

/// The settings directory's own row — the one place `VIKE_SETTINGS_DIR` earns a FAIL.
///
/// The split is ADR 0013's question 2, and nothing else: an ABSENT answer is a choice (a checkout
/// with no `settings/` is the ordinary state of this repo), while a NAMED directory that is not
/// there is a set-but-unhonoured value. Every daemon unit in `deploy/` names one, which is what
/// makes this row the pre-check's teeth: the install recipe that forgot `install -d …/settings` now
/// stops the unit instead of producing a daemon with no ceiling and no credentials.
pub(super) fn settings_dir_finding(settings_dir: Option<&Path>, origin: DirOrigin) -> Finding {
    let Some(dir) = settings_dir else {
        return finding(
            "settings directory",
            Level::Warn,
            format!(
                "NONE — no project above the working directory and no {SETTINGS_DIR_ENV}. Every \
                 setting is a compiled-in default and no credential store can be found, so no \
                 account is running."
            ),
        );
    };
    if dir.is_dir() {
        return finding(
            "settings directory",
            Level::Ok,
            format!("{} — {}", dir.display(), origin.phrase()),
        );
    }
    match origin {
        DirOrigin::Named => finding(
            "settings directory",
            Level::Fail,
            format!(
                "{dir} — {SETTINGS_DIR_ENV} names it and it is NOT a directory. Every setting \
                 falls back to a compiled-in default and no credential can be found, with no \
                 error anywhere: create it with `install -d -m700 {dir} {dir}/state`.",
                dir = dir.display()
            ),
        ),
        // The walk can answer with a directory that does not exist — `nearest_project_marker`
        // matches a `Cargo.toml` and then names its sibling `settings/`, which is every checkout
        // that has never configured anything. Nobody claimed it was there, so nobody is misled.
        DirOrigin::Walk | DirOrigin::Unresolved => finding(
            "settings directory",
            Level::Warn,
            format!(
                "{} — the project walk answered here, but the directory does not exist. Nothing \
                 is configured; create it, or name one with {SETTINGS_DIR_ENV}.",
                dir.display()
            ),
        ),
    }
}

/// The credential store's rows: what is there, and every finding the store layer hands back.
///
/// Read through a `vike_secrets::CredentialStore` opened over a settings DIRECTORY this command was
/// HANDED, under the scope the process declared, which is the shape
/// `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `CREDENTIAL_STORE_PIN`
/// deliberately blesses ("the composition root doing exactly what the rule asks for") rather than
/// one of the sweeping loaders that opens a location nothing in its signature mentions. It is also
/// the only entry point that can tell an UNREADABLE store from an absent one — the whole reason
/// this verb exists.
///
/// ⚠ **It reports the store that ANSWERS** — the settings database, the only credential store since
/// the credential FILE store was removed (2026-10-07).
///
/// `armed` is `vike_config::armed_for_live`'s verdict over the RESOLVED flags, and it decides
/// exactly one level: the unreadable-store row's. The module doc's arming-aware section carries the
/// argument; the short form is that an unreadable store on a paper box is the degrade ADR 0013
/// records, and on a box armed for live it is a false belief.
pub(super) fn store_findings(
    settings_dir: Option<&Path>,
    scope: vike_secrets::CredentialScope,
    armed: &vike_config::LiveIntentVerdict,
) -> Vec<Finding> {
    let Some(dir) = settings_dir else {
        // Nothing to report beyond the directory row above, which already said there is none. A
        // second warning for the same fact would just teach people to scroll.
        return Vec::new();
    };
    let db = vike_secrets::db_path_in(dir);
    // ⚠ **The STORE THAT ANSWERS** — the settings database, the only credential store since the
    // credential FILE store was removed (2026-10-07).
    //
    // `CredentialStore::read_all` is the one whole-map read a booting daemon makes too
    // (`vike_boot::boot`), so what this row reports is literally what a daemon's credential read
    // would return under the same scope. The settings directory arrives as a `&Path` this command
    // was handed, so the read cannot walk for a store from a working directory — which is why this
    // is not the defect
    // `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `CREDENTIAL_STORE_PIN` ratchets down, on that
    // table's own stated criterion.
    let store =
        vike_secrets::CredentialStore::open(Some(vike_secrets::StoreLocation::new(dir)), scope);
    let resolved = match store.read_all() {
        Ok(r) => r,
        Err(e) => return vec![unreadable_store_finding(&e.to_string(), armed)],
    };

    let mut out = Vec::new();
    // KEY COUNT only. Names are `vike-trader secrets ls`'s job; values are nobody's.
    out.push(match &resolved.source {
        // ⚠ Says DATABASE and prints the DATABASE's path, deliberately — the same word
        // `vike-trader secrets ls` uses. 0054's constraint 2 is that an operator reads the store with
        // `cat` today and `sqlite3` is not installed on the live box, so a row that named a `.db`
        // in a sentence saying "credential store" would hand them a path they cannot open and no
        // hint why.
        vike_secrets::CredentialSource::Database(p) => finding(
            "credential store",
            Level::Ok,
            format!(
                "{} — present, {} key(s). This is the settings DATABASE, not a text file.",
                p.display(),
                resolved.secrets.len()
            ),
        ),
        vike_secrets::CredentialSource::None => finding(
            "credential store",
            Level::Ok,
            format!(
                "{} — absent. Absent credentials ARE the live gate: no account is running, \
                 which is the designed state of an unconfigured box. `vike-trader secrets init` \
                 creates the store.",
                db.display()
            ),
        ),
    });
    if let Some(w) = &resolved.warning {
        out.push(finding("credential store", Level::Warn, w.to_string()));
    }
    out
}
