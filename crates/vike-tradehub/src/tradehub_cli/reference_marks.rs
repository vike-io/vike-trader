//! The REFERENCE MARKS: a `ModelDrift` alert rule's `reference_run` is pinned by a MARK in the runs tree,
//! `<project>/users/local/marks/drift-reference/<run id>.json`, so the saved-run retention (`vike_runs::RunRetention`)
//! keeps that run reading the mark store alone, never `alerts.json` under `settings/`.
//!
//! Rules are written into `alerts.json` by hand and read once, at this daemon's start (`super::paths`'s
//! `maybe_mount_alerts`), so that start is when the marks follow the file ([`sync`]): a mark for each run a drift
//! rule names (enabled or not), and this module's mark removed from a run no rule names any more. It is idempotent,
//! so the first start of a build that has it marks every reference the file already holds (the upgrade). A rule
//! added while the daemon runs is marked at the next start, which is when it starts to be measured too.
//!
//! - **A doubt changes nothing**: a rules file that exists and does not read writes and removes no mark (what it
//!   names cannot be known).
//! - **Only its own marks are removed**: a mark under [`REFERENCE_MARKS`] without [`REFERENCE_NOTE`] (one a person
//!   set with `vike-trader backtest tag`) is never removed here.

use std::collections::BTreeSet;
use std::path::Path;

use vike_alerting::RuleTrigger;

/// The folder under the mark store this module owns: one mark per referenced run, named by the run's id.
pub(super) const REFERENCE_MARKS: &str = "drift-reference";

/// The note on every mark this module writes, and the one it removes a mark by.
pub(super) const REFERENCE_NOTE: &str =
    "the reference_run of a ModelDrift alert rule; the tradehub removes this mark with the rule";

/// [`sync`] over the booted project's mark store, `<project>/users/local/marks`, each failure said at `error`.
/// Nothing without a project: there is no runs tree to pin a run in.
pub(super) fn sync_at_start(rules_file: &Path) {
    // `<project>/users/local/marks` of the booted project, as the drift watch finds its runs.
    let Some(marks_root) = crate::mount_factory::local_home()
        .map(|home| home.join(vike_paths::state_path::MARKS_SUBDIR))
    else {
        return;
    };
    for why in sync(rules_file, &marks_root, vike_model::time::clock::now_unix_secs()) {
        tracing::error!(
            "drift reference marks: {why} — until it is mended the saved-run retention may prune a run a drift \
             rule reads"
        );
    }
}

/// Make the marks under `marks_root`'s [`REFERENCE_MARKS`] the reference runs of the `ModelDrift` rules at
/// `rules_file`, a new one marked at `now_secs`. Answers every failure in words; empty when all is done.
pub(super) fn sync(rules_file: &Path, marks_root: &Path, now_secs: i64) -> Vec<String> {
    let rules = match vike_alerting::persist::load_path(rules_file) {
        Ok(rules) => rules,
        Err(hint) => return vec![format!("no mark is changed: {hint}")],
    };
    let wanted: BTreeSet<&str> = rules
        .iter()
        .flat_map(|set| &set.rules)
        .filter_map(|rule| match &rule.trigger {
            RuleTrigger::ModelDrift { reference_run, .. } => Some(reference_run.as_str()),
            _ => None,
        })
        .collect();
    let mut failed = Vec::new();

    let folder = marks_root.join(REFERENCE_MARKS);
    match std::fs::read_dir(&folder) {
        Ok(entries) => {
            for entry in entries {
                let path = match entry {
                    Ok(entry) => entry.path(),
                    Err(e) => {
                        failed.push(format!("cannot list {}: {e}", folder.display()));
                        continue;
                    }
                };
                let Some(run) = path.file_stem().and_then(|stem| stem.to_str()) else { continue };
                if path.extension().and_then(|ext| ext.to_str()) != Some("json")
                    || wanted.contains(run)
                {
                    continue;
                }
                match vike_runs::read_mark(marks_root, &format!("{REFERENCE_MARKS}/{run}")) {
                    Ok(mark) if mark.note.as_deref() == Some(REFERENCE_NOTE) => {
                        if let Err(e) = std::fs::remove_file(&path) {
                            failed.push(format!("cannot remove {}: {e}", path.display()));
                        }
                    }
                    Ok(_) => {}
                    Err(e) => failed.push(e.to_string()),
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => failed.push(format!("cannot list {}: {e}", folder.display())),
    }

    for run in wanted {
        let name = format!("{REFERENCE_MARKS}/{run}");
        match vike_runs::read_mark(marks_root, &name) {
            Ok(mark) if mark.run_id == run => continue,
            Ok(_) | Err(vike_runs::MarkError::Missing { .. }) => {}
            Err(e) => {
                failed.push(e.to_string());
                continue;
            }
        }
        if let Err(e) =
            vike_runs::write_mark(marks_root, &name, run, Some(REFERENCE_NOTE), now_secs)
        {
            failed.push(e.to_string());
        }
    }
    failed
}
