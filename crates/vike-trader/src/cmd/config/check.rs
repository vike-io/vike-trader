//! `vike-trader config check` — **would this box's configuration load, and is anything the operator
//! believes is armed silently not there?**
//!
//! The sibling of [`crate::cmd::config`]'s `show`, answering a different question with a different
//! output. `show` DISCLOSES — every setting, its effective value, and the layer that set it — and it
//! always exits 0 unless the loader itself refused. `check` JUDGES: it resolves the SAME directory
//! through the SAME loader and hands back an EXIT CODE, so a systemd unit can put it in an
//! `ExecStartPre=` and refuse to start rather than start degraded.
//!
//! Until this verb existed nothing did that. A daemon whose `settings/` was never created, or whose
//! credential store had become unreadable, STARTED ANYWAY: the settings walk answered nothing, the
//! credential loader logged one line and returned an empty map, and every venue silently dropped to
//! paper. Both halves were already correct in the library layer —
//! `crates/vike-secrets/src/store/secret_map.rs`'s `StoreReadError` exists precisely so that "not configured" and
//! "cannot open" never look the same — but nothing at DEPLOY time acted on either.
//!
//! ⚠ "Acted on" is not "refuses". The two halves get DIFFERENT dispositions, and the table below is
//! where each one is argued: a named-and-missing settings directory refuses outright, while an
//! unreadable store refuses only on a box ARMED FOR LIVE and otherwise reports the degrade. The
//! whole point of the verb is that the two states stop being indistinguishable, not that both stop
//! a daemon.
//!
//! # The exit code IS the product, and it is not "any finding fails"
//!
//! `docs/decisions/0013-degrade-vs-refuse.md` is the rule this verb applies:
//!
//! > **Refuse** when a silent difference would leave the operator believing a protection is armed
//! > when it is not. **Degrade** when "unconfigured" is a legitimate state the operator may have
//! > chosen.
//!
//! So the three levels below are not severities anyone tuned — each row's level is an argument, and
//! [`Level::Fail`] is reserved for the cases that ADR calls a refusal:
//!
//! | finding | level | why |
//! |---|---|---|
//! | a removed environment variable is set | fail | the operator asked for a ceiling and does not have it — ADR question 2 |
//! | a settings row fails to load (an illegal value, an unknown or removed key) | fail | the same refusal a daemon performs; a `check` that passed here would contradict the binary it is checking |
//! | the credential store EXISTS and cannot be read | **warn — fail only when this box is ARMED FOR LIVE** | see the section below; the ADR classifies the daemon's own disposition here as a conforming degrade, and this verb does not overrule it |
//! | `VIKE_SETTINGS_DIR` names a path that is not a directory | fail | set-but-unhonoured. The operator named the directory; everything downstream degrades to defaults with no error |
//! | no settings directory at all | warn | the ordinary unconfigured state of a fresh clone and of CI |
//! | the credential store is ABSENT | **ok** | the LIVE GATE. `crates/vike-secrets/src/store/backend.rs`'s `read_all` answers it with an empty map (`Source::None`), not an error, and says nothing about it — a warning here would contradict that |
//! | the store is readable beyond its owner (mode `& 0o077`) | warn | `crates/vike-secrets/src/store/warnings.rs`'s `StorePermissionWarning`: "a finding is never a refusal". Refusing would strand somebody mid-setup with every venue on paper, which is worse than the exposure |
//! | the ACTIVE daemon profile does not load | fail | the trading daemon refuses to start on it; the verdict is the daemon's own (see the section below), quoted |
//! | an ACTIVE daemon profile nothing could judge (no daemon binary, or one older than `--check-profile`) | warn | not judged is not refused: the daemon still judges it at its own start, and a box running only this CLI is legitimate |
//! | no ACTIVE daemon profile | no finding | the data daemon's unit runs this same verb on a box that has none, and the trading daemon's own refusal names the cure |
//! | a mount row of an ACTIVE profile names its strategy by a retired column | fail | the row mounts nothing by it, and the daemon refuses a mount naming no file |
//! | the same row in an INACTIVE profile | warn | no load reads an inactive profile ("retired names just stop being read"), and the supervisor runs this verb before EVERY daemon, so a leftover would hold them all |
//! | an ACTIVE row of the RETIRED `run` kind (decision 0297) | warn | the trading daemon refuses to start on it, so no ceiling is silently lost; the finding prints the fold line. A fail would hold every daemon this verb runs before, the hubs included |
//! | an INACTIVE `run` row | warn | read and written by nothing in this build (decision 0297's rollback mirror is retired); `config profile rm run <name> --yes` removes it |
//!
//! A FAIL exits 1, with ONE exception: a settings store that could not be read NOW, in a state that cures itself
//! (another process holds it past the busy wait), exits 3, the retry rung, because nothing was judged against the store
//! ([`exit_rung`]). The server install's supervisor parks a daemon on a 1 and retries a 3 (owner 2026-11-15).
//!
//! # The daemon profile is judged by the DAEMON, in a child process
//!
//! The profile loader (`ProfileDaemon::from_toml_str` and every refusal it carries, the retired
//! `qty`/`half_spread`/`resolution_ts_ms` among them) lives in `vike-tradehub`, which this crate may
//! not link (layer gate). So this verb SPAWNS `vike-tradehub --check-profile` (`crate::cmd::engine`'s `locate_tradehub`, or
//! `--tradehub PATH`) with this directory as its `VIKE_SETTINGS_DIR`: the same boot, the same read and
//! the same loader a start runs, stopped before anything writes. A second copy of the loader here
//! would be the drift this verb exists to catch. Its exit code decides the level, and its words are
//! quoted. ⚠ The signal is the BOX's, like every row here: a co-located data daemon's
//! `ExecStartPre=` refuses too while the active daemon profile does not load.
//!
//! ⚠ **The absent-store row is the one that decides whether this verb can be put in a unit at all.**
//! Every shipped daemon unit is a PAPER deployment with an empty credential store, so a `check` that
//! failed on an absent store would make a correct fresh install unstartable — the case
//! `docs/decisions/0013-degrade-vs-refuse.md` names under "what would reopen this" (a node that will
//! not start cannot flatten a position either).
//!
//! # The one ARMING-AWARE row, and why it is not an amendment to ADR 0013
//!
//! An unreadable credential store is the case this verb was written for, and it is also the one case
//! where a fixed level would be wrong in one direction or the other.
//!
//! ADR 0013's case table records the DAEMON's disposition — `vike_boot::boot` degrades an unreadable
//! store to `vike_secrets::CredentialRead::unreadable`'s empty map, whose `report` logs one line, and no
//! account runs —
//! as a **conforming degrade**, and that reading is correct on its own terms: running no account
//! reduces the program's authority to act, which is the ADR's own refinement. This verb does not
//! contradict it and the ADR is unamended. **A pre-check that refused here unconditionally would
//! stop a working PAPER daemon over a file it never uses** — and every unit in `deploy/` is exactly
//! that: an empty store, no venue, no control surface.
//!
//! ⚠ **This paragraph used to cite the CI box as that paper box, and the CI box is NOT one.** Re-measured
//! 2026-08-09, read-only: its unit exports `VIKE_TRADEHUB_LIVE=1` from
//! `EnvironmentFile=-<project>/.env`, its `run-live.toml` is `mode = "live"`, and its store holds a
//! `BYBIT_DEMO_*` pair — so it runs the LIVE twelve-venue mount against a demo credential TIER,
//! which is a different thing from a paper mount and takes the FAIL branch below. Nothing about it
//! changes today (its store reads fine, and that unit deliberately carries no `ExecStartPre=` — the
//! shipped TEMPLATE does), but the claim was load-bearing for the WARN default and it was wrong, so
//! it is corrected rather than quietly dropped. The argument survives on the shipped units, which
//! are the paper deployments it needed.
//!
//! What the ADR's rule actually keys on is the OPERATOR'S BELIEF — "refuse when a silent difference
//! would leave the operator believing a protection is armed when it is not" — and whether they
//! believe a live venue is in force is not a matter of opinion here: it is encoded, in the arming
//! flags. So the level is computed from them:
//!
//! * **nothing armed ⇒ WARN.** No order was going to reach a venue anyway. The store still has to be
//!   fixed — "not configured" and "cannot open" must never look the same, which is why
//!   `crates/vike-secrets/src/store/secret_map.rs`'s `StoreReadError` exists at all — but the box is doing what
//!   its configuration says. `--strict` counts it, which is the audience that wants it counted.
//! * **armed for live ⇒ FAIL.** The operator has asked for a real venue and the process cannot read
//!   the file that venue authenticates from, so it will place NO orders while every surface says
//!   live. That is ADR question 2 exactly: set-but-unhonoured, a false belief rather than a reduced
//!   one.
//!
//! ⚠ The arming signal is `vike_config::armed_for_live`, and it reads the RESOLVED SETTINGS
//! ROWS — never the credential store, which is unavoidable (the store is the thing that could not
//! be read). Its rows are `flags.poly_exec` / `flags.poly_reconcile` (one venue each) and
//! `flags.tradehub_live`, and the section below is why the last one carries the weight.
//!
//! ## ⚠ Why the node-scoped flag: most venues have no switch of their own
//!
//! Most roster venues — deribit, oanda, ig, fxcm, dukascopy, ctrader, alpaca, ibkr and aster
//! among them — trade at the tier their ACCOUNT row states (`account.tier`, with the credentials
//! filed against that account: decision 0156 item 6) or from which gateway they log into, and
//! binance/bybit/okx/hyperliquid likewise from the account row plus the keys that resolve. There is
//! no per-venue SETTINGS row to read, so a box running live on any of those would read as UNARMED
//! from per-venue evidence alone: it would take the WARN and the daemon would start all-paper while
//! every surface said live — the set-but-unhonoured false belief this row exists to catch.
//!
//! ⚠ **It cannot be closed per venue.** For a switchless venue, "am I armed for live" is
//! answerable only from the account rows and their credentials — inside the very store that could
//! not be read. The signal and the failure are the same object.
//!
//! **What closes it is `flags.tradehub_live`**, which is NODE-scoped rather than venue-scoped: it
//! selects `crates/vike-tradehub/src/tradehub_cli/live_runtime.rs`'s `live_runtime`, and that mount is
//! `crates/vike-tradehub-core/src/node/build.rs`'s `assemble_runtime`, which issues a `make_engine` call for every venue
//! that `vike_tradehub_core::wired_markets` returns and takes each one live iff its credentials resolve. One boolean therefore
//! speaks for all twelve wired venues, switchless included, and it is resolved from the
//! `flags.tradehub_live` row — outside the credential rows. This verb already loads it:
//! `vike_config::describe` returns the resolved `Settings`, so the signal cost no new input, no new
//! flag and no second parser.
//!
//! ⚠ **The run profile was the obvious source and is the wrong one** — worth stating because it is
//! what the next reader will reach for. A profile names one venue (`venue = "bybit"`), but
//! `assemble_runtime` does not mount the profile's venue, it mounts the whole table; the profile picks
//! what the STRATEGY trades. MEASURED on the CI box (2026-08-09, read-only): `settings/tradehub.toml` and
//! `settings/run-live.toml` both name bybit and the store holds `BYBIT_DEMO_*` only — yet a
//! `DERIBIT_LIVE_*` pair appended to that same store goes live on the same start with no profile
//! edit. `crates/vike-config/src/arming.rs` carries the full argument.
//!
//! ## ⚠ What REMAINS after that, stated rather than implied
//!
//! * **The GUI's residual is gone with its mount.** `vike-app` had no live gate at all — a venue
//!   mounted live iff its credentials were present, so on that box "armed for live" WAS "the store
//!   has credentials" — and it was tolerated as interactive, with no shipped unit running this verb
//!   for it. `vike-desktop` mounts no venue since the desktop lost its local core (#1610), so there
//!   is no GUI box left on which the question arises. (This bullet described that residual in the
//!   present tense until 2026-09-28.)
//! * **A venue armed by credential PREFIX under a daemon that is NOT `vike-tradehub`** is out of
//!   scope for the same reason: the node-scoped flag belongs to that daemon. Every other unit in
//!   `deploy/` whose `ExecStartPre=` runs this check places no orders at all. (This named
//!   `vike-recorder` and `vike-datahub` as "the other two" until 2026-09-28; the recorder's unit
//!   was deleted on 2026-09-10, and more units run the check now.)
//! * ⚠ **…which cuts the other way too, and is the one behaviour change worth knowing about before
//!   you install this.** The signal is the BOX's, not the caller's: this verb cannot know which
//!   daemon is about to start, so a co-located recorder that SHARES the tradehub's settings
//!   directory and `EnvironmentFile=` inherits its arming, and an unreadable store there now FAILS
//!   where it used to WARN. That is not hypothetical — MEASURED on the CI box (2026-08-09, read-only):
//!   `vike-recorder` and `vike-tradehub` run from the same `WorkingDirectory`, the same
//!   `VIKE_SETTINGS_DIR` and the same `EnvironmentFile=`, which carries `VIKE_TRADEHUB_LIVE=1`.
//!   Nothing breaks there today (that store reads fine, and neither installed unit carries an
//!   `ExecStartPre=`), but on a box built from the shipped TEMPLATE the pair would refuse together.
//!   Accepted deliberately: a recorder whose credential store is unreadable on a box that declares
//!   itself live is a real misconfiguration in either daemon's terms, and the alternative — asking
//!   the caller which daemon it is — is a flag an operator can get wrong, guarding a refusal that
//!   exists precisely because operators get things wrong. If it ever needs narrowing, the honest cut
//!   is a per-unit settings directory, not a `--for-daemon` argument.
//!
//! ## ⚠ And the hole one level up, which is why the verdict has three states
//!
//! A source that cannot be CONSULTED must not be reported as a source that said no — that is the
//! same "no signal ⇒ assume paper" inference, moved up a level. `vike_config::armed_for_live`
//! therefore returns `LiveIntentVerdict::Undetermined` when the settings tree did not load, and
//! `refuses()` is true for it, so the unreadable-store row FAILS rather than degrading. In this verb
//! that branch is belt-and-braces: a tree that will not load already fails at the dispatcher (see
//! the `settings rows` finding's note in [`inspect`]). It is enforced in the type anyway, because the
//! cost is one variant and the failure it prevents is the one this whole section is about.
//!
//! # `--strict` exists so the two audiences do not have to share one disposition
//!
//! `--strict` promotes every warning to a failure. It is for an operator ASKING "is this box fully
//! configured?", never for a unit: pointing an `ExecStartPre=` at it would refuse a paper daemon
//! over a 0644 store, which is exactly the refusal `crates/vike-secrets/src/store/warnings.rs`'s
//! `StorePermissionWarning` argues against. The shipped units run the default disposition, and their
//! comments say why.
//!
//! A `<project>/.env` beside an absent store is no finding: nothing reads a credential from a file
//! since the credential FILE store was removed (2026-10-07), and every daemon unit in `deploy/`
//! carries that file as its `EnvironmentFile=` for operator tunables.
//!
//! # The arming row DETECTS; it does not legislate
//!
//! The arming-aware row above never treats an arming setting as an offence in itself — it only
//! decides how bad an already-broken store is. It DETECTS a false belief: the operator asked for
//! live, and the process cannot reach the credentials, so what runs is not what they configured. A
//! pre-check may detect; it may not legislate.
//!
//! # Redaction
//!
//! Same rule as `show`, and it is load-bearing for the same reason: this output lands in a journal
//! and in pasted issues. The credential store is disclosed by KEY COUNT only — never a name, never a
//! value — and every other detail string is a PATH, a count, or a message from a library documented
//! to carry neither (`vike_secrets::StorePermissionWarning`, `vike_config::ConfigError`,
//! whose own end-to-end gate is
//! `crates/vike-trader/tests/shipped_cli/config_cli.rs`'s `an_unknown_row_key_never_echoes_its_value`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vike_secrets::SETTINGS_DIR_ENV;

use self::findings::{daemon_profile_findings, retired_run_findings, retired_strategy_findings};
use self::findings::{settings_dir_finding, store_findings};
use self::render::{print_human, report_json};
#[cfg(test)]
use crate::cmd::args;
use crate::cmd::engine::{self, EngineCommand};
use crate::exit::Exit;

mod findings;
mod render;

// ---------------------------------------------------------------------------------------------
// Where the settings directory came from
// ---------------------------------------------------------------------------------------------

/// Which rung answered "where is `<project>/settings`?" — an answer only the DISPATCHER has.
///
/// It arrives as a parameter rather than being re-derived here for the reason `config show`'s
/// `settings_dir` does: a command that re-resolved the directory could name one nothing else reads.
/// It also keeps `VIKE_SETTINGS_DIR` out of this file as a read — the composition root owns the one
/// `std::env::vars()` sweep, and this module only needs to be TOLD which rung won.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirOrigin {
    /// `VIKE_SETTINGS_DIR` named it outright, so no walk happened at all.
    Named,
    /// The project walk found it: a checkout's workspace root, else a deployment's own `settings/`.
    Walk,
    /// Neither — no project above the working directory and no override.
    Unresolved,
}

impl DirOrigin {
    /// The stable wire spelling, pinned by test: `--json` is meant to be read by a monitor.
    fn as_str(self) -> &'static str {
        match self {
            DirOrigin::Named => "named",
            DirOrigin::Walk => "walk",
            DirOrigin::Unresolved => "none",
        }
    }

    /// How the header says it, in the operator's own terms.
    pub(crate) fn phrase(self) -> String {
        match self {
            DirOrigin::Named => format!("named outright by {SETTINGS_DIR_ENV}"),
            DirOrigin::Walk => "found by the project walk".to_string(),
            DirOrigin::Unresolved => "not resolved".to_string(),
        }
    }
}

/// Which rung answered, given the override's RAW value and what the resolver returned. PURE.
///
/// ⚠ The blank-value rule is `vike_paths::state_path::project_settings_dir_from`'s,
/// restated here because this
/// function has to agree with it and cannot call it. A whitespace-only `VIKE_SETTINGS_DIR` falls
/// THROUGH to the walk there, so reporting it as [`DirOrigin::Named`] would name a rung that did not
/// answer — and, worse, would take the FAIL disposition below on a directory nobody named.
/// `a_blank_override_is_the_walk_in_both_the_resolver_and_the_report` holds the two to the same rule.
pub(crate) fn dir_origin(override_value: Option<&str>, resolved: Option<&Path>) -> DirOrigin {
    if resolved.is_none() {
        return DirOrigin::Unresolved;
    }
    match override_value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(_) => DirOrigin::Named,
        None => DirOrigin::Walk,
    }
}

// ---------------------------------------------------------------------------------------------
// The report
// ---------------------------------------------------------------------------------------------

/// What one finding means for the exit code. Ordered, so the worst finding is `.max()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    /// Nothing to do. Includes the deliberately-unconfigured states — see the module doc's table.
    Ok,
    /// A degrade the operator may have chosen. Exit 0, unless `--strict`.
    Warn,
    /// A refusal: something the operator believes is configured is not. Always exit 1.
    Fail,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Fail => "fail",
        }
    }

    /// The human column: [`Level::as_str`] upper-cased, padded to a fixed width so the details
    /// line up without a width pass.
    fn tag(self) -> String {
        format!("{:<4}", self.as_str().to_ascii_uppercase())
    }
}

/// One thing that was checked, and what was found.
///
/// INVARIANT: `detail` never contains a credential VALUE — see the module doc's redaction note. It
/// may be multi-line (`vike_config::refuse_removed_env` returns a whole operator-facing block);
/// [`print_human`] indents the continuations.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finding {
    /// What was checked, as the operator names it (`settings database`, `credential store`).
    subject: String,
    level: Level,
    detail: String,
}

fn finding(subject: impl Into<String>, level: Level, detail: impl Into<String>) -> Finding {
    Finding { subject: subject.into(), level, detail: detail.into() }
}

/// Everything one `check` run found.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Report {
    settings_dir: Option<PathBuf>,
    origin: DirOrigin,
    findings: Vec<Finding>,
    /// The settings store could not be read NOW, in a state that cures itself
    /// (`vike_secrets::StoreError::cures_itself`): every other row was judged without it ([`exit_rung`]).
    store_cures_itself: bool,
}

impl Report {
    fn count(&self, level: Level) -> usize {
        self.findings.iter().filter(|f| f.level == level).count()
    }

    /// The worst thing found — `Ok` for an empty report, which cannot happen (every run checks at
    /// least the removed environment) but must not panic if it ever did.
    fn worst(&self) -> Level {
        self.findings.iter().map(|f| f.level).max().unwrap_or(Level::Ok)
    }

    /// The whole product of this command. `--strict` promotes warnings; nothing promotes an `Ok`.
    fn failed(&self, strict: bool) -> bool {
        match self.worst() {
            Level::Fail => true,
            Level::Warn => strict,
            Level::Ok => false,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The inspection
// ---------------------------------------------------------------------------------------------

/// Run every check and collect the findings. The ONE place a level is decided, so the disposition
/// table in the module doc has a single implementation to disagree with.
///
/// `settings_dir`, `origin` and `scope` come from the dispatcher; `env` is its one
/// `std::env::vars()` sweep; `tradehub` is the daemon that judges the active daemon profile
/// ([`daemon_profile_findings`]). Everything else is read here, through the SAME entry points the
/// daemons use — `vike_config::load` (via `describe`) and `vike_secrets::CredentialStore::read_all` —
/// because a second parser would drift from the first and a check that disagrees with the binary it
/// is checking is worse than no check.
/// The row of a store that will not open. ⚠ A state that cures itself names its own repair and is never told to restore: a
/// backup would lose every commit since it.
fn store_unreadable_words(e: &vike_secrets::StoreError) -> String {
    let unread = "this box's settings store could not be opened, so every ceiling below resolves to \
                  its compiled-in default";
    if e.cures_itself() {
        format!("{e} — {unread}")
    } else {
        format!(
            "{e} — {unread}. There is no repair command (`docs/decisions/0086`): restore the settings \
             database from the box's nightly backup"
        )
    }
}

fn inspect(
    settings_dir: Option<&Path>,
    origin: DirOrigin,
    env: &HashMap<String, String>,
    scope: vike_secrets::CredentialScope,
    tradehub: &EngineCommand,
) -> Report {
    let mut findings = Vec::new();

    // ── 1. A REMOVED environment variable ────────────────────────────────────────────────────
    // ⚠ In practice this row can only ever read OK, and that is not an oversight: `crate::run`
    // calls `vike_config::refuse_removed_env` BEFORE routing any verb, so a set variable exits the
    // process with the full refusal long before `check` is reached. It is computed rather than
    // asserted so the row stays correct if that order ever changes, and so the report is complete —
    // an operator running `check` is asking WHICH things were checked, and a check nobody can see
    // was performed is indistinguishable from one that was not. The refusal itself is gated
    // end-to-end, through the shipped binary, by `crates/vike-trader/tests/shipped_cli/config_check_cli.rs`'s
    // `a_removed_environment_variable_refuses_from_the_dispatcher`, whose name says which layer
    // answers.
    match vike_config::refuse_removed_env(env) {
        Ok(()) => {
            findings.push(finding("removed environment", Level::Ok, "no removed variable is set"))
        }
        Err(msg) => findings.push(finding("removed environment", Level::Fail, msg.trim_end())),
    }

    // ── 2. The settings directory itself ─────────────────────────────────────────────────────
    findings.push(settings_dir_finding(settings_dir, origin));

    // ── 3. The four settings files, through the loader every daemon goes through ─────────────
    // A load ERROR is one finding, not four: `vike_config::load` refuses at the FIRST offending
    // file exactly as a daemon does, so reporting what it refused is reporting what would happen.
    // Its message already names the file and the key.
    //
    // ⚠ The `Err` arm below is UNREACHABLE through the shipped binary, for the same reason the
    // removed-environment row above it can only ever read OK: `crate::run` calls `resolve_policy`,
    // which calls `vike_config::load` on this same directory, BEFORE routing any verb — and
    // `describe` starts by calling `load` again. A tree that fails here already exited the process
    // one layer up, with the loader's own message. Declared rather than deleted, and computed
    // rather than asserted, for the reasons that row gives: the ordering could change, a file could
    // change between the two loads, and a report an operator reads must say WHAT was checked. The
    // process-level refusal is gated in `crates/vike-trader/tests/shipped_cli/config_check_cli.rs`, whose
    // "refusals that fire ONE LAYER UP" section pins which layer answers.
    //
    // ⚠ CAPTURED, not re-loaded. The arming signal is the RESOLVED flags (`flags.tradehub_live`
    // and the two Polymarket gates), and it must be the same resolution this report just
    // described — re-calling `load` for it would be a second answer that can disagree with the
    // first. `None` here means the tree did not load AT ALL, which `armed_for_live` treats as
    // "could not tell", never as "not armed"; see the module doc's three-states section.
    //
    // ⚠ **THROUGH THE SETTINGS DATABASE TOO, and that is the whole reason this block is not
    // `describe`.** Decision 0057's Phase 1 makes the store a LAYER of the loader that
    // `vike_boot::boot` applies, so a pre-flight that resolved the four files ALONE would pass a
    // tree whose boot then refuses — from the `ExecStartPre=` of the unit whose start it was
    // supposed to protect. The rows go in exactly as the boot puts them in, so a typo'd row key or
    // a row that breaks a bound is refused HERE, by name, with the daemon still stopped.
    //
    // ⚠ A store that will not OPEN is a **FAIL** here, and the severity CHANGED with the crossing.
    // It was a `Warn` while the files always won, because an unreadable store then cost this box
    // nothing it resolved. It cannot stay one: whether a box resolves from the rows or from the
    // files is itself a fact IN the store, so a store that will not open means this command cannot
    // tell which artifact holds the ceilings — and this command's exit code is a deployed daemon's
    // `ExecStartPre=`. Reporting `Warn` would let that daemon start on a resolution nobody can
    // vouch for, which is the precise silence it exists to break.
    //
    // ⚠ The store finding is also where an ADOPTED box says so out loud: `SettingsSource`'s own
    // `Display` renders the seal, so *"ADOPTED … the rows answer and the settings files are not
    // read"* is one `Level::Ok` line rather than something an operator has to infer from a path.
    let store = settings_dir.map(vike_secrets::read_settings_in);
    match &store {
        Some(Ok(found)) => {
            findings.push(finding("settings database", Level::Ok, found.to_string()));
        }
        Some(Err(e)) => {
            findings.push(finding("settings database", Level::Fail, store_unreadable_words(e)));
        }
        None => {}
    }
    let mut store_refusal_scratch = String::new();
    let source = vike_config::StoreLayer::of(store.as_ref(), &mut store_refusal_scratch);
    // ⚠ **THE ENFORCEMENT POINT, and until this block existed it reported `OK` for both of the
    // states below.** `vike_config::Settings::seal_refusal`'s doc names this command as the surface
    // that stops a start — a deploy pre-flight and the daemons' `ExecStartPre=` both run it — which
    // is what licenses `apply_rows` marking rather than refusing. The `Some(Ok(found))` arm
    // above pushes `Level::Ok` unconditionally, rendering `SettingsSource`'s `Display`; measured at
    // `650907a37`, a box with a destroyed settings table printed *"ADOPTED … so the rows answer"*
    // and `Nothing is broken.` at exit 0.
    if let Some(Ok(src)) = &store
        && let (Some(found), Some(seal)) = (src.rows(), src.adoption())
    {
        // An ADOPTED box with no rows resolves every value from the compiled-in defaults, which
        // for `policy.order_value_max` is NO CEILING. `config_adopt.rs`'s `adopt` refuses to
        // CREATE this state by name — *"sealing a store with no settings rows would seal this box
        // into resolving from NOTHING — no ceiling, no dead-man"* — so a box that is IN it arrived
        // by some other route, and the command that refuses to create it must not report it as OK.
        if found.settings.is_empty() {
            findings.push(finding(
                "settings seal",
                Level::Fail,
                "this box's settings store is SEALED and carries NO settings rows at all, so \
                 every value it resolves is a compiled-in default — no ceiling. A sealed \
                 store with no rows means the rows were erased after the seal — a write always \
                 leaves at least the row it just wrote. There is no repair command \
                 (`docs/decisions/0086`): restore the settings database from the box's nightly \
                 backup"
                    .to_string(),
            ));
        }
        match vike_config::adoption_integrity(found, seal) {
            Ok(warnings) => {
                for why in warnings {
                    findings.push(finding("settings seal", Level::Warn, why));
                }
            }
            Err(e) => findings.push(finding("settings seal", Level::Fail, e.to_string())),
        }
    }
    // ⚠ **The UNKNOWN-SECTION row, named — the declared residual of
    // `crates/vike-config/src/mirror.rs`'s `section_values`, which reads such a row as nothing.**
    // That reader deliberately skips rather than refusing (see its own note for why), and this is
    // the surface where the skip stops being silent: `config show`'s ORIGIN column can only report
    // a key it RESOLVED, so a row outside the four-word vocabulary is invisible everywhere else.
    // `Fail`, unconditionally: `docs/decisions/0086` makes the rows the ONLY settings layer on
    // every box, so such a row is the only copy of whatever it holds on every box that carries one.
    if let Some(Ok(found)) = &store
        && let Some(rows) = found.rows()
    {
        let unknown: Vec<&str> = rows
            .settings
            .iter()
            .map(|r| r.section.as_str())
            .filter(|s| !vike_secrets::section_is_known(s))
            .collect();
        if !unknown.is_empty() {
            findings.push(finding(
                "settings rows",
                Level::Fail,
                format!(
                    "{} row(s) carry a section outside `{:?}` ({unknown:?}) and are read as \
                     NOTHING — no loader applies them and no other surface can name them. \
                     `setting.section`'s own CHECK refuses one, so a hand `INSERT` against an \
                     altered schema produced these. There is no repair command \
                     (`docs/decisions/0086`): restore the settings database from the box's \
                     nightly backup.",
                    unknown.len(),
                    vike_secrets::SETTINGS_SECTIONS
                ),
            ));
        }
    }

    let mut resolved_flags: Option<vike_config::Flags> = None;
    match vike_config::describe_with_source(settings_dir, source) {
        Ok(described) => {
            resolved_flags = Some(described.settings.flags);
            // ⚠ **A row that will not parse or apply is MARKED, never returned as `Err`** —
            // `crate::mirror::apply_rows`'s own doc argues why: a hard `Err` here would take this
            // very command down with the box it exists to diagnose. So the mark is checked
            // EXPLICITLY, as its own `Fail` finding, rather than trusted to surface through the
            // generic warnings loop below (which also carries it, at `Warn`, since
            // `mark_seal_refusal` pushes both channels) — this is the ENFORCEMENT POINT
            // `vike_config::Settings::seal_refusal`'s own doc names for exactly this command.
            if let Some(why) = &described.settings.seal_refusal {
                findings.push(finding("settings rows", Level::Fail, why.clone()));
                // ⚠ **THE CURE, ROW BY ROW** (decision 0161). The mark above says WHY the store
                // refuses; this names each stored row the loader refuses on its own and the exact
                // line that removes it, so an operator never has to compose `section.key` from a
                // pseudo-path. Only while the seal's row COUNT is sound: with the count off
                // `config unset` refuses (it would hide the erase), and the mark above already
                // names the backup as the cure for that.
                if let Some(Ok(src)) = &store
                    && let Some(rows) = src.rows()
                    && src
                        .adoption()
                        .is_none_or(|seal| vike_config::adoption_integrity(rows, seal).is_ok())
                {
                    for refused in vike_config::refused_rows(rows) {
                        findings.push(finding(
                            "settings rows",
                            Level::Fail,
                            format!(
                                "`{key}` is refused by the loader and keeps this store from \
                                 loading. Remove it with: vike-trader config unset {key}",
                                key = refused.key
                            ),
                        ));
                    }
                }
            }
            // The loader's non-fatal resolutions. It returns them as DATA rather than logging
            // (`vike_config::Settings::warnings` argues why), so somebody has to surface them, and
            // a command whose entire job is judging this tree is exactly that somebody.
            for w in &described.settings.warnings {
                findings.push(finding("settings", Level::Warn, w.clone()));
            }
        }
        Err(e) => findings.push(finding("settings rows", Level::Fail, e.to_string())),
    }

    // ── 4. The credential store ──────────────────────────────────────────────────────────────
    // `armed_for_live` decides ONE thing: whether an unreadable store is a degrade or a refusal
    // (the module doc's arming-aware section is the argument). It is not itself a finding — an
    // armed flag is a configuration, not a defect, and this verb detects rather than legislates.
    findings.extend(store_findings(
        settings_dir,
        scope,
        &vike_config::armed_for_live(resolved_flags),
    ));

    // ── 5. The ACTIVE daemon profile, judged by the daemon ───────────────────────────────────
    findings.extend(daemon_profile_findings(settings_dir, matches!(store, Some(Ok(_))), tradehub));
    findings.extend(retired_strategy_findings(settings_dir));
    findings.extend(retired_run_findings(settings_dir));

    Report {
        settings_dir: settings_dir.map(Path::to_path_buf),
        origin,
        findings,
        store_cures_itself: matches!(&store, Some(Err(e)) if e.cures_itself()),
    }
}

/// The one row whose LEVEL is computed rather than declared — see the module doc's arming-aware
/// section, which is the authority for the argument this function implements.
///
/// PURE, and split out for that reason: the disposition is the interesting part of this file and it
/// is decided in one place, over one input, so a test can drive both branches without a filesystem.
fn unreadable_store_finding(error: &str, armed: &vike_config::LiveIntentVerdict) -> Finding {
    match armed {
        vike_config::LiveIntentVerdict::Unarmed => finding(
            "credential store",
            Level::Warn,
            format!(
                "{error}. Nothing on this box is ARMED FOR LIVE, so the effect is the degrade \
                 `docs/decisions/0013-degrade-vs-refuse.md` records for the daemon itself: an empty \
                 map, no account running, authority reduced rather than redirected. FIX IT ANYWAY \
                 — `no credentials` and `cannot open` must never look the same, which is the whole \
                 reason `vike_secrets::StoreReadError` exists — but it does not stop this box \
                 starting. `--strict` counts it as an error."
            ),
        ),
        // ARMED. Every source is named in ONE pass: fixing a box one restart at a time is a worse
        // experience than being handed the list. NAMES only — these are settings rows, not the
        // store, and no value of any of them is echoed.
        vike_config::LiveIntentVerdict::Armed(sources) => {
            let names: Vec<&str> = sources.iter().map(|s| s.source).collect();
            finding(
                "credential store",
                Level::Fail,
                format!(
                    "{error}. This box is ARMED FOR LIVE ({}) and cannot read the file its venues \
                     authenticate from, so it would place NO orders while every surface reads live \
                     — set-but-unhonoured, the false belief \
                     `docs/decisions/0013-degrade-vs-refuse.md` refuses on (question 2). Repair the \
                     file's ownership/permissions, or disarm by clearing the source(s) above and \
                     start as the paper deployment you then have.",
                    names.join(", ")
                ),
            )
        }
        // ⚠ UNKNOWN is not UNARMED. Every arming source is a resolved setting and the settings
        // tree did not load, so nothing here can say this box is paper — and "no signal ⇒ assume
        // paper" is the exact inference that left a switchless-venue box degrading. Unreachable
        // through the shipped binary (the dispatcher refuses a tree that will not load, and this
        // report carries its own `settings files` FAIL besides), which is why it can afford to be
        // the strict answer: it costs a correct deployment nothing.
        vike_config::LiveIntentVerdict::Undetermined => finding(
            "credential store",
            Level::Fail,
            format!(
                "{error}. …and whether this box is ARMED FOR LIVE could not be determined, because \
                 the settings tree did not load — so `flags.tradehub_live` and the other arming \
                 rows have no resolved value. An unreadable store is only a tolerable degrade \
                 on a box known to be paper, and this one is not known to be anything. Fix the \
                 settings failure reported above first; this row is a consequence of it."
            ),
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// Command entry
// ---------------------------------------------------------------------------------------------
/// `config check`'s arguments, as `clap` reads them — and, parsed, the whole command line.
#[derive(clap::Args, Debug, Default, PartialEq, Eq)]
#[command(
    about = "Validate this box's settings store, credential store and active daemon profile; the \
             EXIT CODE is the product",
    after_help = "exit 0 = nothing is broken; exit 1 = something the operator believes is \
                  configured is not; exit 3 = the settings store could not be read now (another \
                  process holds it): run it again"
)]
pub(crate) struct CheckCommand {
    #[arg(long, help = "the same report as one JSON object")]
    json: bool,
    #[arg(
        long,
        help = "promote every WARNING to a failure. For an operator asking `is this box fully \
                configured?`, NOT for a systemd ExecStartPre= — it refuses a paper deployment \
                over an absent-but-legitimate configuration"
    )]
    strict: bool,
    #[arg(
        long,
        value_name = "PATH",
        help = "the vike-tradehub binary that judges the ACTIVE daemon profile (`--check-profile`). \
                Default: a standalone vike-tradehub in <project>/bin or beside vike-trader, else the \
                vike-backend multicall there, else PATH"
    )]
    tradehub: Option<String>,
}

/// Read `config check`'s argv tail (the arguments after `config check`) through the plane's own
/// parser, so a test meets the grammar an operator does.
#[cfg(test)]
fn parse_args(argv: impl Iterator<Item = String>) -> Result<CheckCommand, args::Stop> {
    let argv = std::iter::once("check".to_string()).chain(argv);
    match crate::cmd::config::parse(argv)? {
        crate::cmd::config::Sub::Check(cmd) => Ok(cmd),
        other => unreachable!("`check` parsed as {other:?}"),
    }
}

/// Entry point [`crate::cmd::config`] routes the `check` verb to.
///
/// `settings_dir` and `origin` are the dispatcher's own answers — see [`DirOrigin`] — and so are
/// `scope`, the credential scope the boot parsed out of `VIKE_NO_LIVE_KEYS`, and `project_root`, whose
/// `bin/` is where the daemon that judges the profile is looked for first.
pub(crate) fn run(
    args: CheckCommand,
    settings_dir: Option<&Path>,
    origin: DirOrigin,
    scope: vike_secrets::CredentialScope,
    project_root: Option<&Path>,
) -> ExitCode {
    let report = report_of(args.tradehub.as_deref(), settings_dir, origin, scope, project_root);

    if args.json {
        match serde_json::to_string_pretty(&report_json(&report, args.strict)) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("vike-trader config check: cannot serialize the report: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print_human(&report, args.strict);
    }

    if report.failed(args.strict) {
        // ONE line on stderr as well, so `journalctl -p err` catches an ExecStartPre= refusal
        // without anyone having to read the whole report first. The report itself stays on stdout:
        // it is this command's normal output, whatever the verdict.
        eprintln!(
            "vike-trader config check: FAILED — {} error(s), {} warning(s){}{}",
            report.count(Level::Fail),
            report.count(Level::Warn),
            if args.strict { " (--strict: warnings count as errors)" } else { "" },
            if report.store_cures_itself {
                "; the settings store could not be read NOW, so run the check again"
            } else {
                ""
            }
        );
    }
    exit_rung(&report, args.strict).into()
}

/// The report [`run`] judges: the environment swept here, the daemon that judges the active profile found
/// from `tradehub` (`--tradehub`) and `project_root`.
fn report_of(
    tradehub: Option<&str>,
    settings_dir: Option<&Path>,
    origin: DirOrigin,
    scope: vike_secrets::CredentialScope,
    project_root: Option<&Path>,
) -> Report {
    let env: HashMap<String, String> = std::env::vars().collect();
    let tradehub = engine::locate_tradehub(tradehub, project_root);
    inspect(settings_dir, origin, &env, scope, &tradehub)
}

/// `config check --json`'s document (not strict), for the support bundle's `config_check.json`: the
/// report [`run`] would judge on this box.
pub(crate) fn json_document(
    settings_dir: Option<&Path>,
    origin: DirOrigin,
    scope: vike_secrets::CredentialScope,
    project_root: Option<&Path>,
) -> serde_json::Value {
    report_json(&report_of(None, settings_dir, origin, scope, project_root), false)
}

/// The exit a report collapses to: [`Exit::Ok`], or [`Exit::Failed`] for a refusal, or [`Exit::Connect`] (the rung a
/// wrapper retries on) when the settings store could not be read NOW (`vike_secrets::StoreError::cures_itself`: another
/// process held it past the busy wait, or a killed writer's journal waits for a reader that may write). Every other row
/// was then judged without the store, so that is no refusal: the server install's supervisor PARKS a daemon on a 1 and
/// retries any other failure (`deploy/docker/entrypoint.sh`'s `start_server_daemon`).
fn exit_rung(report: &Report, strict: bool) -> Exit {
    match (report.failed(strict), report.store_cures_itself) {
        (false, _) => Exit::Ok,
        (true, true) => Exit::Connect,
        (true, false) => Exit::Failed,
    }
}

#[path = "tests/check.rs"]
#[cfg(test)]
mod config_check_tests;
