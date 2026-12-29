//! Strategy-state persistence sidecar (portfolio-observer PR-4, task 2): an atomic sidecar write/read
//! pair, keyed by the mount's id (`vike_model::mount_id_with`). It lived in vike-core until 2026-12-24 and
//! moved here because it is file I/O the order core only calls: the 4 `tracing` targets keep their
//! `vike_core::strategy_state` literal, so no log filter moved. The runtime (`vike_core::assemble_core`) uses
//! `vike_model::mount_id_with`/[`read_state`] to LOAD a strategy's durable state (`Strategy::load_state`) when it
//! is mounted, and the state timer and `vike_core::CoreThread::run`'s teardown use [`state_path`] and
//! [`write_state_atomic`] to SAVE it (`Strategy::save_state`) — all gated behind the opt-in
//! `CoreConfig::state_dir` (`None` by default: nothing in this module is ever called). Since decision
//! 0296's ABI 15 the state sidecar is msgpack with field names (`<mount_id>.msgpack`); an OLD JSON one
//! (`<mount_id>.json`, [`sidecar_path`]) is still read, never written. [`write_json_atomic`] and
//! [`read_json`] stay for the JSON sidecars of the mount topology.
//!
//! [`write_json_atomic`] serializes and creates the parent directory; the write itself is
//! `vike_utility::atomic_file`'s `write_atomic`, the workspace's one atomic-replace policy
//! (temp file beside the target, fsync, rename, directory fsync; the target is never removed first).
//!
//! # A sidecar that exists and cannot be read
//!
//! Only "not found" is no saved state (`vike_utility::atomic_file::read_if_present`). A sidecar that
//! exists and cannot be read, or holds no state ([`vike_model::StrategyState::check`]), is an ERROR
//! naming it, and it is SET ASIDE beside itself (`vike_utility::unreadable_file::set_aside`): the
//! strategy starts with NO saved state and the line says so, and its next save starts a new file
//! instead of replacing the only copy of what it knew. One that cannot be set aside is held against
//! every write until the process restarts (`UNREAD_THIS_RUN`): its saves are refused, which the
//! save sites already log.
//!
//! Per-mount budget keys are the SANITIZED mount id (non-alphanumerics become underscores), so build
//! keys through the helper rather than by hand or the lookup silently misses —
//! `crates/vike-model/src/mount_id.rs`'s `mount_id_with`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// **The state files this PROCESS could not read and must not write again before it restarts**:
/// [`write_json_atomic`] and [`write_state_atomic`] refuse each. A strategy-state sidecar enters when
/// it could not be set aside (it still holds the bytes nobody could read), the topology file after
/// any failed read (`vike_tradehub_core::mount_topology`'s module doc says why). One process runs one core, so
/// this is "the run".
static UNREAD_THIS_RUN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Hold `path` against every write until the process restarts ([`UNREAD_THIS_RUN`]).
pub fn hold_unread(path: &Path) {
    vike_utility::mutex::lock(&UNREAD_THIS_RUN).insert(path.to_path_buf());
}

/// `Err` naming `path` when this run could not read it ([`hold_unread`]): nothing writes it.
pub fn refuse_unread(path: &Path) -> std::io::Result<()> {
    if vike_utility::mutex::lock(&UNREAD_THIS_RUN).contains(path) {
        return Err(std::io::Error::other(format!(
            "{} is not written: it could not be read in this run, and a write would replace what it \
             holds (restart once it reads, or move it away)",
            path.display()
        )));
    }
    Ok(())
}

/// The OLD (JSON) state sidecar of `mount_id` under `state_dir`: `<state_dir>/<mount_id>.json`. Read only, a
/// state saved before states were msgpack ([`read_state`]); a save writes [`state_path`].
pub fn sidecar_path(state_dir: &Path, mount_id: &str) -> PathBuf {
    state_dir.join(format!("{mount_id}.json"))
}

/// Durably write `value` to `path` as pretty JSON, creating `path`'s parent directory first if it
/// does not exist yet. The replace is `vike_utility::atomic_file::write_atomic` (module doc); a path
/// this run could not read is refused (`refuse_unread`).
pub fn write_json_atomic(path: &Path, value: &serde_json::Value) -> std::io::Result<()> {
    refuse_unread(path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    vike_utility::atomic_file::write_atomic(path, &bytes)
}

/// Read + parse the JSON sidecar at `path`: `None` when there is none. One that exists and cannot be
/// read or parsed is `None` too, never a load-time crash, and never a quiet one: ERROR, set aside
/// (`set_aside_unread`).
pub fn read_json(path: &Path) -> Option<serde_json::Value> {
    match vike_utility::atomic_file::read_if_present(path) {
        Ok(None) => None,
        Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
            Ok(value) => Some(value),
            Err(e) => set_aside_unread(path, &e),
        },
        Err(e) => set_aside_unread(path, &e),
    }
}

/// The sidecar at `path` exists and could not be read (`why`): an ERROR naming it, then set aside so
/// a save never replaces it, or, when it cannot be, held against every write of this run
/// ([`hold_unread`]). Always `None`: the strategy starts with no saved state, as the line says.
fn set_aside_unread<T>(path: &Path, why: &dyn std::fmt::Display) -> Option<T> {
    match vike_utility::unreadable_file::set_aside(path) {
        Ok(aside) => tracing::error!(
            target: "vike_core::strategy_state",
            path = %path.display(),
            set_aside = %aside.display(),
            error = %why,
            "a saved strategy state exists and cannot be read: it is set aside, and the strategy \
             starts with NO saved state"
        ),
        Err(e) => {
            hold_unread(path);
            tracing::error!(
                target: "vike_core::strategy_state",
                path = %path.display(),
                error = %why,
                set_aside_error = %e,
                "a saved strategy state exists and cannot be read, nor set aside: the strategy \
                 starts with NO saved state, and nothing writes the file until a restart"
            );
        }
    }
    None
}

/// The STATE sidecar of `mount_id` under `state_dir`: `<state_dir>/<mount_id>.msgpack`, the strategy's
/// state as its own bytes (`vike_model::StrategyState`, msgpack with field names: decision 0296's ABI 15,
/// the owner's "2 (б)" of 2026-11-19). Its JSON predecessor ([`sidecar_path`]) is still READ
/// ([`read_state`]), never written: a new format reads the old one, and nothing is migrated.
pub fn state_path(state_dir: &Path, mount_id: &str) -> PathBuf {
    state_dir.join(format!("{mount_id}.msgpack"))
}

/// Durably write `state`'s bytes to `path`, creating its parent directory first, through the same
/// atomic replace (and the same refusal) as [`write_json_atomic`].
pub fn write_state_atomic(path: &Path, state: &vike_model::StrategyState) -> std::io::Result<()> {
    refuse_unread(path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    vike_utility::atomic_file::write_atomic(path, state.bytes())
}

/// The state saved for `mount_id` under `state_dir`: its msgpack sidecar ([`state_path`]), else, only when
/// that file does not exist, the OLD JSON one ([`sidecar_path`], a state saved before msgpack), read into its
/// msgpack encoding. `None` when neither exists. A sidecar that exists and cannot be read, or holds no
/// state, is `None` as well, and never a quiet one: it is set aside with an ERROR (the module doc), and
/// the OLD JSON one beside it with it.
pub fn read_state(state_dir: &Path, mount_id: &str) -> Option<vike_model::StrategyState> {
    let path = state_path(state_dir, mount_id);
    let why = match vike_utility::atomic_file::read_if_present(&path) {
        Ok(Some(bytes)) => match vike_model::StrategyState::check(&bytes) {
            Ok(()) => return Some(vike_model::StrategyState::from_bytes(bytes)),
            Err(e) => e,
        },
        // Only a MISSING msgpack sidecar falls back to the older JSON.
        Ok(None) => {
            return read_json(&sidecar_path(state_dir, mount_id))
                .map(|old| vike_model::StrategyState::from_json_value(&old));
        }
        Err(e) => e.to_string(),
    };
    // The older JSON is what this file superseded: aside with it, so no later read loads that older
    // state in place of the one nobody could read.
    let older = sidecar_path(state_dir, mount_id);
    if let Err(e) = vike_utility::unreadable_file::set_aside(&older)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::error!(
            target: "vike_core::strategy_state",
            path = %older.display(),
            error = %e,
            "the older JSON state beside a saved state that cannot be read could not be set aside: \
             a later start may load that older state"
        );
    }
    set_aside_unread(&path, &why)
}

/// Report that mount `mount_id`'s strategy REFUSED the saved state it was handed (`Strategy::load_state`'s
/// `Err`, sdk-7), in its words: it runs from the state it was built with, as it did before a refusal could
/// be said. What a refusal does beyond the report is the host's later word (W2); the sidecar is kept.
pub fn warn_state_refused(mount_id: &str, refusal: &vike_model::StrategyStateRefusal) {
    tracing::warn!(
        target: "vike_core::strategy_state",
        mount_id = %mount_id,
        reason = %refusal,
        "strategy refused its saved state — starting fresh"
    );
}

#[cfg(test)]
#[path = "strategy_state_tests.rs"]
mod strategy_state_tests;
