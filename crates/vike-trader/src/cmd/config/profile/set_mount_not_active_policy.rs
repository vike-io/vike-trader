//! `vike-trader config profile mount set-not-active-policy --mount <PROFILE>:<ORD> --policy pause|stop|keep_running
//! [--dry-run]` — **ONE stored daemon mount's NOT-ACTIVE POLICY** (its `mount.not_active_policy` column) set,
//! every other column, param and setting of the body kept as it is.
//!
//! # Why a verb of its own
//!
//! The policy is a mount COLUMN, as its leverage cap is (`config profile mount set-max-leverage`), not a strategy
//! param and not a `policy` row. The record is decision 0305's verdict 8: what the core does for the mount
//! while its trading status is not active, `pause` (the default: its
//! own opening orders cancelled), `stop` (that, then the mount stopped) or `keep_running` (nothing). A policy only
//! narrows: no word here admits an order the status refuses.
//!
//! # The rules
//!
//! - **The word is one of `vike_model::NotActivePolicy`'s, its one serialized spelling**, refused in words
//!   otherwise (any case is read).
//! - **A row already holding the word answers `unchanged`** (exit 0); otherwise the report is `old -> new`, a
//!   row with no word shown as `<unset>` (which the daemon reads as `pause`).
//! - **The write** stores the profile's body again with that one column changed
//!   (`vike_secrets::profile_store::update_profile`, the body read under the write's own lock), recorded as
//!   `config profile mount set-max-leverage` records one (`crate::cmd::settings_write`). A running daemon keeps
//!   the mount it started on: the policy is read once, at its next start. `--dry-run` says what would change and
//!   writes nothing.
//! - Not on the MCP surface, as no `config` writer is.

use std::process::ExitCode;

use vike_change_journal::{Change, ChangeActor, ChangeOutcome};
use vike_config::redact::UNSET;
use vike_model::NotActivePolicy;
use vike_secrets::profile_store::{
    ProfileKind, ProfileOperatorWrite, read_profiles, update_profile,
};

use crate::cmd::args;
use crate::cmd::config::rename_symbol::parse_mount;
use crate::cmd::settings_write;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliMountVerb;

/// The program name this verb is read and reported under.
const BIN: &str = "vike-trader config profile mount set-not-active-policy";

/// `config profile mount set-not-active-policy`'s arguments, as `clap` reads them.
#[derive(clap::Args, Debug)]
#[command(
    about = "Set ONE stored daemon mount's not-active policy: pause, stop or keep_running",
    long_about = "Set ONE stored daemon profile's mount's not-active policy (--mount PROFILE:ORD), keeping\n\
                  every other column, param and setting: what the core does for the mount while its\n\
                  trading status is not active. `pause` (the default) cancels its own opening orders,\n\
                  `stop` does that and stops it, `keep_running` does nothing; none reopens the gate.\n\
                  A running daemon keeps its mount: the change binds at its next start."
)]
pub(crate) struct SetMountNotActivePolicyCommand {
    #[arg(
        long,
        value_name = "PROFILE:ORD",
        help = "the stored daemon profile's mount of that ordinal (`tradehub:0`)"
    )]
    mount: String,
    #[arg(
        long,
        value_name = "pause|stop|keep_running",
        help = "the policy: `pause` (the default), `stop` or `keep_running`"
    )]
    policy: String,
    #[arg(long, help = "say what would change and write nothing")]
    dry_run: bool,
}

#[derive(Debug)]
struct Args {
    profile: String,
    ord: i64,
    policy: NotActivePolicy,
    dry_run: bool,
}

impl SetMountNotActivePolicyCommand {
    fn into_args(self) -> Result<Args, String> {
        let (profile, ord) = parse_mount(&self.mount)?;
        let word = serde_json::Value::String(self.policy.trim().to_ascii_lowercase());
        let policy: NotActivePolicy = serde_json::from_value(word).map_err(|_| {
            format!(
                "--policy `{}` is not a not-active policy: one of pause, stop or keep_running. \
                 Nothing was written.",
                self.policy
            )
        })?;
        Ok(Args { profile, ord, policy, dry_run: self.dry_run })
    }
}

/// Read `config profile mount set-not-active-policy`'s argv tail through the plane's own parser.
#[cfg(test)]
fn parse(argv: impl Iterator<Item = String>) -> Result<Args, args::Stop> {
    use super::super::{MountVerb, ProfileVerb, Sub};
    parse_config_verb!(
        argv,
        "profile mount set-not-active-policy",
        cmd in Sub::Profile { verb: ProfileVerb::Mount { verb: MountVerb::SetNotActivePolicy(cmd) } },
        BIN
    )
}

/// Entry point: the write, then its report.
pub(crate) fn run(
    cmd: SetMountNotActivePolicyCommand,
    ctx: settings_write::Context<'_>,
) -> ExitCode {
    let parsed = match cmd.into_args() {
        Ok(a) => a,
        Err(msg) => return args::refuse(BIN, msg),
    };
    match execute(&parsed, &ctx) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{BIN}: {}", e.message);
            e.exit.into()
        }
    }
}

/// A policy as the report and the ledger spell it: its word, or `<unset>`.
fn shown(policy: Option<NotActivePolicy>) -> String {
    let word = |policy| match serde_json::to_value(policy) {
        Ok(serde_json::Value::String(word)) => word,
        _ => format!("{policy:?}"),
    };
    policy.map_or_else(|| UNSET.to_string(), word)
}

fn execute(args: &Args, ctx: &settings_write::Context<'_>) -> CommandResult<String> {
    let dir = ctx
        .settings_dir
        .ok_or_else(|| CliError::failed(RefusalCliMountVerb::NoSettingsDir.rendered()))?;
    let (profile, ord) = (args.profile.as_str(), args.ord);
    let db = vike_secrets::db_path_in(dir);
    let profiles = read_profiles(&db).map_err(|e| CliError::failed(e.to_string()))?;
    let body = match profiles.by_name(profile) {
        Some(stored) if stored.row.kind == ProfileKind::Daemon => stored,
        Some(stored) => {
            let kind = stored.row.kind.sql_word();
            let refused =
                RefusalCliMountVerb::NotDaemonProfile { profile: profile.to_string(), kind };
            return Err(CliError::usage(refused.rendered()));
        }
        None => {
            let store = db.display().to_string();
            let refused = RefusalCliMountVerb::NoProfile { profile: profile.to_string(), store };
            return Err(CliError::usage(refused.rendered()));
        }
    };
    let Some(mount) = body.mounts.iter().find(|mount| mount.ord == ord) else {
        let refused = RefusalCliMountVerb::NoMount { profile: profile.to_string(), ord };
        return Err(CliError::usage(refused.rendered()));
    };
    let what = format!("mount {profile}:{ord} ({}) not_active_policy", mount.venue);
    let (old, new) = (shown(mount.not_active_policy), shown(Some(args.policy)));
    if mount.not_active_policy == Some(args.policy) {
        return Ok(format!("unchanged — {what} already holds {new}. Nothing was written."));
    }
    if args.dry_run {
        return Ok(format!("would set {what}: {old} -> {new} — NOTHING WAS WRITTEN (--dry-run)."));
    }
    let key = format!("profile.daemon.{profile}.mount.{ord}.not_active_policy");
    let record = |outcome: ChangeOutcome, reason: Option<&str>| {
        let change = Change::set_setting(
            outcome,
            ChangeActor::cli("vike-trader"),
            "profile",
            &key,
            mount.not_active_policy.is_some().then_some(old.as_str()),
            &new,
        )
        .with_reason(reason);
        settings_write::record_change(ctx, &key, "written", outcome, &change);
    };
    // The ONE column is set on the body read under the write's own lock (`update_profile`), so an edit
    // of another part of this body landing since the read above is kept, not lost (decision 0297).
    match update_profile(
        &db,
        profile,
        &ProfileOperatorWrite::claim(BIN),
        ctx.now_ms / 1000,
        vike_model::AssetClass::SQL_WORDS,
        |held| {
            let mut held = held.filter(|p| p.row.kind == ProfileKind::Daemon).ok_or_else(|| {
                format!("daemon profile `{profile}` changed while this ran. Nothing was written.")
            })?;
            let mount = held.mounts.iter_mut().find(|m| m.ord == ord).ok_or_else(|| {
                format!(
                    "daemon profile `{profile}` no longer holds mount {ord}: it changed while this \
                     ran. Nothing was written."
                )
            })?;
            mount.not_active_policy = Some(args.policy);
            Ok(Some(held))
        },
    ) {
        Ok(_) => {
            record(ChangeOutcome::AppliedPendingRestart, None);
            Ok(format!(
                "set {what}: {old} -> {new}; a running daemon keeps the mount it started on, so it \
                 binds at the daemon's next start."
            ))
        }
        Err(e) => {
            record(ChangeOutcome::Refused, Some(&e.to_string()));
            Err(CliError::failed(e.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::config::rename_symbol::tests::{
        ctx, journal_text, store, store_prod2_tradehub, tradehub,
    };
    use crate::exit::Exit;

    fn parsed(argv: &[&str]) -> Result<Args, args::Stop> {
        parse(argv.iter().map(|s| (*s).to_string()))
    }

    #[test]
    fn the_parser_takes_a_mount_and_a_policy_word() {
        let a = parsed(&["--mount", "tradehub:0", "--policy", "keep_running"]).unwrap();
        assert_eq!(
            (a.profile.as_str(), a.ord, a.policy),
            ("tradehub", 0, NotActivePolicy::KeepRunning)
        );
        assert!(!a.dry_run);
        assert_eq!(
            parsed(&["--mount", "a:1", "--policy", "STOP"]).unwrap().policy,
            NotActivePolicy::Stop
        );
        for bad in ["flatten", "none", "keep-running", ""] {
            assert!(parsed(&["--mount", "tradehub:0", "--policy", bad]).is_err(), "{bad}");
        }
        assert!(parsed(&["--mount", "tradehub", "--policy", "stop"]).is_err());
        assert!(parsed(&["--mount", "tradehub:0"]).is_err(), "the policy is required");
        assert!(parsed(&["--help"]).unwrap_err().is_help());
    }

    /// **A write changes exactly the one column**, keeps the selection, journals it, loads through the
    /// daemon's own loader, and the same write again is `unchanged`; a dry run writes nothing.
    #[test]
    fn a_write_sets_exactly_the_one_column_and_a_dry_run_writes_nothing() {
        let d = store();
        store_prod2_tradehub(d.path());
        let state = d.path().join("state");
        let before = tradehub(d.path());
        let dry = parsed(&["--mount", "tradehub:0", "--policy", "stop", "--dry-run"]).unwrap();
        let report = execute(&dry, &ctx(d.path(), &state)).unwrap();
        assert!(report.contains("<unset> -> stop — NOTHING WAS WRITTEN"), "{report}");
        assert_eq!(tradehub(d.path()), before, "a rehearsal writes nothing");

        let stop = parsed(&["--mount", "tradehub:0", "--policy", "stop"]).unwrap();
        let report = execute(&stop, &ctx(d.path(), &state)).unwrap();
        assert!(
            report.starts_with("set mount tradehub:0 (bybit) not_active_policy: <unset> -> stop;"),
            "{report}"
        );
        let mut want = before.clone();
        want.mounts[0].not_active_policy = Some(NotActivePolicy::Stop);
        let after = tradehub(d.path());
        assert_eq!(after, want, "one column set, the rest of the body byte-identical");
        assert!(after.row.active, "the write keeps the selection");
        assert!(journal_text(&state).contains("profile.daemon.tradehub.mount.0.not_active_policy"));
        let daemon = vike_tradehub::profile_rows::rows_to_daemon_profile(&after)
            .expect("the daemon's loader takes the body");
        assert_eq!(daemon.not_active_policy, Some(NotActivePolicy::Stop));

        let again = execute(&stop, &ctx(d.path(), &state)).unwrap();
        assert!(again.starts_with("unchanged"), "{again}");
    }

    /// A mount or a profile the store does not hold is refused, and nothing is written.
    #[test]
    fn a_missing_mount_or_profile_is_refused() {
        let d = store();
        store_prod2_tradehub(d.path());
        let state = d.path().join("state");
        let before = tradehub(d.path());
        for (mount, says) in [("tradehub:1", "has no mount 1"), ("nonsuch:0", "no stored profile")]
        {
            let args = parsed(&["--mount", mount, "--policy", "pause"]).unwrap();
            let e = execute(&args, &ctx(d.path(), &state)).unwrap_err();
            assert_eq!(e.exit, Exit::Usage);
            assert!(e.message.contains(says), "{mount}: {}", e.message);
        }
        assert_eq!(tradehub(d.path()), before);
        assert!(!state.exists(), "a refusal writes no ledger row");
    }
}
