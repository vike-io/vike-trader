//! The doors' one read of a store: the ACTIVE daemon row's run part, out of the settings directory the door
//! names, so every door renders the same document the daemon parsed. [`crate::plan`] reads no store; a door
//! calls [`active_run_profile`] and hands the answer in as `Options::run_profile`.

use std::path::Path;

use super::SupportProfileRunRow;

/// **The run profile in force: the RUN part of the ACTIVE daemon row of the settings database in
/// `settings_dir`** (decision 0297), read read-only — the same rows the daemon loads at boot, rendered by the
/// same renderer (`vike_secrets::profile_store::render_run_toml`), so the bundle pins exactly what the daemon
/// parsed.
///
/// `None` when there is no database, no active daemon row or no run part in it (nothing to capture). A database
/// that EXISTS and cannot be read is `Some(Err(..))`, recorded in the manifest rather than read as "no run
/// profile" — the distinction every store reader in this workspace keeps.
pub fn active_run_profile(settings_dir: &Path) -> Option<Result<SupportProfileRunRow, String>> {
    let db = vike_secrets::db_path_in(settings_dir);
    let profiles = match vike_secrets::profile_store::read_profiles(&db) {
        Ok(p) => p,
        Err(e) => {
            return Some(Err(format!(
                "the settings database at {} exists and could not be read: {e}",
                db.display()
            )));
        }
    };
    let stored = profiles
        .active(vike_secrets::profile_store::ProfileKind::Daemon)
        .filter(|p| p.settings.keys().any(|path| vike_secrets::profile_store::is_run_part(path)))?;
    Some(Ok(SupportProfileRunRow {
        name: stored.row.name.clone(),
        toml: vike_secrets::profile_store::render_run_toml(stored),
    }))
}
