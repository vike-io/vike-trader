use super::*;
use serde_json::json;
use vike_model::time::utc_rfc3339;

#[cfg(test)]
mod forecasts;
#[cfg(test)]
mod forward;
#[cfg(test)]
mod ids;
#[cfg(test)]
mod index;
#[cfg(test)]
mod listing;
#[cfg(test)]
mod manifest;
#[cfg(test)]
mod meta_marks;
#[cfg(test)]
mod model;
#[cfg(test)]
mod reserved_roster;
#[cfg(test)]
mod retention;
#[cfg(test)]
mod scan;
#[cfg(test)]
mod series;
#[cfg(test)]
mod source;
#[cfg(test)]
mod store;

/// Plant the FINISHED run `id` in the runs database `root` as its writer finishes one, its manifest the TEXT `manifest`
/// (any bytes: a broken, foreign or older manifest) and `sections` its sections; its address. The lookup columns are
/// what the writer would set from that text (`RunWriter::finish_run`), read leniently: a text that does not parse sets
/// none.
fn plant_raw(
    root: &std::path::Path,
    id: &str,
    manifest: &str,
    sections: &[(&str, &[u8])],
) -> std::path::PathBuf {
    use crate::store::{Columns, Part, Stored};
    let value: serde_json::Value = serde_json::from_str(manifest).unwrap_or_default();
    let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
    let kind = text(&value["kind"]).unwrap_or_default();
    let strategy_file =
        (kind == BACKTEST_RUN_KIND).then(|| text(&value["detail"]["strategy_file"])).flatten();
    let input_key = text(&value["detail"][INPUT_KEY]);
    let parts: Vec<Stored> = sections
        .iter()
        .map(|(name, bytes)| Stored::of(Part::Section, name, bytes).unwrap())
        .collect();
    let parsed = serde_json::from_str::<RunManifest>(manifest).ok();
    let columns = Columns {
        kind: &kind,
        strategy_file: strategy_file.as_deref(),
        input_key: input_key.as_deref(),
        run_kind: parsed.as_ref().map_or(RunKind::Other, RunKind::of),
        finished_ms: None,
        library_test: parsed.as_ref().is_some_and(RunManifest::library_test),
        listing: None,
    };
    crate::store::finish(root, id, manifest.as_bytes(), &columns, &parts, None).unwrap();
    root.join(id)
}

/// Mint the UNFINISHED run `id` in the runs database `root`, holding a job's record when `with_job`; its address.
fn plant_unfinished(root: &std::path::Path, id: &str, with_job: bool) -> std::path::PathBuf {
    use crate::store::{Part, Stored};
    let job = with_job.then(|| Stored::of(Part::File, JOB_FILE, b"{}").unwrap());
    assert!(crate::store::mint(root, id, job.as_ref(), None).unwrap(), "{id} was free");
    root.join(id)
}

fn a_manifest(run_id: &str) -> RunManifest {
    RunManifest {
        schema: MANIFEST_SCHEMA,
        run_id: run_id.to_string(),
        kind: BACKTEST_RUN_KIND.to_string(),
        produced_by: "backtest".to_string(),
        started_at: utc_rfc3339(1_756_000_000),
        finished_at: utc_rfc3339(1_756_000_012),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: RunConfig {
            path: Some("profiles/sma.toml".to_string()),
            name: Some("sma cross".to_string()),
        },
        detail: json!({ "strategy": "sma_cross" }),
        kept_rows: Vec::new(),
        cost: None,
    }
}

const FP: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
