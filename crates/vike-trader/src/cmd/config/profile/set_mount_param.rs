//! `vike-trader config profile mount set-param --mount <PROFILE>:<ORD> --key NAME --value V [--dry-run]` — **ONE stored
//! daemon mount's ONE `[strategy.params]` row, set to V**, every other mount, param and setting of the body kept
//! as it is.
//!
//! # Why a verb of its own
//!
//! A knob the mount's strategy file declares had no writer: `config profile create daemon` REPLACES the whole body and
//! spells only `--qty`/`--half-spread`, `trade` deliberately spells no `UpdateParams`, and the store is never
//! edited by hand. The case that asked for it is the CI box's spread maker, whose `max_half_spread_ticks` the owner
//! raised on 2026-11-19 (the crypto preset's 60 ticks is below the commission floor on bybit's 0.1 tick).
//!
//! # The rules
//!
//! - **The value is stored in the kind the mount's strategy file declares for the key** (the owner's ruling of
//!   2026-12-25): its header's `[params.<key>] type` (`vike_strategy::file::ParamType`), read as the daemon reads
//!   it at its start: the file under the user's strategies folder beside these settings
//!   (`vike_paths::state_path::strategies_dir_beside`, `vike_strategy::file::scan::resolve`), its header through
//!   `vike_strategy::file::StrategyFileHeader::parse_file`. `--value` is read as TOML
//!   (`vike_config::params_text::parse_scalar`): an `integer` is stored as a `vike_model::params::ParamValue::Int`
//!   (`3.5` is refused), a `number` as a `ParamValue::Float` (`150` is stored `150.0`), a `bool` as a
//!   `ParamValue::Bool` (`true` or `false`), a `table` or a `size` as a `ParamValue::Table` (an inline table,
//!   `{ order_units = 0.01 }`), an `array` as a `ParamValue::List` (`["a", "b"]`), and a `text` or a `model` as
//!   the text typed (`text_or_integer`: an integer when it is one, else the text). The header's own checks the
//!   daemon runs at its start (`crates/vike-tradehub/src/config/mount.rs`'s `check_params`: the trade size, the
//!   kind, the range) then refuse what the daemon would refuse, in their words
//!   (`crate::refusals::RefusalCliMountVerb::ParamRefused`), and nothing is written. The row
//!   is the value's `ParamValue` rendering, the TOML the daemon's loader reads back out of `[strategy.params]` in
//!   the same kind (`vike_secrets::profile_store::render_daemon_toml`). An empty value is refused.
//! - **A key the header does not declare is refused**, nothing written: the daemon refuses it at its start
//!   (`crates/vike-tradehub/src/refusals.rs`'s `ParamsUnread`, a crate this one may not link), so this verb says it
//!   with the header's own list of what the file reads (`StrategyFileHeader::readable_keys`), as
//!   `RefusalCliMountVerb::ParamUndeclared`.
//! - **A header that cannot be read refuses the write** (`RefusalCliMountVerb::ParamHeaderUnread`: the mount names
//!   no file, the settings have no project
//!   folder, the file is missing or unreadable, its header does not parse): the kind is the header's to say, and
//!   a guessed kind is a value the strategy's reader ignores, so it runs at its compiled default. The daemon reads
//!   the same file from the same folder at its start, so a mount whose header cannot be read here does not start
//!   there either.
//! - **A cost param** (`vike_model::is_cost_key`: they price the mount's paper book, decision 0327) is never the
//!   header's to declare, and no file is read: `--value` is read as TOML (`parse_scalar`) and judged by THE cost
//!   grammar alone (`vike_fills::costs::costs_of` over that one key, nothing stated), the call the daemon prices the
//!   book by at its start. It accepts a table of one kind (`commission = { percent = 0.05 }`, `per_contract`,
//!   `per_order`, `probability_scaled`; `slippage = { percent = 0.02 }` or `{ ticks = 2, tick_size = 0.5 }`), stored
//!   as a `ParamValue::Table`; what it refuses (a bare number, its retired spelling, with the table written out; a
//!   retired key; two kinds or none) is refused in its words (`RefusalCliMountVerb::ParamCostRefused`, the
//!   grammar's id shown), and nothing is written. A `{ ticks = .. }` without `tick_size` is refused here though a
//!   file stating a ticks slippage would lend one at the daemon's start: nothing is stated, as no file is read.
//! - **The key is a bare TOML key** (`[A-Za-z0-9_-]+`): the renderer writes it unquoted, so any other spelling
//!   is a document the daemon refuses whole at its start.
//! - **Under a `.rhai` strategy file the value must be a number**, the daemon's own load rule
//!   (`ProfileDaemon::validate_script`), but a cost param's and a `size` table: `vike_rhai::param_read_by_script`,
//!   the one law the daemon and the backtest call too. No key is refused by name: the
//!   retired `qty`, `half_spread` and `resolution_ts_ms` the loader refuses are MOUNT columns, and
//!   `qty`/`half_spread` are the maker's params. Whether a `.rhai` script asks for the key (`param()`) is answered
//!   at the daemon's start, and `vike-trader config check` judges the active profile through the daemon's own loader.
//! - **A row already holding V answers `unchanged`** (exit 0); otherwise the report is `old -> new`, `<unset>`
//!   for a key the mount did not carry.
//! - **The write** stores the profile's body again with that one row changed
//!   (`vike_secrets::profile_store::update_profile`, which keeps the `active` bit and sets the row on the body read
//!   under the write's own lock, so a concurrent edit of the body is kept) and is recorded as `config
//!   rename-symbol` records a mount write (`crate::cmd::settings_write`). A running daemon keeps the mount it
//!   started on: the change binds at its next start.
//! - **`--dry-run`** says what would change and writes nothing.
//! - Not on the MCP surface, as no `config` writer is.

use std::path::Path;
use std::process::ExitCode;

use vike_change_journal::{Change, ChangeActor, ChangeOutcome};
use vike_config::params_text::parse_scalar;
use vike_model::params::{ParamValue, Params};
use vike_secrets::profile_store::{
    ProfileKind, ProfileOperatorWrite, read_profiles, update_profile,
};
use vike_strategy::file::scan::{StrategyFileLanguage, language_of, resolve};
use vike_strategy::file::{ParamType, StrategyFileHeader};

use crate::cmd::args;
use crate::cmd::config::rename_symbol::parse_mount;
use crate::cmd::settings_write;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliMountVerb;

/// The program name this verb is read and reported under.
const BIN: &str = "vike-trader config profile mount set-param";

/// `config profile mount set-param`'s arguments, as `clap` reads them.
#[derive(clap::Args, Debug)]
#[command(
    about = "Set ONE stored daemon mount's ONE strategy param, keeping the rest of the body",
    long_about = "Set ONE `[strategy.params]` row of ONE stored daemon profile's mount (--mount \
                  PROFILE:ORD),\nkeeping every other mount, param and setting. The value is stored \
                  in the type the mount's\nstrategy file header declares for --key: an integer, a \
                  number (a float), a bool (true or false),\na table or a size (an inline TOML \
                  table: '{ order_units = 0.01 }'), an array, or text. A key the\nheader does not \
                  declare, a value of another type and a header that cannot be read are refused,\n\
                  nothing written. A cost param (commission, slippage) is a table of one kind, \
                  judged by the\ncost grammar the daemon prices the paper book by: '{ percent = 0.05 }', \
                  '{ per_order = 1.0 }',\n'{ ticks = 2, tick_size = 0.5 }'; a bare number is refused \
                  with that form written out.\nA row already holding the value is unchanged (exit 0). \
                  A running daemon keeps its\nmount: the change binds at its next start."
)]
pub(crate) struct SetMountParamCommand {
    #[arg(
        long,
        value_name = "PROFILE:ORD",
        help = "the stored daemon profile's mount of that ordinal (`tradehub:0`)"
    )]
    mount: String,
    #[arg(long, value_name = "NAME", help = "the `[strategy.params]` key, a bare TOML key")]
    key: String,
    #[arg(
        long,
        value_name = "VALUE",
        help = "stored in the type the strategy file header declares for --key; a cost param's is a \
                table of one kind"
    )]
    value: String,
    #[arg(long, help = "say what would change and write nothing")]
    dry_run: bool,
}

#[derive(Debug)]
struct Args {
    profile: String,
    ord: i64,
    key: String,
    value: String,
    dry_run: bool,
}

impl SetMountParamCommand {
    fn into_args(self) -> Result<Args, String> {
        let (profile, ord) = parse_mount(&self.mount)?;
        // The renderer writes the key unquoted (`render_daemon_toml`), so only a bare key reaches the loader whole.
        let bare = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        if self.key.is_empty() || !self.key.bytes().all(bare) {
            return Err(format!(
                "--key `{}` is not a params key: one or more of A-Z a-z 0-9 _ -. Nothing was \
                 written.",
                self.key
            ));
        }
        if self.value.is_empty() {
            return Err("--value is empty: name the value to store. Nothing was written.".into());
        }
        Ok(Args { profile, ord, key: self.key, value: self.value, dry_run: self.dry_run })
    }
}

/// Read `config profile mount set-param`'s argv tail through the plane's own parser.
#[cfg(test)]
fn parse(argv: impl Iterator<Item = String>) -> Result<Args, args::Stop> {
    use super::super::{MountVerb, ProfileVerb, Sub};
    parse_config_verb!(
        argv,
        "profile mount set-param",
        cmd in Sub::Profile { verb: ProfileVerb::Mount { verb: MountVerb::SetParam(cmd) } },
        BIN
    )
}

/// Entry point: the write, then its report.
pub(crate) fn run(cmd: SetMountParamCommand, ctx: settings_write::Context<'_>) -> ExitCode {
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

/// Cost param `key`'s `text` read as TOML (`parse_scalar`) and judged by THE cost grammar alone, over that one key
/// with nothing stated (`vike_fills::costs::costs_of`, the call the daemon prices the mount's paper book by): what
/// it accepts is a table of one kind.
///
/// # Errors
/// The grammar's refusal, in its words: a bare number its retired spelling's, with the table written out.
fn cost_value(key: &str, text: &str) -> Result<ParamValue, vike_fills::refusals::RefusalFillsCost> {
    let value = parse_scalar(text);
    let one: Params = [(key, value.clone())].into_iter().collect();
    vike_fills::costs::costs_of(&one, None, None)?;
    Ok(value)
}

/// The header of mount `ord` of daemon profile `profile`'s strategy file `file`, and the file's language, read as
/// the daemon reads them at its start (`crates/vike-tradehub/src/config/mount.rs`'s `resolve_mount_with`): under the
/// user's strategies folder beside `settings`, by the path rule, through the header reader.
///
/// # Errors
/// [`RefusalCliMountVerb::ParamHeaderUnread`], saying what could not be read.
fn mount_header(
    settings: &Path,
    (profile, ord): (&str, i64),
    file: Option<&str>,
) -> Result<(StrategyFileHeader, StrategyFileLanguage), RefusalCliMountVerb> {
    let unread = |why: String| RefusalCliMountVerb::ParamHeaderUnread {
        profile: profile.to_string(),
        ord,
        why,
    };
    let file = file.ok_or_else(|| unread("the mount names no strategy file".into()))?;
    let root = vike_paths::state_path::strategies_dir_beside(Some(settings)).ok_or_else(|| {
        unread("the settings directory has no project folder to hold the strategies folder".into())
    })?;
    let path = resolve(&root, file).map_err(unread)?;
    // `resolve` admits nothing but the two languages.
    let language = language_of(&path).unwrap_or(StrategyFileLanguage::Rust);
    let source =
        std::fs::read_to_string(&path).map_err(|e| unread(format!("{}: {e}", path.display())))?;
    Ok((StrategyFileHeader::parse_file(&source, language).map_err(unread)?, language))
}

/// `text` in `declared`, the type `header` declares for `key`, judged by the header's checks the daemon runs at its
/// start (`crates/vike-tradehub/src/config/mount.rs`'s `check_params`), in their order: the trade size, then the
/// type and the range.
///
/// # Errors
/// What the checks refuse, in their words.
fn declared_value(
    header: &StrategyFileHeader,
    declared: ParamType,
    key: &str,
    text: &str,
) -> Result<ParamValue, String> {
    let value = match (declared, parse_scalar(text)) {
        // As before the header was read: `150` is stored `150.0`.
        (ParamType::Number, ParamValue::Int(i)) => ParamValue::Float(i as f64),
        (ParamType::Text | ParamType::Model, _) => ParamValue::Str(text.to_string()),
        (ParamType::TextOrInteger, ParamValue::Int(i)) => ParamValue::Int(i),
        (ParamType::TextOrInteger, _) => ParamValue::Str(text.to_string()),
        // Every other kind is its TOML reading, which the checks below refuse when it is not that kind.
        (_, parsed) => parsed,
    };
    let one: Params = [(key, value.clone())].into_iter().collect();
    header.trade_size(&one).map_err(|e| e.to_string())?;
    let mut bad = header.mistyped_params(&one);
    bad.extend(header.out_of_range_params(&one));
    if !bad.is_empty() {
        return Err(bad.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "));
    }
    Ok(value)
}

fn execute(args: &Args, ctx: &settings_write::Context<'_>) -> CommandResult<String> {
    let dir = ctx.settings_dir.ok_or_else(|| {
        CliError::failed(
            "no settings directory resolved — there is no store to set a mount param in. Set \
             VIKE_SETTINGS_DIR, or run from a project that has one.",
        )
    })?;
    let (profile, ord) = (args.profile.as_str(), args.ord);
    let db = vike_secrets::db_path_in(dir);
    let profiles = read_profiles(&db).map_err(|e| CliError::failed(e.to_string()))?;
    let body = match profiles.by_name(profile) {
        Some(stored) if stored.row.kind == ProfileKind::Daemon => stored.clone(),
        Some(stored) => {
            return Err(CliError::usage(format!(
                "`{profile}` is stored as a `{}` profile, and only a daemon profile has mounts. \
                 Nothing was written.",
                stored.row.kind.sql_word()
            )));
        }
        None => {
            return Err(CliError::usage(format!(
                "no stored profile called `{profile}` in {}. Nothing was written.",
                db.display()
            )));
        }
    };
    let Some(mount) = body.mounts.iter().find(|mount| mount.ord == ord) else {
        return Err(CliError::usage(format!(
            "daemon profile `{profile}` has no mount {ord}. Nothing was written."
        )));
    };
    let file = mount.strategy_file.as_deref().unwrap_or_default();
    // A cost key (`vike_model::is_cost_key`) is the paper book's, never the header's or the script's (decision
    // 0327): the daemon sets it aside before its header checks and its Rhai rule.
    let value = if vike_model::is_cost_key(&args.key) {
        cost_value(&args.key, &args.value).map_err(|refused| {
            let refused = RefusalCliMountVerb::ParamCostRefused {
                profile: profile.to_string(),
                ord,
                value: args.value.clone(),
                refusal: Box::new(refused.carried()),
            };
            CliError::usage(refused.rendered())
        })?
    } else {
        let (header, language) = mount_header(dir, (profile, ord), mount.strategy_file.as_deref())
            .map_err(|refused| CliError::failed(refused.rendered()))?;
        let Some(declared) = header.param(&args.key) else {
            let refused = RefusalCliMountVerb::ParamUndeclared {
                profile: profile.to_string(),
                ord,
                file: file.to_string(),
                key: args.key.clone(),
                reads: header.readable_keys(),
            };
            return Err(CliError::usage(refused.rendered()));
        };
        let value = declared_value(&header, declared.r#type, &args.key, &args.value).map_err(
            |findings| {
                let refused = RefusalCliMountVerb::ParamRefused {
                    profile: profile.to_string(),
                    ord,
                    file: file.to_string(),
                    value: args.value.clone(),
                    findings,
                };
                CliError::usage(refused.rendered())
            },
        )?;
        // The daemon's Rhai load rule, the one law the daemon and the backtest call.
        if language == StrategyFileLanguage::Rhai
            && !vike_rhai::param_read_by_script(&args.key, &value)
        {
            return Err(CliError::usage(format!(
                "mount {profile}:{ord} runs the Rhai file `{file}`, whose `[strategy.params]` values the \
                 daemon refuses unless each is a NUMBER, and `{}` is not one. Nothing was written.",
                args.value
            )));
        }
        value
    };
    let what = format!("mount {profile}:{ord} ({}) param `{}`", mount.venue, args.key);
    let new = value.to_string();
    let row = (ord, args.key.clone());
    let old = body.params.get(&row).cloned();
    if old.as_deref() == Some(new.as_str()) {
        return Ok(format!("unchanged — {what} already holds {new}. Nothing was written."));
    }
    let shown_old = old.as_deref().unwrap_or("<unset>");
    if args.dry_run {
        return Ok(format!(
            "would set {what}: {shown_old} -> {new} — NOTHING WAS WRITTEN (--dry-run)."
        ));
    }
    let key = format!("profile.daemon.{profile}.mount.{ord}.param.{}", args.key);
    let record = |outcome: ChangeOutcome, reason: Option<&str>| {
        let change = Change::set_setting(
            outcome,
            ChangeActor::cli("vike-trader"),
            "profile",
            &key,
            old.as_deref(),
            &new,
        )
        .with_reason(reason);
        settings_write::record_change(ctx, &key, "written", outcome, &change);
    };
    // The ONE row is set on the body read under the write's own lock (`update_profile`), so an edit
    // of another part of this body landing since the read above is kept, not lost (decision 0297).
    match update_profile(
        &db,
        profile,
        &ProfileOperatorWrite::claim(BIN),
        ctx.now_ms / 1000,
        vike_model::AssetClass::SQL_WORDS,
        |held| {
            let mut held = held
                .filter(|p| {
                    p.row.kind == ProfileKind::Daemon && p.mounts.iter().any(|m| m.ord == ord)
                })
                .ok_or_else(|| {
                    format!(
                        "daemon profile `{profile}` no longer holds mount {ord}: it changed while \
                         this ran. Nothing was written."
                    )
                })?;
            held.params.insert(row, new.clone());
            Ok(Some(held))
        },
    ) {
        Ok(_) => {
            record(ChangeOutcome::AppliedPendingRestart, None);
            Ok(format!(
                "set {what}: {shown_old} -> {new}; a running daemon keeps the mount it started on, so \
                 it binds at the daemon's next start."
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
    use std::path::PathBuf;

    use super::*;
    use crate::cmd::config::rename_symbol::tests::{
        ctx, journal_text, store_body, store_prod2_tradehub, tradehub,
    };
    use crate::exit::Exit;

    fn parsed(argv: &[&str]) -> Result<Args, args::Stop> {
        parse(argv.iter().map(|s| (*s).to_string()))
    }

    const MAX_TICKS: [&str; 6] =
        ["--mount", "tradehub:0", "--key", "max_half_spread_ticks", "--value", "150"];

    /// The the CI box maker's file: every key it reads a `number` or a `text`.
    const SPREAD_MAKER: &str = "market_making/spread_maker.rs";
    /// The grid: `size` a `size`, `rungs` an `integer`, `bounded01` a `bool`, `step` a `number`.
    const GRID: &str = "grid_dca/grid.rs";

    /// The library's text of `rel` (`strategies/<rel>`), what a user's copy of it holds.
    fn library(rel: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies").join(rel);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// A project whose `settings/` store holds `store_prod2_tradehub`'s profile with its mount naming `file` (the
    /// maker's `qty` and `half_spread` params kept only for the maker's own file: no other reads them), and whose
    /// user's strategies folder (the one the daemon reads) holds each `(path in it, text)` of `files`. The project
    /// and its settings directory.
    fn project(file: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let settings = d.path().join("settings");
        std::fs::create_dir_all(&settings).unwrap();
        vike_secrets::create_empty_store_for_test(&vike_secrets::db_path_in(&settings)).unwrap();
        store_prod2_tradehub(&settings);
        let mut body = tradehub(&settings);
        body.mounts[0].strategy_file = Some(file.into());
        if file != SPREAD_MAKER {
            body.params.clear();
        }
        store_body(&settings, &body);
        let strategies = vike_paths::state_path::strategies_dir_beside(Some(&settings)).unwrap();
        for (rel, text) in files {
            let path = strategies.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        (d, settings)
    }

    /// The the CI box maker's project: its file in the user's folder.
    fn maker_project() -> (tempfile::TempDir, PathBuf) {
        project(SPREAD_MAKER, &[(SPREAD_MAKER, library(SPREAD_MAKER).as_str())])
    }

    #[test]
    fn the_parser_takes_a_mount_a_bare_key_and_a_value() {
        let a = parsed(&MAX_TICKS).unwrap();
        assert_eq!(
            (a.profile.as_str(), a.ord, a.key.as_str()),
            ("tradehub", 0, "max_half_spread_ticks")
        );
        assert!(!a.dry_run);
        for bad in [
            &["--mount", "tradehub", "--key", "k", "--value", "1"][..],
            &["--mount", "tradehub:-1", "--key", "k", "--value", "1"],
            &["--mount", "tradehub:0", "--key", "", "--value", "1"],
            &["--mount", "tradehub:0", "--key", "a b", "--value", "1"],
            &["--mount", "tradehub:0", "--key", "a.b", "--value", "1"],
            &["--mount", "tradehub:0", "--key", "k", "--value", ""],
            &["--mount", "tradehub:0", "--key", "k"],
        ] {
            assert!(parsed(bad).is_err(), "{bad:?}");
        }
        assert!(parsed(&["--help"]).unwrap_err().is_help());
    }

    /// **A write changes exactly the one row**, keeps the selection, journals it, loads through the daemon's own
    /// loader as a float (the maker's header declares a `number`), and the same write again is `unchanged`.
    #[test]
    fn a_write_changes_exactly_one_row_and_a_rerun_is_unchanged() {
        let (_project, settings) = maker_project();
        let state = settings.join("state");
        let before = tradehub(&settings);
        let args = parsed(&MAX_TICKS).unwrap();
        let report = execute(&args, &ctx(&settings, &state)).unwrap();
        assert!(
            report.starts_with(
                "set mount tradehub:0 (bybit) param `max_half_spread_ticks`: <unset> -> 150.0;"
            ),
            "{report}"
        );
        let mut want = before.clone();
        want.params.insert((0, "max_half_spread_ticks".into()), "150.0".into());
        let after = tradehub(&settings);
        assert_eq!(after, want, "one row added, the rest of the body byte-identical");
        assert!(after.row.active, "the write keeps the selection");
        let journal = journal_text(&state);
        assert!(journal.contains("profile.daemon.tradehub.mount.0.param.max_half_spread_ticks"));
        let daemon = vike_tradehub::profile_rows::rows_to_daemon_profile(&after)
            .expect("the daemon's loader takes the body");
        let params = &daemon.strategy.as_ref().expect("a strategy table").params;
        assert_eq!(params.get("max_half_spread_ticks"), Some(&ParamValue::Float(150.0)));

        let again = execute(&args, &ctx(&settings, &state)).unwrap();
        assert!(again.starts_with("unchanged"), "{again}");
        let changed =
            parsed(&["--mount", "tradehub:0", "--key", "qty", "--value", "0.002"]).unwrap();
        let report = execute(&changed, &ctx(&settings, &state)).unwrap();
        assert!(report.contains("`qty`: 0.001 -> 0.002;"), "{report}");
    }

    /// `--dry-run` says what would change and writes nothing.
    #[test]
    fn a_dry_run_writes_nothing() {
        let (_project, settings) = maker_project();
        let state = settings.join("state");
        let before = tradehub(&settings);
        let mut argv = MAX_TICKS.to_vec();
        argv.push("--dry-run");
        let report = execute(&parsed(&argv).unwrap(), &ctx(&settings, &state)).unwrap();
        assert!(report.contains("<unset> -> 150.0 — NOTHING WAS WRITTEN"), "{report}");
        assert_eq!(tradehub(&settings), before);
        assert!(!state.exists(), "a rehearsal writes no ledger row");
    }

    /// A mount the store does not hold, a profile it does not hold, and a text value on a Rhai mount are refused,
    /// and nothing is written.
    #[test]
    fn a_missing_mount_or_profile_and_text_on_a_rhai_mount_are_refused() {
        let (_maker, settings) = maker_project();
        let state = settings.join("state");
        let before = tradehub(&settings);
        for (mount, says) in [("tradehub:1", "has no mount 1"), ("nonsuch:0", "no stored profile")]
        {
            let args = parsed(&["--mount", mount, "--key", "k", "--value", "1"]).unwrap();
            let e = execute(&args, &ctx(&settings, &state)).unwrap_err();
            assert_eq!(e.exit, Exit::Usage);
            assert!(e.message.contains(says), "{mount}: {}", e.message);
        }
        assert_eq!(tradehub(&settings), before);

        let header =
            "//! ```toml\n//! [strategy]\n//! [params.mode]\n//! type = \"text\"\n//! ```\n";
        let (_rhai, settings) = project("scripts/maker.rhai", &[("scripts/maker.rhai", header)]);
        let state = settings.join("state");
        let before = tradehub(&settings);
        let text = parsed(&["--mount", "tradehub:0", "--key", "mode", "--value", "fast"]).unwrap();
        let e = execute(&text, &ctx(&settings, &state)).unwrap_err();
        assert!(e.message.contains("NUMBER"), "{}", e.message);
        assert_eq!(tradehub(&settings).params, before.params);
    }

    /// **grid's knobs are stored in the kinds its header declares** (the owner's ruling of 2026-12-25): `size` the
    /// table one rung's order is (left unset, the file's own default is ONE WHOLE UNIT a rung), `rungs` an integer,
    /// `bounded01` a bool, `step` a float. The daemon's loader reads each back in that kind, and the daemon's resolve
    /// takes the whole table through the file's header (`check_params`) up to the sandboxed open.
    #[test]
    fn grids_knobs_are_stored_in_the_kinds_its_header_declares() {
        let (_project, settings) = project(GRID, &[(GRID, library(GRID).as_str())]);
        let state = settings.join("state");
        for (key, value, stored) in [
            ("size", "{ order_units = 0.01 }", "{ order_units = 0.01 }"),
            ("rungs", "3", "3"),
            ("bounded01", "true", "true"),
            ("step", "5", "5.0"),
        ] {
            let args = parsed(&["--mount", "tradehub:0", "--key", key, "--value", value]).unwrap();
            let report = execute(&args, &ctx(&settings, &state)).unwrap();
            assert!(report.contains(&format!("`{key}`: <unset> -> {stored};")), "{report}");
        }
        let daemon = vike_tradehub::profile_rows::rows_to_daemon_profile(&tradehub(&settings))
            .expect("the daemon's loader takes the body");
        let params = &daemon.strategy.as_ref().expect("a strategy table").params;
        let size: Params = [("order_units", 0.01)].into_iter().collect();
        assert_eq!(params.get("size"), Some(&ParamValue::Table(size)));
        assert_eq!(params.get("rungs"), Some(&ParamValue::Int(3)));
        assert_eq!(params.get("bounded01"), Some(&ParamValue::Bool(true)));
        assert_eq!(params.get("step"), Some(&ParamValue::Float(5.0)));
        // The resolve judges the header against the table before it opens the file's sandboxed process, so a
        // stand-in opener reached is every check passed.
        const OPENED: &str = "the stand-in opener was reached";
        let strategies = vike_paths::state_path::strategies_dir_beside(Some(&settings)).unwrap();
        match daemon.resolve_mount_with(&strategies, false, &|_| Err(OPENED.to_string())) {
            Err(e) => assert_eq!(e, OPENED),
            Ok(_) => panic!("the stand-in opener mounts nothing"),
        }
    }

    /// **What grid's header refuses is refused here**, nothing written: a key it does not declare (with what it
    /// reads), and a value of another kind than the key's, in the header's own words (a bare number or a word for
    /// `size` in the trade size's).
    #[test]
    fn an_undeclared_key_or_a_value_of_another_kind_is_refused_and_nothing_is_written() {
        let (_project, settings) = project(GRID, &[(GRID, library(GRID).as_str())]);
        let state = settings.join("state");
        let before = tradehub(&settings);
        for (key, value, says) in [
            ("sizee", "1", "does not declare `sizee`"),
            ("rungs", "3.5", "`rungs` wants an integer, got float"),
            ("bounded01", "yes", "`bounded01` wants a boolean, got string"),
            ("step", "wide", "`step` wants a number (integer or float), got string"),
            ("size", "0.01", "the bare number 0.01"),
            ("size", "units", "is a string: a size is a table of one kind"),
        ] {
            let args = parsed(&["--mount", "tradehub:0", "--key", key, "--value", value]).unwrap();
            let e = execute(&args, &ctx(&settings, &state)).unwrap_err();
            assert_eq!(e.exit, Exit::Usage, "{key} = {value}: {}", e.message);
            assert!(e.message.contains(says), "{key} = {value}: {}", e.message);
            assert!(e.message.ends_with("Nothing was written."), "{}", e.message);
        }
        let args = parsed(&["--mount", "tradehub:0", "--key", "sizee", "--value", "1"]).unwrap();
        let e = execute(&args, &ctx(&settings, &state)).unwrap_err();
        assert!(e.message.contains("It reads: anchor (a string),"), "{}", e.message);
        assert_eq!(tradehub(&settings), before);
        assert!(!state.exists(), "a refusal writes no ledger row");
    }

    /// **A cost param is stored as the table of one kind the cost grammar takes** (decision 0327), with no file read
    /// (the mount's file is not in the user's folder here): the daemon's loader reads each back as that table, and
    /// the grammar the daemon prices the paper book by (`vike_fills::costs::costs_of`) reads them.
    #[test]
    fn a_cost_param_is_stored_as_the_grammars_table() {
        let (_project, settings) = project(GRID, &[]);
        let state = settings.join("state");
        for (key, value) in
            [("slippage", "{ percent = 0.02 }"), ("commission", "{ per_order = 1.0 }")]
        {
            let args = parsed(&["--mount", "tradehub:0", "--key", key, "--value", value]).unwrap();
            let report = execute(&args, &ctx(&settings, &state)).unwrap();
            assert!(report.contains(&format!("`{key}`: <unset> -> {value};")), "{report}");
        }
        let daemon = vike_tradehub::profile_rows::rows_to_daemon_profile(&tradehub(&settings))
            .expect("the daemon's loader takes the body");
        let params = &daemon.strategy.as_ref().expect("a strategy table").params;
        let percent: Params = [("percent", 0.02)].into_iter().collect();
        let per_order: Params = [("per_order", 1.0)].into_iter().collect();
        assert_eq!(params.get("slippage"), Some(&ParamValue::Table(percent)));
        assert_eq!(params.get("commission"), Some(&ParamValue::Table(per_order)));
        let costs =
            vike_fills::costs::costs_of(params, None, None).expect("the grammar reads them");
        assert!(costs.commission_set && costs.slippage_set, "{costs:?}");
    }

    /// **What the cost grammar refuses is refused here in its words**, its id shown, nothing written: a bare number
    /// (the retired spelling, the table written out), two kinds, an unknown kind, and text.
    #[test]
    fn a_cost_value_the_grammar_refuses_is_refused_and_nothing_is_written() {
        let (_project, settings) = project(GRID, &[]);
        let state = settings.join("state");
        let before = tradehub(&settings);
        for (key, value, id, says) in [
            (
                "slippage",
                "0.05",
                "profile.strategy.params.slippage_retired",
                "strategy.params.slippage = 0.05 is no longer read: write strategy.params.slippage = \
                 { percent = 0.05 }",
            ),
            (
                "commission",
                "0.05",
                "profile.strategy.params.commission_retired",
                "write strategy.params.commission = { percent = 0.05 }",
            ),
            (
                "slippage",
                "{ percent = 0.02, ticks = 2 }",
                "profile.strategy.params.slippage_not_one_kind",
                "names no one kind",
            ),
            (
                "commission",
                "{ per_trade = 1.0 }",
                "profile.strategy.params.commission_not_one_kind",
                "commission = { per_trade } names no one kind",
            ),
            ("slippage", "wide", "profile.strategy.params.cost_not_a_table", "got \"wide\""),
        ] {
            let args = parsed(&["--mount", "tradehub:0", "--key", key, "--value", value]).unwrap();
            let e = execute(&args, &ctx(&settings, &state)).unwrap_err();
            let head = format!(
                "error [{id}]: mount tradehub:0's cost param refuses `--value {value}`, as the daemon \
                 would at its start: "
            );
            assert_eq!(e.exit, Exit::Usage, "{key} = {value}: {}", e.message);
            assert!(e.message.starts_with(&head), "{key} = {value}: {}", e.message);
            assert!(e.message.contains(says), "{key} = {value}: {}", e.message);
            assert!(e.message.ends_with("Nothing was written."), "{}", e.message);
        }
        assert_eq!(tradehub(&settings), before);
        assert!(!state.exists(), "a refusal writes no ledger row");
    }

    /// **A header that cannot be read refuses the write**, nothing written: the mount's file is not in the user's
    /// strategies folder, or its header does not parse.
    #[test]
    fn a_header_that_cannot_be_read_refuses_the_write() {
        for files in [&[][..], &[(GRID, "fn main() {}\n")]] {
            let (_project, settings) = project(GRID, files);
            let state = settings.join("state");
            let before = tradehub(&settings);
            let args =
                parsed(&["--mount", "tradehub:0", "--key", "rungs", "--value", "3"]).unwrap();
            let e = execute(&args, &ctx(&settings, &state)).unwrap_err();
            assert_eq!(e.exit, Exit::Failed, "{}", e.message);
            assert!(
                e.message.starts_with(
                    "error [cli.config.mount.param.header_unread]: cannot read the header of mount \
                     tradehub:0's strategy file:"
                ) && e.message.ends_with("Nothing was written."),
                "{}",
                e.message
            );
            assert_eq!(tradehub(&settings), before);
        }
    }
}
