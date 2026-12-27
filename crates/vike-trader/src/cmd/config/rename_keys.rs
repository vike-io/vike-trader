//! `vike-trader config rename-keys [--yes]` — **every stored row still under a name the trading names
//! retired, moved to its new name** (step 2 of the trading names, the owner's yes of 2026-12-17):
//!
//! - the five `policy` rows (`vike_config::POLICY_KEY_RENAMES`);
//! - every stored profile body's rows named in `vike_model::PROFILE_KEY_RENAMES` (the run part's
//!   `risk.*` and `guards.max_drawdown`, and an `account.cash`), each number multiplied where its
//!   scale changed;
//! - every stored mount's cost params in the old spellings (step 2b, section C): `commission` with
//!   `commission_unit = U` becomes `commission = { U = X }` (no unit: `{ percent = X }`),
//!   `slippage` with `slippage_unit = "percent"` becomes `slippage = { percent = X }`, and with
//!   `slippage_unit = "ticks"` and `slippage_tick = T` becomes `slippage = { tick_size = T, ticks = X }`
//!   (keys in their sorted order, as `vike_model::params::Params` writes a table). These are the forms
//!   step 2b's grammar reads (`vike_fills::costs::costs_of` on that branch); this build's own grammar
//!   still reads the old ones, so the table is written against those exact forms.
//!
//! # Why a verb
//!
//! A build that knows only the new names REFUSES an old one: a `policy` row at every load (its
//! `vike_config::PolicyPatch` tombstone), a run part's old key at the daemon's start
//! (`vike_config::ProfileRun::from_toml_str`), an old cost spelling when a mount's strategy is built. So a
//! box must have its rows moved before it starts that build, or it does not start; it never starts on
//! the old numbers under a name nothing reads. The owner runs this on each box before that deploy.
//!
//! # The rules
//!
//! - **A dry run by default**: it prints every row it would move, the old key and value and the new
//!   ones, and writes nothing. `--yes` writes.
//! - **Through the one writer, never SQL.** A `policy` row is removed under its old name and written
//!   under its new one by `vike_config::unset_setting_row` and `vike_config::write_setting_row`
//!   (`crate::cmd::settings_write`, which journals both); every old row goes out before any new one
//!   goes in, because the writer refuses a write to a store that does not load, and a store holding
//!   an old row does not. A profile body is stored again with its rows moved by
//!   `vike_secrets::profile_store::update_profile`, the body read under the write's own lock (as
//!   `config rename-symbol` stores a mount), and each moved row is journalled. The credential rows
//!   and `keys.db` are neither read nor written.
//! - **Refused before anything is written** (`crate::refusals::RefusalCliRenameKeys`): a row stored
//!   under BOTH names, a number that is not a plain decimal where the scale changes, a mount's cost
//!   whose meaning depends on its strategy file (a unit or a tick with no amount, a bare `slippage`, an
//!   unknown unit), and a store or run part that would still not load once moved (the loader's own
//!   words). A failure part-way through the `policy` rows prints the `config set` line of every row not
//!   yet written back.
//! - **The number moves in its TEXT** (`vike_model::ProfileKeyRename::new_value`): `0.07` becomes
//!   exactly `7`, so the new key, divided back by 100 at its reader, is the very double the old one
//!   was; an unscaled row and a cost amount keep their text as it is.
//! - **Idempotent**: a store with no old row answers `nothing to rename` and exits 0.
//! - Not on the MCP surface, as no `config` writer is.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use vike_change_journal::{Change, ChangeActor, ChangeOutcome};
use vike_secrets::profile_store::{
    ProfileOperatorWrite, ProfileRecord, read_profiles, update_profile,
};
use vike_secrets::{SettingRow, StoredSettings};

use crate::cmd::settings_write;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliRenameKeys;

/// The program name this verb is read and reported under.
const BIN: &str = "vike-trader config rename-keys";

/// `config rename-keys`'s arguments, as `clap` reads them.
#[derive(clap::Args, Debug)]
#[command(
    about = "Move every stored row still under an old trading name to its new name (dry run unless --yes)",
    long_about = "Move every stored row the trading names renamed (2026-12-17) to its new name: the \
                  five policy rows\n(policy.max_notional_per_order -> policy.order_value_max, …), \
                  every stored profile body's run-part\nrows (risk.*, guards.max_drawdown), the \
                  number multiplied where its scale changed (risk.equity_reserve_percent\nand \
                  guards.drawdown_percent_max are percents: × 100), and every mount's cost params \
                  (commission\n+ commission_unit -> commission = { unit = X }, slippage + slippage_unit \
                  [+ slippage_tick] ->\nslippage = { … }). Without --yes it prints what it would move \
                  and writes nothing. A build\nthat reads the new names refuses an old row, so run it \
                  before that build starts."
)]
pub(crate) struct RenameKeysCommand {
    #[arg(long, help = "write the renames (without it: a dry run that writes nothing)")]
    yes: bool,
}

/// Where a moved row is stored.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    /// A `policy` row of the `setting` table.
    Policy,
    /// A `profile_setting` row of the stored profile body of this name.
    Profile(String),
    /// A `[strategy.params]` row of this profile's mount of this ordinal.
    Mount(String, i64),
}

impl Place {
    /// The stored body this row is in, `None` for a `policy` row.
    fn body(&self) -> Option<&str> {
        match self {
            Place::Policy => None,
            Place::Profile(name) | Place::Mount(name, _) => Some(name.as_str()),
        }
    }
}

/// One move: where it is, the stored rows it replaces (key and value, the first the row whose new
/// name it takes), and the one row that replaces them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Move {
    place: Place,
    old: Vec<(String, String)>,
    new: String,
    new_value: String,
    /// What the report adds to the line (a scale change, a cost's new form).
    note: &'static str,
}

impl Move {
    /// The key and value of the row whose new name this move takes.
    fn first(&self) -> (&str, &str) {
        (self.old[0].0.as_str(), self.old[0].1.as_str())
    }

    /// The row as the report prints it.
    fn line(&self) -> String {
        let at = match &self.place {
            Place::Policy => String::new(),
            Place::Profile(name) => format!("profile `{name}`: "),
            Place::Mount(name, ord) => format!("profile `{name}` mount {ord}: "),
        };
        let old: Vec<String> = self.old.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        format!("  {at}{}  ->  {} = {}{}", old.join(", "), self.new, self.new_value, self.note)
    }
}

/// Read `config rename-keys`'s argv tail through the plane's own parser.
#[cfg(test)]
fn parse(argv: impl Iterator<Item = String>) -> Result<RenameKeysCommand, crate::cmd::args::Stop> {
    use super::Sub;
    match super::parse(std::iter::once("rename-keys".to_string()).chain(argv))? {
        Sub::RenameKeys(cmd) => Ok(cmd),
        other => unreachable!("`rename-keys` parsed as {other:?}"),
    }
}

/// Entry point: the plan, then (with `--yes`) the writes, then the report.
pub(crate) fn run(cmd: RenameKeysCommand, ctx: settings_write::Context<'_>) -> ExitCode {
    match execute(cmd.yes, &ctx) {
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

fn execute(yes: bool, ctx: &settings_write::Context<'_>) -> CommandResult<String> {
    let dir = ctx
        .settings_dir
        .ok_or_else(|| CliError::failed(RefusalCliRenameKeys::NoSettingsDir.rendered()))?;
    let unreadable =
        |error: String| CliError::failed(RefusalCliRenameKeys::Unreadable { error }.rendered());
    let settings =
        match vike_secrets::read_settings_in(dir).map_err(|e| unreadable(e.to_string()))? {
            vike_secrets::SettingsSource::Rows { rows, .. } => rows,
            vike_secrets::SettingsSource::NoDatabase { .. }
            | vike_secrets::SettingsSource::TablesAbsent { .. } => {
                return Ok("nothing to rename: this box holds no settings rows.".to_string());
            }
        };
    let db = vike_secrets::db_path_in(dir);
    let profiles = read_profiles(&db).map_err(|e| unreadable(e.to_string()))?;
    let refused = |r: RefusalCliRenameKeys| CliError::usage(r.rendered());
    let moves = plan(&settings.settings, profiles.all()).map_err(refused)?;
    if moves.is_empty() {
        return Ok("nothing to rename: no stored row carries a retired name.".to_string());
    }
    preflight(&settings, profiles.all(), &moves).map_err(refused)?;
    let lines: Vec<String> = moves.iter().map(Move::line).collect();
    if !yes {
        return Ok(format!(
            "would rename {} row(s) — NOTHING WAS WRITTEN (a dry run; --yes writes):\n{}",
            moves.len(),
            lines.join("\n")
        ));
    }
    write_policy(ctx, &moves)?;
    write_profiles(ctx, &db, &moves)?;
    Ok(format!(
        "renamed {} row(s):\n{}\nA running daemon keeps the values it started with; the renamed rows \
         bind at its next start (of a build that reads the new names).",
        moves.len(),
        lines.join("\n")
    ))
}

/// **Every move**, `policy` rows first, then each profile body's rows and its mounts' cost params, in
/// key order; or why none may be made.
fn plan(
    settings: &[SettingRow],
    profiles: &[ProfileRecord],
) -> Result<Vec<Move>, RefusalCliRenameKeys> {
    let mut moves = Vec::new();
    let policy_row = |key: &str| settings.iter().find(|r| r.section == "policy" && r.key == key);
    for (old, new) in vike_config::POLICY_KEY_RENAMES {
        let Some(held) = policy_row(old) else { continue };
        if policy_row(new).is_some() {
            return Err(RefusalCliRenameKeys::PolicyBothNames {
                old: old.to_string(),
                new: new.to_string(),
            });
        }
        moves.push(Move {
            place: Place::Policy,
            old: vec![(format!("policy.{old}"), held.value.clone())],
            new: format!("policy.{new}"),
            new_value: held.value.clone(),
            note: "",
        });
    }
    for body in profiles {
        let name = &body.row.name;
        for (key, value) in &body.settings {
            let Some(rename) = vike_model::ProfileKeyRename::of(key) else { continue };
            if body.settings.contains_key(rename.new) {
                return Err(RefusalCliRenameKeys::ProfileBothNames {
                    profile: name.clone(),
                    old: key.clone(),
                    new: rename.new.to_string(),
                });
            }
            let (new_value, note) = match rename.times_pow10 {
                0 => (Some(value.clone()), ""),
                2 => (rename.new_value(value), "  (× 100: a percent now)"),
                _ => (rename.new_value(value), "  (× 1000: milliseconds now)"),
            };
            let new_value = new_value.ok_or_else(|| RefusalCliRenameKeys::NotPlainDecimal {
                profile: name.clone(),
                key: key.clone(),
                value: value.clone(),
                new: rename.new.to_string(),
            })?;
            moves.push(Move {
                place: Place::Profile(name.clone()),
                old: vec![(key.clone(), value.clone())],
                new: rename.new.to_string(),
                new_value,
                note,
            });
        }
        let mut by_mount: BTreeMap<i64, BTreeMap<&str, &str>> = BTreeMap::new();
        for ((ord, key), value) in &body.params {
            by_mount.entry(*ord).or_default().insert(key.as_str(), value.as_str());
        }
        for (ord, params) in by_mount {
            moves.extend(cost_moves(name, ord, &params)?);
        }
    }
    Ok(moves)
}

/// The commission units the one-table form takes, as the old `commission_unit` words spell them.
const COMMISSION_UNITS: [&str; 4] = ["percent", "per_order", "per_contract", "probability_scaled"];

/// **One mount's cost params moved to the one-table form**, or why they cannot be (their meaning
/// depends on the strategy file's own costs, which only a build of it knows). A cost already written
/// as a table, and a mount with none, move nothing.
fn cost_moves(
    profile: &str,
    ord: i64,
    params: &BTreeMap<&str, &str>,
) -> Result<Vec<Move>, RefusalCliRenameKeys> {
    let row = |k: &str| params.get(k).map(|v| (k.to_string(), (*v).to_string()));
    let word = |k: &str| params.get(k).map(|v| v.trim().trim_matches('"'));
    let table = |v: &str| v.trim_start().starts_with('{');
    let cannot = |rows: &[&str]| {
        let held: Vec<String> =
            rows.iter().filter_map(|k| params.get(k).map(|v| format!("`{k} = {v}`"))).collect();
        RefusalCliRenameKeys::CostsNotMovable {
            profile: profile.to_string(),
            ord,
            rows: held.join(" and "),
        }
    };
    let place = Place::Mount(profile.to_string(), ord);
    let note = "  (one table: the cost's kind and amount)";
    let mut moves = Vec::new();

    match (params.get("commission").copied(), word("commission_unit")) {
        (None, None) => {}
        (Some(x), None) if table(x) => {}
        (Some(x), unit) if !table(x) => {
            let unit = unit.unwrap_or("percent");
            if !COMMISSION_UNITS.contains(&unit) {
                return Err(cannot(&["commission", "commission_unit"]));
            }
            let old: Vec<(String, String)> =
                ["commission", "commission_unit"].iter().filter_map(|k| row(k)).collect();
            moves.push(Move {
                place: place.clone(),
                old,
                new: "commission".to_string(),
                new_value: format!("{{ {unit} = {} }}", x.trim()),
                note,
            });
        }
        _ => return Err(cannot(&["commission", "commission_unit"])),
    }

    let slippage = params.get("slippage").copied();
    match (slippage, word("slippage_unit"), params.get("slippage_tick").copied()) {
        (None, None, None) => {}
        (Some(x), None, None) if table(x) => {}
        (Some(x), Some("percent"), None) if !table(x) => moves.push(Move {
            place: place.clone(),
            old: ["slippage", "slippage_unit"].iter().filter_map(|k| row(k)).collect(),
            new: "slippage".to_string(),
            new_value: format!("{{ percent = {} }}", x.trim()),
            note,
        }),
        (Some(x), Some("ticks"), Some(tick)) if !table(x) => moves.push(Move {
            place,
            old: ["slippage", "slippage_unit", "slippage_tick"]
                .iter()
                .filter_map(|k| row(k))
                .collect(),
            new: "slippage".to_string(),
            new_value: format!("{{ tick_size = {}, ticks = {} }}", tick.trim(), x.trim()),
            note,
        }),
        _ => return Err(cannot(&["slippage", "slippage_unit", "slippage_tick"])),
    }
    Ok(moves)
}

/// `settings` with every `policy` move applied, as the writes will leave the `setting` table.
fn renamed_settings(settings: &StoredSettings, moves: &[Move]) -> StoredSettings {
    let mut out = settings.clone();
    for m in moves.iter().filter(|m| m.place == Place::Policy) {
        let (old, new) = (&m.first().0["policy.".len()..], &m.new["policy.".len()..]);
        if let Some(row) = out.settings.iter_mut().find(|r| r.section == "policy" && r.key == old) {
            row.key = new.to_string();
        }
    }
    out.settings.sort();
    out
}

/// `body` with every move of its own applied, or the key of a row that no longer holds what the
/// plan read (a body re-read under the write's lock that changed since).
fn moved_body(mut body: ProfileRecord, moves: &[&Move]) -> Result<ProfileRecord, String> {
    for m in moves {
        match &m.place {
            Place::Profile(_) => {
                let (key, value) = m.first();
                if body.settings.get(key).map(String::as_str) != Some(value)
                    || body.settings.contains_key(&m.new)
                {
                    return Err(key.to_string());
                }
                body.settings.remove(key);
                body.settings.insert(m.new.clone(), m.new_value.clone());
            }
            Place::Mount(_, ord) => {
                for (key, value) in &m.old {
                    if body.params.get(&(*ord, key.clone())) != Some(value) {
                        // The row's name, which the refusal (`BodyChanged`) carries as its `key`.
                        let row = format!("mount {ord}'s {key}");
                        return Err(row);
                    }
                    body.params.remove(&(*ord, key.clone()));
                }
                body.params.insert((*ord, m.new.clone()), m.new_value.clone());
            }
            Place::Policy => {}
        }
    }
    Ok(body)
}

/// The moves of each stored body, by its name.
fn by_body(moves: &[Move]) -> BTreeMap<&str, Vec<&Move>> {
    let mut out: BTreeMap<&str, Vec<&Move>> = BTreeMap::new();
    for m in moves {
        if let Some(name) = m.place.body() {
            out.entry(name).or_default().push(m);
        }
    }
    out
}

/// **What the store and each body would be once moved must LOAD**, before a row is touched: the
/// settings rows as the loader folds them (`vike_config::apply_rows`, the half of the boot's resolve
/// that reads a store, under the seal the writes will leave behind; the boot itself stays
/// `vike-boot`'s), and each body's run part through the daemon's own materialiser. Otherwise the
/// removals would leave a store no write may reach, and a ceiling would be gone. A mount's moved cost
/// is judged by the strategy build of the release that reads it, not here.
fn preflight(
    settings: &StoredSettings,
    profiles: &[ProfileRecord],
    moves: &[Move],
) -> Result<(), RefusalCliRenameKeys> {
    if moves.iter().any(|m| m.place == Place::Policy) {
        let candidate = renamed_settings(settings, moves);
        let seal = vike_config::write::synthetic_seal(&candidate);
        let mut probe = vike_config::Settings::default();
        vike_config::apply_rows(&mut probe, &candidate, Some(&seal));
        if let Some(why) = probe.seal_refusal.or(probe.store_refusal) {
            return Err(RefusalCliRenameKeys::StoreWouldNotLoad { why });
        }
    }
    let bodies = by_body(moves);
    for body in profiles {
        let Some(own) = bodies.get(body.row.name.as_str()) else { continue };
        if !own.iter().any(|m| matches!(m.place, Place::Profile(_))) {
            continue;
        }
        let moved = moved_body(body.clone(), own).map_err(|key| {
            RefusalCliRenameKeys::BodyChanged { profile: body.row.name.clone(), key }
        })?;
        if let Err(why) = vike_config::rows_to_run_profile(&moved) {
            return Err(RefusalCliRenameKeys::BodyWouldNotLoad {
                profile: body.row.name.clone(),
                why,
            });
        }
    }
    Ok(())
}

/// The `policy` moves: every old row out, then every new one in (the module doc says why in that
/// order). A failure after the first removal names the `config set` line of every row not yet written.
fn write_policy(ctx: &settings_write::Context<'_>, moves: &[Move]) -> CommandResult<()> {
    let policy: Vec<&Move> = moves.iter().filter(|m| m.place == Place::Policy).collect();
    let owed = |from: usize| -> String {
        policy[from..]
            .iter()
            .map(|m| format!("\n    vike-trader config set {} {}", m.new, m.new_value))
            .collect()
    };
    for (i, m) in policy.iter().enumerate() {
        settings_write::unset_setting_journalled(ctx, m.first().0).map_err(|e| {
            if i == 0 {
                e
            } else {
                let owed = owed(0);
                CliError::failed(
                    RefusalCliRenameKeys::PolicyPartWay { error: e.message, owed }.rendered(),
                )
            }
        })?;
    }
    for (i, m) in policy.iter().enumerate() {
        settings_write::set_setting_journalled(ctx, &m.new, &m.new_value).map_err(|e| {
            let owed = owed(i);
            CliError::failed(
                RefusalCliRenameKeys::PolicyPartWay { error: e.message, owed }.rendered(),
            )
        })?;
    }
    Ok(())
}

/// The profile moves: each body stored again with its rows moved, the body re-read under the write's
/// own lock (a body that changed since the plan is refused, nothing written to it), and each moved row
/// journalled.
fn write_profiles(
    ctx: &settings_write::Context<'_>,
    db: &Path,
    moves: &[Move],
) -> CommandResult<()> {
    for (name, rows) in by_body(moves) {
        let written = update_profile(
            db,
            name,
            &ProfileOperatorWrite::claim(BIN),
            ctx.now_ms / 1000,
            vike_model::AssetClass::SQL_WORDS,
            |held| {
                let changed = |key: String| {
                    RefusalCliRenameKeys::BodyChanged { profile: name.to_string(), key }.rendered()
                };
                let body = held.ok_or_else(|| changed("(the whole body)".to_string()))?;
                moved_body(body, &rows).map(Some).map_err(changed)
            },
        );
        let outcome = match &written {
            Ok(_) => ChangeOutcome::AppliedPendingRestart,
            Err(_) => ChangeOutcome::Refused,
        };
        let reason = written.as_ref().err().map(ToString::to_string);
        for m in &rows {
            let key = match &m.place {
                Place::Mount(_, ord) => format!("profile.{name}.mount.{ord}.{}", m.new),
                _ => format!("profile.{name}.{}", m.new),
            };
            let (old, value) = m.first();
            let renamed = format!("renamed from {old}");
            let change = Change::set_setting(
                outcome,
                ChangeActor::cli("vike-trader"),
                "profile",
                &key,
                Some(value),
                &m.new_value,
            )
            .with_reason(Some(reason.as_deref().unwrap_or(&renamed)));
            settings_write::record_change(ctx, &key, "renamed", outcome, &change);
        }
        written.map_err(|e| CliError::failed(e.to_string()))?;
    }
    Ok(())
}

#[path = "tests/rename_keys.rs"]
#[cfg(test)]
mod config_rename_keys_tests;
