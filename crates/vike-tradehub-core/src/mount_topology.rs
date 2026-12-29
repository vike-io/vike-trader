//! RUNTIME mount TOPOLOGY as daemon-level STATE (split-plane B5, residual closed): the sidecar
//! that lets a runtime-mounted strategy survive a restart — crash or clean — without the journal
//! ever carrying a topology frame. It left vike-core on 2026-12-28 (block 4's a1): the core still decides WHEN a mount
//! is recorded, on its own thread and in its own order, through its [`vike_core::MountTopologyHook`], which
//! [`MountTopologyFile`] implements over this file; the file, its place and its bytes did not change.
//!
//! # Why this is a SIDECAR and not a journal record (the design seam)
//!
//! B5 deliberately excluded `Command::MountStrategy`/`Command::UnmountStrategy` from the journaled
//! set (the `journaled` match in `vike_core`'s `dispatch`), and that exclusion STANDS. The
//! journal is the replay determinism fence: every journaled record must re-fold bit-identically
//! through the mount-less replay core (`vike_core::replay`'s `replay_from` spawns a core with NO
//! `CoreConfig::strategy_factory` — vike-core sits below the strategy crates and can resolve
//! nothing), so a journaled mount could only ever replay as a REFUSAL note — a divergence, not a
//! restore, and a fence over it would gate nothing. Topology is SESSION state, not order state:
//! it belongs beside the strategy-state sidecars ([`vike_journal::strategy_state`]), written through the
//! same atomic-rename JSON shape, under the same directory as `CoreConfig::state_dir`, invisible
//! to `state_hash` and to the replay core. What closes the crash-restore residual is therefore
//! NOT a journal write but a startup replay at the COMPOSITION ROOT — the one place a
//! `strategy_factory` exists: the daemon reads this file after its core spawns and BEFORE feeds
//! arm, and re-sends each record as an ordinary `Command::MountStrategy` through the same command
//! lane a wire mount takes (vike-tradehub's `mount_factory`'s `resurrect_runtime_mounts`),
//! meeting the same refusals.
//!
//! # Lifecycle (who writes, who forgets)
//!
//! - **Mount** (vike-core's runtime mount arm, on SUCCESS only, through `MountTopologyHook::upsert`): [`upsert`] the
//!   record — the spec that mounted, keyed by its derived mount id. Written at command cadence in the arm, on the core's
//!   thread, off the per-event fold, best-effort (a write failure warns and the mount stays live).
//! - **Unmount** (vike-core's unmount, through `MountTopologyHook::remove`): [`remove`] the record — an explicit
//!   unmount is the ONE thing that forgets a runtime mount. A clean shutdown does NOT remove
//!   records, deliberately: a runtime mount survives `systemctl restart` exactly as it survives a
//!   crash, and "the operator said stop the daemon" is not "the operator said unmount".
//! - **Spawn-time (profile) mounts never enter this file**: the profile re-creates them at every
//!   boot; the file records only what the profile cannot re-derive.
//! - **The boot read is the root's**: the live root adds every recorded mount's id to `CoreConfig::profile_mount_ids`
//!   ([`read`]), so a budget latch the journal carries for it is kept for its return; the core reads no record.
//!
//! The file sits in a folder of its own ([`topology_path`]), the one part of the state directory the backtesthub's
//! fence lets it read; the first read moves a record a build before 2026-12-16 left beside the sidecars into it
//! (`adopt_old_record`, the old file never removed but by that rename).
//!
//! An absent file is the ordinary empty state, silently. A file that EXISTS and cannot be read or
//! does not parse reads as empty too — a bad topology must never refuse a boot (the daemon still
//! starts, mount-less) — but never quietly and never to be written over: it is an ERROR naming the
//! file, the file is SET ASIDE beside itself (`vike_utility::unreadable_file::set_aside`), and until
//! the process restarts [`upsert`] and [`remove`] refuse in words instead of rewriting it
//! (`vike_journal::strategy_state`'s `hold_unread`). Every write is a full-list atomic rewrite through
//! [`vike_journal::strategy_state::write_json_atomic`], so a write after a failed read would be a list of
//! the one new mount, erasing every mount the file held; refused, the new mount runs but is not
//! recorded, and the set-aside file keeps the rest for a person to move back.
//!
//! ⚠ Every `tracing` line here keeps the literal target `vike_core::mount_topology` it had in vike-core: subscribers
//! filter on it.
//!
//! Shared-`state_dir` caveat (inherited from the strategy-state sidecars, not new here): nothing
//! locks this file, because the only writer is the single-writer fold thread of ONE core. Two
//! cores pointed at one `state_dir` already share/clobber `<mount_id>.json` sidecars; they would
//! share this file the same way. The journal's `LOCK` interlock is the mechanism that already
//! makes that deployment shape loud.

use std::path::{Path, PathBuf};

use vike_execution::MountSpec;

/// One resurrectable runtime mount: the SPEC-vocabulary payload exactly as the mount command
/// carried it (venue/symbol/interval + `controller_id` + `name`/`rhai`/`params` — resolution is
/// deliberately NOT captured: a record holds what to ASK the factory for, never what the factory
/// answered, so a re-resolve at boot meets today's registry/script and today's refusals), plus
/// the wall-clock time the mount last LANDED on a core (diagnostics only — a resurrected mount
/// re-stamps it).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MountRecord {
    /// The `Command::MountStrategy` payload verbatim.
    pub spec: MountSpec,
    /// Wall-clock ms when this mount last landed (mount time, not resurrect-read time).
    #[serde(default)]
    pub mounted_at_ms: u64,
}

impl MountRecord {
    /// A record for `spec`, stamped with the caller-supplied wall clock in ms.
    ///
    /// ⚠ TIME IS AN INPUT HERE: the core's own clock (`CoreConfig::clock`), which the mount arm hands
    /// `MountTopologyHook::upsert`, so nothing on this path reads one (vike-core is determinism-critical, and
    /// `crates/vike-ops/tests/architecture/clock_pin/ratchet.rs`'s `clock_readers_do_not_grow` refuses an ambient read
    /// in it); a test passes whatever it wants to assert about.
    /// A negative or pre-epoch reading clamps to 0 — the field is human-facing provenance
    /// ("when did this mount land"), never an ordering key.
    pub fn stamped(spec: MountSpec, now_ms: i64) -> Self {
        Self { spec, mounted_at_ms: now_ms.max(0) as u64 }
    }

    /// The record's mount identity — [`vike_model::mount_id_with`] over the spec, i.e.
    /// the SAME id the runtime keys the mount, its state sidecar and its journal provenance by.
    pub fn mount_id(&self) -> String {
        vike_model::mount_id_with(
            self.spec.controller_id.as_deref(),
            self.spec.venue.word(),
            &self.spec.symbol,
            self.spec.interval.word().as_str(),
        )
    }
}

/// The record of one state directory as the core's [`vike_core::MountTopologyHook`]: what a root puts on
/// `CoreConfig::mount_topology` over the directory it hands `CoreConfig::state_dir` (the live node and both paper
/// builders). It holds the path and nothing else: each call reads and rewrites the file ([`upsert`], [`remove`]).
#[derive(Debug, Clone)]
pub struct MountTopologyFile {
    state_dir: PathBuf,
}

impl MountTopologyFile {
    /// The record under `state_dir` ([`topology_path`]). Reads and creates nothing yet.
    pub fn in_state_dir(state_dir: &Path) -> Self {
        Self { state_dir: state_dir.to_path_buf() }
    }
}

impl vike_core::MountTopologyHook for MountTopologyFile {
    fn upsert(&self, spec: &MountSpec, now_ms: i64) -> std::io::Result<()> {
        upsert(&self.state_dir, MountRecord::stamped(spec.clone(), now_ms))
    }

    fn remove(&self, mount_id: &str) -> std::io::Result<()> {
        remove(&self.state_dir, mount_id)
    }
}

/// The topology file path under `state_dir`: `vike_paths::state_path::RUNTIME_MOUNTS_FILE` in its own folder,
/// `vike_paths::state_path::RUNTIME_MOUNTS_SUBDIR`, beside the per-mount `<mount_id>.json` strategy-state sidecars
/// and the order owners, which the backtesthub's fence then does not let it read.
pub fn topology_path(state_dir: &Path) -> PathBuf {
    state_dir
        .join(vike_paths::state_path::RUNTIME_MOUNTS_SUBDIR)
        .join(vike_paths::state_path::RUNTIME_MOUNTS_FILE)
}

/// **The one-time move of a record a build before 2026-12-16 wrote**, `<state_dir>/runtime_mounts.json`, into
/// [`topology_path`]'s folder; answers the path [`load`] reads. Only the old file: renamed into the folder (created
/// first; nothing is at the destination, so the rename also holds on Windows). Both: the folder's wins and the old one
/// is left as it is, said once per process. The old file goes only by that rename, so when it fails the old file is
/// read where it is, and the next write puts its records in the folder.
fn adopt_old_record(state_dir: &Path) -> PathBuf {
    static BOTH_SAID: std::sync::Once = std::sync::Once::new();
    let path = topology_path(state_dir);
    let old = state_dir.join(vike_paths::state_path::RUNTIME_MOUNTS_FILE);
    if !old.exists() {
        return path;
    }
    if path.exists() {
        BOTH_SAID.call_once(|| {
            tracing::warn!(
                target: "vike_core::mount_topology",
                read = %path.display(),
                left = %old.display(),
                "two runtime-mount records: the one in the mounts folder is read, the old one beside it is \
                 left as it is (remove it once the mounts are right)"
            );
        });
        return path;
    }
    let folder = state_dir.join(vike_paths::state_path::RUNTIME_MOUNTS_SUBDIR);
    match std::fs::create_dir_all(&folder).and_then(|()| std::fs::rename(&old, &path)) {
        Ok(()) => tracing::info!(
            target: "vike_core::mount_topology",
            from = %old.display(),
            to = %path.display(),
            "the runtime-mount record moved into its own folder"
        ),
        Err(e) => tracing::warn!(
            target: "vike_core::mount_topology",
            path = %old.display(),
            error = %e,
            "the runtime-mount record could not be moved into its own folder: it is read where it is"
        ),
    }
    // Another thread's load may have moved it first: the folder's record whenever there is one.
    if path.exists() || !old.exists() { path } else { old }
}

/// Read every recorded runtime mount, in mount order. Empty for an absent file (silent) and for one
/// that exists and cannot be read or parsed (an ERROR, the file set aside: the module doc) — never
/// an `Err`, so a bad topology can never refuse a boot.
pub fn read(state_dir: &Path) -> Vec<MountRecord> {
    load(state_dir).unwrap_or_default()
}

/// [`read`]'s body, and what [`upsert`] and [`remove`] stand on: `Err` when the file exists and
/// could not be read or parsed (logged at ERROR and set aside the first time), and from then until
/// the process restarts.
fn load(state_dir: &Path) -> std::io::Result<Vec<MountRecord>> {
    // Held on the path every write goes to, whichever path was read (the old one, when it could not be moved).
    let written = topology_path(state_dir);
    vike_journal::strategy_state::refuse_unread(&written)?;
    let path = adopt_old_record(state_dir);
    let why = match vike_utility::atomic_file::read_if_present(&path) {
        Ok(None) => return Ok(Vec::new()),
        Ok(Some(bytes)) => match serde_json::from_slice::<Vec<MountRecord>>(&bytes) {
            Ok(records) => return Ok(records),
            Err(e) => e.to_string(),
        },
        Err(e) => e.to_string(),
    };
    vike_journal::strategy_state::hold_unread(&written);
    match vike_utility::unreadable_file::set_aside(&path) {
        Ok(aside) => tracing::error!(
            target: "vike_core::mount_topology",
            path = %path.display(),
            set_aside = %aside.display(),
            error = %why,
            "the runtime-mount topology file exists and cannot be read: it is set aside and NOTHING \
             is resurrected; until a restart no runtime mount is recorded (a new list would erase \
             the mounts it holds): move it back once it reads, or re-mount by hand"
        ),
        Err(e) => tracing::error!(
            target: "vike_core::mount_topology",
            path = %path.display(),
            error = %why,
            set_aside_error = %e,
            "the runtime-mount topology file exists and cannot be read, nor set aside: NOTHING is \
             resurrected, and until a restart no runtime mount is recorded and the file is left \
             as it is"
        ),
    }
    Err(std::io::Error::other(format!(
        "{} could not be read ({why}): no runtime mount is recorded in it until a restart",
        path.display()
    )))
}

/// Insert-or-replace `record` (keyed by [`MountRecord::mount_id`]) and atomically rewrite the
/// whole file. A replace keeps the record's position (a re-mount of the same id stays where it
/// was); an insert appends (mount order is resurrect order). Refused (`Err`, nothing written) when
/// this run could not read the file: the module doc.
pub fn upsert(state_dir: &Path, record: MountRecord) -> std::io::Result<()> {
    let mut records = load(state_dir)?;
    let id = record.mount_id();
    match records.iter_mut().find(|r| r.mount_id() == id) {
        Some(slot) => *slot = record,
        None => records.push(record),
    }
    write_all(state_dir, &records)
}

/// Remove the record whose [`MountRecord::mount_id`] equals `mount_id` (already-sanitized — the
/// unmount arm passes the id it resolved the slot by) and atomically rewrite. A no-op when no
/// record matches: unmounting an unrecorded mount (a spawn-time profile mount, or one mounted
/// before the record was armed) must not churn the file. Refused like [`upsert`] when this run
/// could not read the file.
pub fn remove(state_dir: &Path, mount_id: &str) -> std::io::Result<()> {
    let records = load(state_dir)?;
    let before = records.len();
    let kept: Vec<MountRecord> = records.into_iter().filter(|r| r.mount_id() != mount_id).collect();
    if kept.len() == before {
        return Ok(());
    }
    write_all(state_dir, &kept)
}

/// Whole-list atomic rewrite through the strategy-state sidecar's own fsync+rename shape.
fn write_all(state_dir: &Path, records: &[MountRecord]) -> std::io::Result<()> {
    let value = serde_json::to_value(records).map_err(std::io::Error::other)?;
    vike_journal::strategy_state::write_json_atomic(&topology_path(state_dir), &value)
}

#[path = "mount_topology_tests.rs"]
#[cfg(test)]
mod mount_topology_tests;
