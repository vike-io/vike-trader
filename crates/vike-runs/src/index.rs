//! **The INDEXED reads of a runs database**: the listing the backtesthub's `ListRuns` and the retention read
//! ([`scan_runs_indexed`]: [`scan_runs_common`]'s rows, each manifest's `detail` not built), and its answer from a saved
//! run's lookup by input key ([`keyed_runs_indexed`]), a query on the database's `input_key` index (decision 0078's
//! amendment of 2026-12-15) where an in-memory index of every manifest used to stand: the database IS the index, so a
//! run another process wrote or removed is in the next read with nothing told to anyone.
//!
//! The root is a `&Path` PARAMETER, as everywhere in this crate.

use std::path::Path;
use std::sync::Arc;

#[cfg(doc)]
use crate::RunManifest;
use crate::retention::parse_counted_manifest;
use crate::scan::scanned;
use crate::store;
use crate::{InputKey, RunScan, ScannedRun, scan_runs_common};

/// **Every run of the runs database `runs_root`, as [`scan_runs_common`] reads them** (the same runs, diagnostics and
/// order).
pub fn scan_runs_indexed(runs_root: &Path) -> Arc<RunScan> {
    Arc::new(scan_runs_common(runs_root))
}

/// **The finished runs of the runs database `runs_root` whose manifest keeps the input key `key`**
/// ([`RunManifest::input_key`]), NEWEST FIRST (the greatest id first): one indexed lookup, none when no run keeps it
/// (or the database does not read: the lookup then answers nothing, and a scan names why). A run whose manifest does
/// not read is passed over.
pub fn keyed_runs_indexed(runs_root: &Path, key: &InputKey) -> Vec<Arc<ScannedRun>> {
    let rows = match store::keyed(runs_root, &key.to_string()) {
        Ok(rows) => rows,
        Err(why) => {
            tracing::warn!(
                "vike-runs: {} could not be looked up by input key: {why}",
                runs_root.display()
            );
            return Vec::new();
        }
    };
    rows.into_iter()
        .filter_map(|row| scanned(runs_root, row, &parse_counted_manifest).0.map(Arc::new))
        .collect()
}
