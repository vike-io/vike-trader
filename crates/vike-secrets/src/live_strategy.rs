//! **Which mounts TRADE a strategy file LIVE**: the facts the one save guard judges (the owner's ruling of
//! 2026-12-10: writing a file a live mount trades needs an explicit confirmation;
//! `vike_backtesthub_client::strategy_save`'s `live_save_verdict` is the verdict).
//!
//! A file is traded live when the box's live switch (`flags.tradehub_live`, a `setting` row: decision 0111 gives
//! the flag no other source) is on and a mount names it: a mount of the ACTIVE daemon profile (the rows the
//! trading daemon mounts from at every start) or a RUNTIME mount the daemon re-mounts at every start (its topology,
//! `<settings>/state/strategy-state/mounts/runtime_mounts.json`, `vike_tradehub_core::mount_topology`'s file; read here as JSON
//! for the one field a guard needs, `spec.file`, because this crate cannot name that one).
//!
//! Read only, at the moment a writer asks; nothing is created. A store or a topology that EXISTS and cannot be read
//! is an `Err` in words, never "nothing trades it": the guard then refuses (a save cannot be judged safe).

use std::path::{Path, PathBuf};

use crate::db::StoreError;
use crate::profile_store::{ProfileKind, read_profiles};
use crate::store_locator::db_path_in;

/// The mounts that trade the file at `saved` (the path a writer is about to write) LIVE on the box whose settings
/// directory is `settings_dir`, each in words (the daemon profile, its venue, symbol and interval); empty when the live
/// switch is off, when no store exists or when no mount names it.
///
/// ⚠ **Compared as REAL files**: a mount names a file of the OWNER's folder alone
/// (`vike_paths::state_path::strategies_dir_beside`, as the tradehub resolves it), so a research-cloud user's own
/// `users/<id>/strategies/<name>` is not the owner's `<name>`, while the owner's file spelled through a link, a `.`
/// or another case the filesystem folds still is ([`real_path`]).
///
/// # Errors
/// A settings store, a profile table or a runtime-mounts file that exists and cannot be read, in words.
pub fn live_mounts_trading(settings_dir: &Path, saved: &Path) -> Result<Vec<String>, String> {
    if !live_switch_on(settings_dir)? {
        return Ok(Vec::new());
    }
    // No project beside the settings: its tradehub reads no strategy file at all.
    let Some(folder) = vike_paths::state_path::strategies_dir_beside(Some(settings_dir)) else {
        return Ok(Vec::new());
    };
    let saved = real_path(saved);
    let same = |named: &str| real_path(&folder.join(named)) == saved;
    let mut mounts = Vec::new();
    let profiles = read_profiles(&db_path_in(settings_dir)).map_err(|e| e.to_string())?;
    if let Some(daemon) = profiles.active(ProfileKind::Daemon) {
        for mount in &daemon.mounts {
            if mount.strategy_file.as_deref().is_some_and(same) {
                mounts.push(format!(
                    "the daemon profile `{}`'s mount {} {} {}",
                    daemon.row.name,
                    mount.venue,
                    mount.symbol.as_deref().unwrap_or("?"),
                    mount.interval.as_deref().unwrap_or("1m")
                ));
            }
        }
    }
    for (venue, symbol, named) in runtime_mounts(settings_dir)? {
        if same(&named) {
            mounts.push(format!("the runtime mount {venue} {symbol}"));
        }
    }
    Ok(mounts)
}

/// `path` as the filesystem names it: its longest existing ancestor's real path (links followed, case as stored), then
/// the rest as spelled. Two spellings of one file, existing or about to be written, compare equal.
fn real_path(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|at| Some(at.canonicalize().ok()?.join(path.strip_prefix(at).ok()?)))
        .unwrap_or_else(|| path.to_path_buf())
}

/// Whether the `flags.tradehub_live` row says `true`. No store, or no row: off, the flag's default. A row that is
/// not a JSON boolean counts as ON: a value nobody can read is never taken for "no live mount".
fn live_switch_on(settings_dir: &Path) -> Result<bool, String> {
    let source = crate::read_settings_in(settings_dir).map_err(|e| e.to_string())?;
    let Some(rows) = source.rows() else { return Ok(false) };
    Ok(rows
        .settings
        .iter()
        .find(|row| row.section == "flags" && row.key == "tradehub_live")
        .is_some_and(|row| row.value.trim() != "false"))
}

/// Every recorded runtime mount as `(venue, symbol, file)`; a mount naming no file is skipped. An absent file is
/// none.
fn runtime_mounts(settings_dir: &Path) -> Result<Vec<(String, String, String)>, String> {
    use vike_paths::state_path::{
        RUNTIME_MOUNTS_FILE, RUNTIME_MOUNTS_SUBDIR, STATE_SUBDIR, STRATEGY_STATE_SUBDIR,
    };
    let folder = settings_dir.join(STATE_SUBDIR).join(STRATEGY_STATE_SUBDIR);
    let path = folder.join(RUNTIME_MOUNTS_SUBDIR).join(RUNTIME_MOUNTS_FILE);
    // shortcut: a record no tradehub of this build has moved yet is read where it was (unreadable behind the
    // backtesthub's fence, so its save is refused until the move); drop once every box has booted this build.
    let path = if path.exists() { path } else { folder.join(RUNTIME_MOUNTS_FILE) };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(StoreError::io(&path, e).to_string()),
    };
    let records: Vec<serde_json::Value> = serde_json::from_str(&text).map_err(|e| {
        StoreError::io(&path, std::io::Error::new(std::io::ErrorKind::InvalidData, e)).to_string()
    })?;
    let field = |spec: &serde_json::Value, name: &str| {
        spec.get(name).and_then(serde_json::Value::as_str).unwrap_or_default().to_string()
    };
    Ok(records
        .iter()
        .filter_map(|record| {
            let spec = record.get("spec")?;
            let file = spec.get("file")?.as_str()?.to_string();
            Some((field(spec, "venue"), field(spec, "symbol"), file))
        })
        .collect())
}

/// **Test support, never a door**: make `settings_dir` a box whose live switch is on and whose ACTIVE daemon profile
/// `p` mounts `file` on bybit `BTCUSDT` (the store created when absent), so a writer's guard meets a live file.
///
/// # Errors
/// The store's refusal, in words (a test's fixture expects none).
#[cfg(feature = "test-support")]
pub fn plant_live_mount_for_test(settings_dir: &Path, file: &str) -> Result<(), String> {
    let switch = crate::SettingRow {
        section: "flags".to_string(),
        key: "tradehub_live".to_string(),
        value: "true".to_string(),
    };
    let rows = crate::StoredSettings { settings: vec![switch], ..Default::default() };
    crate::plant_settings_rows(settings_dir, &rows).map_err(|e| e.to_string())?;
    crate::profile_store::plant_daemon_mount_for_test(settings_dir, file)
}

#[path = "live_strategy_tests.rs"]
#[cfg(test)]
mod live_strategy_tests;
