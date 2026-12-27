//! RUNTIME mount TOPOLOGY as daemon-level STATE (split-plane B5, residual closed): the sidecar
//! that lets a runtime-mounted strategy survive a restart — crash or clean — without the journal
//! ever carrying a topology frame.
//!
//! # Why this is a SIDECAR and not a journal record (the design seam)
//!
//! B5 deliberately excluded `Command::MountStrategy`/`Command::UnmountStrategy` from the journaled
//! set (the `journaled` match in `crate::runtime`'s `dispatch`), and that exclusion STANDS. The
//! journal is the replay determinism fence: every journaled record must re-fold bit-identically
//! through the mount-less replay core (`crate::replay`'s `replay_from` spawns a core with NO
//! `CoreConfig::strategy_factory` — vike-core sits below the strategy crates and can resolve
//! nothing), so a journaled mount could only ever replay as a REFUSAL note — a divergence, not a
//! restore, and a fence over it would gate nothing. Topology is SESSION state, not order state:
//! it belongs beside the strategy-state sidecars ([`vike_journal::strategy_state`]), written through the
//! same atomic-rename JSON shape, gated behind the same opt-in `CoreConfig::state_dir`, invisible
//! to `state_hash` and to the replay core. What closes the crash-restore residual is therefore
//! NOT a journal write but a startup replay at the COMPOSITION ROOT — the one place a
//! `strategy_factory` exists: the daemon reads this file after its core spawns and BEFORE feeds
//! arm, and re-sends each record as an ordinary `Command::MountStrategy` through the same command
//! lane a wire mount takes (vike-tradehub's `mount_factory`'s `resurrect_runtime_mounts`),
//! meeting the same refusals.
//!
//! # Lifecycle (who writes, who forgets)
//!
//! - **Mount** (`CoreThread::mount_strategy_runtime`, on SUCCESS only): [`upsert`] the record —
//!   the spec that mounted, keyed by its derived mount id. Written at command cadence in the arm,
//!   off the per-event fold, best-effort (a write failure warns and the mount stays live).
//! - **Unmount** (`CoreThread::unmount_strategy_runtime`): [`remove`] the record — an explicit
//!   unmount is the ONE thing that forgets a runtime mount. A clean shutdown does NOT remove
//!   records, deliberately: a runtime mount survives `systemctl restart` exactly as it survives a
//!   crash, and "the operator said stop the daemon" is not "the operator said unmount".
//! - **Spawn-time (profile) mounts never enter this file**: the profile re-creates them at every
//!   boot; the file records only what the profile cannot re-derive.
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
    /// ⚠ TIME IS AN INPUT HERE, and this file may not read one: vike-core is a
    /// determinism-critical crate (`backtest == paper == live`), and
    /// `crates/vike-ops/tests/architecture/clock_pin/ratchet.rs`'s `clock_readers_do_not_grow` refuses a library-layer
    /// ambient read in it — a fold that invents a clock cannot be replayed, and three engines
    /// cannot be proven equal on an input one of them made up. The runtime already carries the
    /// seam (`CoreConfig::clock`, a `vike_model::Clock`), so the mount arm passes
    /// `self.hot.config.clock.now_ms()` and a test passes whatever it wants to assert about.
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
/// before `state_dir` was armed) must not churn the file. Refused like [`upsert`] when this run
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// A fresh state directory for one test, removed when the returned guard drops — on a failing
    /// run too, which the hand-rolled `env::temp_dir()` path this replaced never did. `reserved`,
    /// so the directory does not exist yet: `upsert` creates it, and an absent one reads empty.
    fn unique_temp_dir(tag: &str) -> Scratch {
        Scratch::reserved(&format!("vike-core-mount-topology-{tag}"))
    }

    fn spec(cid: &str) -> MountSpec {
        MountSpec {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval("1m"),
            account: None,
            controller_id: Some(cid.to_string()),
            file: None,
            name: Some("test_quoter".into()),
            rhai: None,
            params: vike_model::params::Params::new(),
            order_client_id_code: None,
        }
    }

    /// Upsert appends in mount order, replaces in place on a same-id re-mount, and `remove`
    /// forgets exactly the named id.
    #[test]
    fn upsert_orders_replaces_and_remove_forgets() {
        let dir = unique_temp_dir("crud");
        assert!(read(&dir).is_empty(), "absent file reads empty, silently");

        upsert(&dir, MountRecord::stamped(spec("rt-a"), 1_700_000_000_000)).unwrap();
        upsert(&dir, MountRecord::stamped(spec("rt-b"), 1_700_000_000_000)).unwrap();
        let ids: Vec<String> = read(&dir).iter().map(MountRecord::mount_id).collect();
        assert_eq!(ids, vec!["rt_a", "rt_b"], "mount order is resurrect order, ids sanitized");

        // Same-id upsert replaces IN PLACE (position kept), never duplicates.
        let mut re = MountRecord::stamped(spec("rt-a"), 1_700_000_000_000);
        re.spec.params = [("n", 2_i64)].into_iter().collect();
        upsert(&dir, re).unwrap();
        let records = read(&dir);
        assert_eq!(records.len(), 2);
        assert_eq!(
            records[0].spec.params,
            [("n", 2_i64)].into_iter().collect::<vike_model::params::Params>()
        );

        remove(&dir, "rt_a").unwrap();
        let ids: Vec<String> = read(&dir).iter().map(MountRecord::mount_id).collect();
        assert_eq!(ids, vec!["rt_b"]);
        // Removing an unrecorded id is a quiet no-op (spawn-time mounts are never recorded).
        remove(&dir, "never_recorded").unwrap();
        assert_eq!(read(&dir).len(), 1);
    }

    /// ⚠ **A mount naming the DEFAULT account used to be SILENTLY NOT RECORDED, so it was not
    /// resurrected after a restart — and this is the gate for it.**
    ///
    /// `vike_model::accounts::account_keys::AccountLabel`'s own `Serialize` refuses
    /// [`vike_model::accounts::account_keys::AccountLabel::Default`], deliberately: that spelling is exactly
    /// what `AccountLabel::parse` rejects. `crates/vike-tradehub/src/server/control/lowering.rs`'s
    /// `CommandWire::MountStrategy` arm nevertheless admits it — it reads the field with
    /// `parse_wire_account`, the same parser the ORDER plane uses, and its own comment argues why —
    /// so `Some(Default)` genuinely reaches a [`MountSpec`] on a live node.
    ///
    /// [`write_all`] then hit `serde_json::to_value(records).map_err(std::io::Error::other)?`. It
    /// does not panic (the journal writer's twin `.expect`s and killed the fold thread instead), so
    /// the failure was the quiet kind: `upsert` returned an `Err` the mount arm does not surface,
    /// the mount RAN, and the topology sidecar the composition root replays at startup never got
    /// the record. Nobody saw an error at the time; they saw a missing mount after a restart, with
    /// nothing connecting the two.
    ///
    /// ⚠ The cure is deliberately NOT a refusal at the mount edge: the order plane round-trips
    /// `DEFAULT`, both planes parse it with the SAME `parse_wire_account`, and a node that admitted
    /// four characters on one plane and rejected them on the other would be the disagreement this
    /// whole seam exists to prevent. So [`MountSpec::account`] carries
    /// `vike_model::accounts::account_keys::wire_account_option`, exactly as `vike_model::OrderRequest::
    /// account` does.
    ///
    /// This drives the REAL `upsert`/`read` pair rather than the serializer, and it reads the
    /// account BACK: a representation that wrote something the reader cannot parse would satisfy an
    /// `is_ok()` and then resurrect nothing, which is the same defect wearing a green.
    #[test]
    fn a_mount_naming_the_default_account_is_recorded_and_reads_back() {
        let dir = unique_temp_dir("default-account");
        let mut named = spec("rt-default");
        named.account = Some(vike_model::accounts::account_keys::AccountLabel::Default);

        upsert(&dir, MountRecord::stamped(named, 1_700_000_000_000))
            .expect("recording a DEFAULT-account mount must SUCCEED — an Err here is the defect");

        let records = read(&dir);
        assert_eq!(records.len(), 1, "the record must be on disk, not silently dropped");
        assert_eq!(
            records[0].spec.account,
            Some(vike_model::accounts::account_keys::AccountLabel::Default),
            "…and it must read back as the DEFAULT account: `Some(Default)` and `None` are \
             different mounts, so a sidecar that collapsed them would resurrect the wrong one"
        );

        // A LABELLED account is unchanged by the pair — the bytes and the round-trip are exactly
        // what they were, which is what makes this a representation fix rather than a format move.
        let mut labelled = spec("rt-alt");
        labelled.account = Some(
            vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label"),
        );
        upsert(&dir, MountRecord::stamped(labelled, 1_700_000_000_000)).unwrap();
        let records = read(&dir);
        assert_eq!(records.len(), 2);
        assert_eq!(
            records[1].spec.account,
            vike_model::accounts::account_keys::AccountLabel::parse("ALT").ok(),
            "the labelled account still round-trips"
        );

        // …and an ACCOUNT-LESS mount, which is every mount that existed before the field, still
        // records an ABSENT account rather than acquiring a DEFAULT one.
        upsert(&dir, MountRecord::stamped(spec("rt-bare"), 1_700_000_000_000)).unwrap();
        assert_eq!(
            read(&dir)[2].spec.account,
            None,
            "absence is still absence — it is a different mount from one that NAMES the default"
        );
    }

    /// Every entry of `dir` whose name starts with `prefix`.
    fn entries_starting(dir: &Path, prefix: &str) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
            .collect()
    }

    /// **A file that exists and does not parse, or cannot be read, reads EMPTY (never an `Err`: a
    /// boot must not fail on it), is set aside with what it held, and the next upsert and remove of
    /// this run are REFUSED instead of writing a list that would erase the mounts it held.** A
    /// directory stands in for an unreadable file (a lane may run as root, which reads a mode-000
    /// file).
    #[test]
    fn an_unreadable_or_corrupt_file_is_set_aside_and_no_upsert_erases_it() {
        let corrupt = unique_temp_dir("corrupt");
        let folder = |dir: &Path| topology_path(dir).parent().unwrap().to_path_buf();
        std::fs::create_dir_all(folder(&corrupt)).unwrap();
        std::fs::write(topology_path(&corrupt), b"{ not json [").unwrap();
        let unreadable = unique_temp_dir("unreadable");
        std::fs::create_dir_all(topology_path(&unreadable).join("held")).unwrap();

        for dir in [&corrupt, &unreadable] {
            assert!(read(dir).is_empty(), "reads empty, never panics or errors");
            let aside = entries_starting(&folder(dir), "runtime_mounts.json.unreadable-");
            assert_eq!(aside.len(), 1, "set aside beside itself: {aside:?}");

            let refused = upsert(dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000));
            assert!(
                refused.is_err(),
                "the upsert is refused, not written over what it could not read"
            );
            assert!(remove(dir, "rt_a").is_err(), "and so is a remove");
            assert!(!topology_path(dir).exists(), "nothing was written in its place");
            assert!(read(dir).is_empty());
            assert_eq!(entries_starting(&folder(dir), "runtime_mounts.json.unreadable-"), aside);
        }
        assert_eq!(
            std::fs::read(
                entries_starting(&folder(&corrupt), "runtime_mounts.json.unreadable-")[0].as_path()
            )
            .unwrap(),
            b"{ not json [",
            "the set-aside file keeps what it held"
        );
        let aside = entries_starting(&folder(&unreadable), "runtime_mounts.json.unreadable-");
        assert!(aside[0].join("held").is_dir(), "a directory is set aside whole");
    }

    /// The record where a build before 2026-12-16 wrote it, directly in the state directory.
    fn plant_old(dir: &Path, ids: &[&str]) -> PathBuf {
        let records: Vec<MountRecord> =
            ids.iter().map(|id| MountRecord::stamped(spec(id), 1_700_000_000_000)).collect();
        std::fs::create_dir_all(dir).unwrap();
        let old = dir.join(vike_paths::state_path::RUNTIME_MOUNTS_FILE);
        std::fs::write(&old, serde_json::to_vec(&records).unwrap()).unwrap();
        old
    }

    fn ids(dir: &Path) -> Vec<String> {
        read(dir).iter().map(MountRecord::mount_id).collect()
    }

    /// **The one-time move: only the old record exists** — the first read renames it into the mounts folder, with
    /// every mount it held, and the next write keeps them.
    #[test]
    fn an_old_record_alone_moves_into_the_mounts_folder_whole() {
        let dir = unique_temp_dir("move-old");
        let old = plant_old(&dir, &["rt-a", "rt-b"]);
        let bytes = std::fs::read(&old).unwrap();

        assert_eq!(ids(&dir), vec!["rt_a", "rt_b"], "every mount the old record held");
        assert!(!old.exists(), "moved, not copied");
        assert_eq!(std::fs::read(topology_path(&dir)).unwrap(), bytes, "moved as it was");

        upsert(&dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000)).unwrap();
        assert_eq!(ids(&dir), vec!["rt_a", "rt_b", "rt_c"]);
        assert!(!old.exists(), "nothing is written in the old place");
    }

    /// **Both records exist**: the mounts folder's is read and written, and the old one is left byte for byte.
    #[test]
    fn with_both_records_the_folders_wins_and_the_old_one_is_untouched() {
        let dir = unique_temp_dir("move-both");
        upsert(&dir, MountRecord::stamped(spec("rt-new"), 1_700_000_000_000)).unwrap();
        let old = plant_old(&dir, &["rt-old"]);
        let bytes = std::fs::read(&old).unwrap();

        assert_eq!(ids(&dir), vec!["rt_new"], "the folder's record wins");
        upsert(&dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000)).unwrap();
        assert_eq!(ids(&dir), vec!["rt_new", "rt_c"]);
        assert_eq!(std::fs::read(&old).unwrap(), bytes, "the old record is left as it was");
    }

    /// **The old record is never lost when it cannot be moved** (a FILE stands where the mounts folder goes): it is
    /// read where it is and stays there, and the next write puts its mounts and the new one in the folder's place —
    /// here refused like the move, so the old file still holds every mount.
    #[test]
    fn an_old_record_that_cannot_be_moved_is_read_in_place_and_kept() {
        let dir = unique_temp_dir("move-blocked");
        let old = plant_old(&dir, &["rt-a", "rt-b"]);
        let bytes = std::fs::read(&old).unwrap();
        std::fs::write(dir.join(vike_paths::state_path::RUNTIME_MOUNTS_SUBDIR), b"not a folder")
            .unwrap();

        assert_eq!(ids(&dir), vec!["rt_a", "rt_b"], "read where it is");
        assert_eq!(std::fs::read(&old).unwrap(), bytes, "and kept, byte for byte");
        assert!(upsert(&dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000)).is_err());
        assert_eq!(std::fs::read(&old).unwrap(), bytes, "a failed write leaves it too");
    }

    /// The record round-trips through serde with the spec verbatim, and `mounted_at_ms` is
    /// `#[serde(default)]` so a hand-written or older record without it still reads.
    #[test]
    fn records_roundtrip_and_timestamp_is_defaulted() {
        let dir = unique_temp_dir("roundtrip");
        upsert(&dir, MountRecord::stamped(spec("rt-a"), 1_700_000_000_000)).unwrap();
        let records = read(&dir);
        assert_eq!(records[0].spec.name.as_deref(), Some("test_quoter"));
        assert!(records[0].mounted_at_ms > 0, "stamped with wall clock");

        // A record written without the timestamp field still reads (defaulted to 0).
        std::fs::write(
            topology_path(&dir),
            serde_json::to_vec(&serde_json::json!([{ "spec": spec("rt-b") }])).unwrap(),
        )
        .unwrap();
        let records = read(&dir);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].mount_id(), "rt_b");
        assert_eq!(records[0].mounted_at_ms, 0);
    }

    /// **A sidecar written while `MountSpec::params` was a `serde_json::Value` reads back, and
    /// rewrites to the same bytes.** `OLD` is a record in the shape the old writer produced (every
    /// params kind: integers, a whole-number float, strings, a mixed array, nested and empty
    /// tables). It must read as a record whose integers stay `Int` and floats `Float`, and the
    /// next whole-file rewrite must produce exactly what the old writer would have written for
    /// it, so a daemon upgraded across the type change neither loses nor re-shapes a mount.
    #[test]
    fn a_sidecar_written_before_params_became_a_table_type_reads_back_byte_identically() {
        const OLD: &str = concat!(
            r#"[{"mounted_at_ms":1700000000000,"spec":{"controller_id":"rt-old","#,
            r#""interval":"1m","name":"grid","params":{"empty":{},"#,
            r#""levels":[1,2.5,"a",{"k":-3}],"nested":{"inner":{"flag":true,"x":0.25}},"#,
            r#""rungs":2,"side":"buy","size":2.0,"step":1.5},"#,
            r#""symbol":"BTCUSDT","venue":"sim"}}]"#
        );
        let dir = unique_temp_dir("old-shape");
        std::fs::create_dir_all(topology_path(&dir).parent().unwrap()).unwrap();
        std::fs::write(topology_path(&dir), OLD).unwrap();

        let records = read(&dir);
        assert_eq!(records.len(), 1, "the old-shape record must read, not be dropped as corrupt");
        assert_eq!(records[0].mount_id(), "rt_old");
        let params = &records[0].spec.params;
        use vike_model::params::ParamValue;
        assert_eq!(params.get("rungs"), Some(&ParamValue::Int(2)), "an integer stays an Int");
        assert_eq!(params.get("size"), Some(&ParamValue::Float(2.0)), "2.0 stays a Float");
        assert_eq!(params.get("side").and_then(ParamValue::as_str), Some("buy"));

        // The rewrite is the old writer's document: `write_all` pretty-prints the records' JSON
        // value, which for this file is `OLD`'s own. ⚠ Compared as a VALUE plus the two number
        // spellings, not as raw bytes: the KEY ORDER of a `serde_json::Value` follows
        // `serde_json`'s `preserve_order` feature, which a workspace-wide build can switch on
        // through another crate (struct order then, sorted order in a per-crate build; the
        // DataFusion crates did until 55.2.0, and nothing in `Cargo.lock` does now), so a
        // byte comparison against `OLD`'s own text passes in one build and fails in the other.
        // What an upgrade must not change is the DOCUMENT and how each number is spelled.
        write_all(&dir, &records).unwrap();
        let written = std::fs::read_to_string(topology_path(&dir)).unwrap();
        let old_value: serde_json::Value = serde_json::from_str(OLD).unwrap();
        let new_value: serde_json::Value = serde_json::from_str(&written).unwrap();
        assert_eq!(new_value, old_value, "the rewritten sidecar must be the old writer's document");
        assert!(written.contains("\"rungs\": 2,"), "an integer stays spelled as an integer");
        assert!(written.contains("\"size\": 2.0,"), "a whole-number float keeps its `.0`");
    }
}
