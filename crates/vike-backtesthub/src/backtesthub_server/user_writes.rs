//! **The ONE guard every write a user can cause asks first.** A user writes through this daemon alone (the Studio, the
//! CLI and MCP's `save_strategy_file` and runs all dial it), and each of its writes asks
//! `StudyDirs::user_write_refusal` before its first byte: a backtest's saved run (`super::saved_run`: answered
//! UNSAVED when refused, as before), a strategy file's save (`Request::SaveStrategyFile`), any home file's save
//! (`Request::HomeFile`, `crate::home_files`, its refusal sent as the refusal frame), a study
//! (`Request::RunStudy`) and a Build forwarded to the builder (`Request::BuildStrategyFile`), each refused with
//! nothing written (`StudyDirs::guarded`). The journal, `vike.db` and every other daemon's writer never ask it: their
//! writes are no user's, and a guard that refused them would stop the node it exists to keep trading.
//!
//! Two checks, in this order:
//! - **The free-space floor, on every install**: `vike_boot::disk_floor::DiskFloor`
//!   (`config.optional_writes_min_free_mib`, or 5% of a large filesystem), the free bytes a non-privileged writer may
//!   still use (`statvfs`'s `f_bavail`) of the filesystem the write lands on. Its module doc says why a filesystem
//!   that cannot be measured is written to.
//! - **The home's byte budget, off by default** (`config.user_home_budget_mib`; absent, an own install's answer, is no
//!   budget): a write INTO the user's home (`vike_paths::state_path::user_home`) is refused once the bytes the home
//!   holds plus the bytes the write brings would pass it. A write outside the home (a Build's artifact, in the shared
//!   builds folder) is judged by the floor alone. A write whose size is unknown up front (a run) counts one byte, so
//!   a home passes its budget, and the disk its floor, by at most one run per job running at once, and what one run
//!   writes is bounded (below). The home is MEASURED by one walk of it per checked write
//!   (`home_bytes`), and only when a budget is set; its runs are ONE entry of that walk, the runs database
//!   (`vike_paths::state_path::RUNS_DB_FILE`), counted by its USED pages (`vike_runs::used_bytes`: a removed run's pages
//!   are not counted though the file keeps them until its vacuum), its `-wal` and `-shm` as the files they are. ⚠ An entry counts
//!   at least [`ENTRY_BYTES`] (a file its length rounded up to it, a folder that much): an empty file costs the disk a
//!   block too, and a budget that counted it as nothing let a home hold empty files without end. ⚠ The budget is the CONNECTION's user's home
//!   (`StudyDirs::for_user` sets it), never the daemon's own `local`'s, which no named user's write lands in.
//!   ⚠ `local` itself (the box's own person) is NEVER budgeted (the owner, 2026-12-15): the row caps the research
//!   cloud's named users only.
//!
//! **What ONE run may write is bounded on every install, budget or none**, since a run's bytes are known only as its
//! sandboxed child (a stranger's strategy file) sends them, and a saved run's parts are held in memory until its one
//! transaction (`vike_runs::RunWriter`): a summarized search's report at most `super::saved_run::MAX_SAVED_ROW_BYTES`
//! a row and `super::saved_run::MAX_SAVED_REPORT_BYTES` in all, past either the search STOPPED (its child killed, its
//! run removed) and answered [`RefusalUserWrite::SearchRowOverCap`] or [`RefusalUserWrite::SearchOverCap`]; every
//! other part of a child's run at most what its relay keeps (`crate::strategy_sandbox::relay`'s `MAX_HELD_BYTES`) and
//! its last frame; what its strategy prints at most `vike_rhai::SCRIPT_OUTPUT_CAP`; its reads' witnesses at most
//! `crate::strategy_sandbox::witness::WITNESSED_MAX_BYTES` (past it the run is only not kept for reuse). These are
//! per RUN, not a tariff: decision 0330's units count CPU alone, and no tariff counts bytes.

use std::path::{Path, PathBuf};

use vike_boot::disk_floor::{DiskFloor, FilesystemSpace};
use vike_hub_protocol::refusal::HubRefusal;

use super::StudyDirs;

vike_errors::error_enum! {
    /// Why a write a user caused was not made (`StudyDirs::user_write_refusal`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalUserWrite with ids RefusalUserWriteId {
        /// The filesystem it lands on is below the free-space floor. The floor's own sentence (its figures and the
        /// server's path) goes to this daemon's log, never to the user.
        BelowDiskFloor => "backtest.user_write.below_disk_floor":
            "nothing was written: the server's disk is below the free space it keeps for its trading journal and \
             settings (config.optional_writes_min_free_mib); writes resume once there is room",
        /// The user's home would pass its byte budget.
        HomeOverBudget { used_mib: u64, budget_mib: u64 } => "backtest.user_write.home_over_budget":
            "nothing was written: the user's home holds {used_mib} MiB of its {budget_mib} MiB budget \
             (config.user_home_budget_mib), and this write would pass it: remove saved runs or files to make room",
        /// One row of a saved search passed what a row may write (`super::saved_run::MAX_SAVED_ROW_BYTES`).
        SearchRowOverCap { cap_mib: u64 } => "backtest.user_write.search_row_over_cap":
            "the search was stopped and nothing was saved: one of its rows passed the {cap_mib} MiB one row of a \
             saved search may write, hundreds of times what a point's results take",
        /// A saved search's report passed what one search may write (`super::saved_run::MAX_SAVED_REPORT_BYTES`).
        SearchOverCap { cap_mib: u64 } => "backtest.user_write.search_over_cap":
            "the search was stopped and nothing was saved: its rows passed the {cap_mib} MiB one saved search may \
             write, more than the largest grid's results take: run fewer points or trials",
    }
}

/// Every verb a guarded write answers sends this refusal as its frame.
impl From<RefusalUserWrite> for HubRefusal {
    fn from(refusal: RefusalUserWrite) -> Self {
        Self::new(refusal.id().word(), &refusal).with_error(refusal.checked_error())
    }
}

/// A user's home and the most bytes it may hold (`config.user_home_budget_mib`, read by the `--addr` arm).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeBudget {
    /// The home, `users/<id>/` (`vike_paths::state_path::user_home`).
    pub home: PathBuf,
    /// The budget, in bytes.
    pub max_bytes: u64,
}

impl StudyDirs {
    /// `refusal_with` under this daemon's floor and home budget.
    pub(crate) fn user_write_refusal(
        &self,
        target: &Path,
        adding: u64,
    ) -> Option<RefusalUserWrite> {
        refusal_with(
            self.disk_floor,
            self.home_budget.as_ref(),
            target,
            adding,
            vike_boot::disk_floor::filesystem_space,
        )
    }

    /// `write` unless [`Self::user_write_refusal`] refuses it first, its refusal the verb's frame under its own id.
    pub(crate) fn guarded<T>(
        &self,
        target: &Path,
        adding: u64,
        write: impl FnOnce() -> Result<T, HubRefusal>,
    ) -> Result<T, HubRefusal> {
        match self.user_write_refusal(target, adding) {
            Some(refusal) => Err(refusal.into()),
            None => write(),
        }
    }
}

/// Why a write a user caused into `target` (the folder it lands in, which need not exist yet), bringing `adding` bytes
/// when known up front (else 0), must not happen; `None` when it may. `floor` `None` asks no floor, `budget` `None`
/// counts no home (the module doc); `measure` is the filesystem read, a test's seam.
pub(crate) fn refusal_with(
    floor: Option<DiskFloor>,
    budget: Option<&HomeBudget>,
    target: &Path,
    adding: u64,
    measure: impl Fn(&Path) -> Result<FilesystemSpace, String>,
) -> Option<RefusalUserWrite> {
    if let Some(why) = floor.and_then(|floor| floor.refusal_with(target, measure)) {
        tracing::error!("backtesthub: a user's write was refused: {why}");
        return Some(RefusalUserWrite::BelowDiskFloor);
    }
    let budget = budget.filter(|budget| target.starts_with(&budget.home))?;
    let used = home_bytes(&budget.home);
    // Every write brings at least a byte, so a home AT its budget takes no run of unknown size.
    (used.saturating_add(adding.max(1)) > budget.max_bytes).then_some(
        RefusalUserWrite::HomeOverBudget {
            used_mib: used >> 20,
            budget_mib: budget.max_bytes >> 20,
        },
    )
}

/// The least an entry of a home counts ([`home_bytes`]): one filesystem block, what an empty file or a folder still
/// takes of the disk.
pub(crate) const ENTRY_BYTES: u64 = 4096;

/// The bytes every file and folder under `home` counts, each at least [`ENTRY_BYTES`] (a file its length rounded up to
/// it; the runs database its used pages, `vike_runs::used_bytes`, its file length when they do not read); links
/// neither followed nor counted; a folder that cannot be read counts as empty (a home not created yet holds nothing).
// shortcut: one walk of the whole home per checked write; its runs are one file since the runs database, so the walk
// is the home's few own files; keep a running total if a home ever holds enough of them for the walk to show.
pub(crate) fn home_bytes(home: &Path) -> u64 {
    let mut total = 0u64;
    let mut folders = vec![home.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let counted = match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    folders.push(entry.path());
                    ENTRY_BYTES
                }
                Ok(kind) if kind.is_file() => {
                    let length = || entry.metadata().map_or(0, |m| m.len());
                    let bytes = if entry.file_name() == vike_paths::state_path::RUNS_DB_FILE {
                        vike_runs::used_bytes(&entry.path()).unwrap_or_else(|_| length())
                    } else {
                        length()
                    };
                    bytes.next_multiple_of(ENTRY_BYTES).max(ENTRY_BYTES)
                }
                _ => 0,
            };
            total = total.saturating_add(counted);
        }
    }
    total
}

#[cfg(test)]
#[path = "user_writes_tests.rs"]
mod user_writes_tests;
