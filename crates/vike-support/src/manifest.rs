//! The support bundle's manifest DTOs and their pure assembly ([`build_manifest`]).

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::redact_env;
use vike_model::time::epoch_ms_to_utc_timestamp_ms;

// ---- manifest DTOs (Deserialize so tests round-trip the artifact) ----

/// The support window, echoed into the manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportWindow {
    pub since_ms: i64,
    pub cutoff_ms: i64,
    pub cutoff_utc: String,
    pub now_ms: i64,
    pub now_utc: String,
}

/// The binary that produced the bundle: the door's own name and version and the build's compile-time
/// identity (`vike_buildinfo::summary`). Never read from `git` at run time: a deployed box has no checkout,
/// a checkout the operator stands in is not the build that runs, and a spawn flashes a console on Windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportBuild {
    /// The door's package (`vike-trader`, `vike-app-core`).
    pub pkg_name: String,
    /// Its version.
    pub pkg_version: String,
    /// `git <sha> <clean|dirty|dirty?>, built <UTC>, <rustc>, <target>`, fixed when the binary was built.
    pub identity: String,
}

impl SupportBuild {
    /// This build under the door's package name and version (the door's `env!("CARGO_PKG_VERSION")`).
    pub fn of(pkg_name: &str, pkg_version: &str) -> Self {
        SupportBuild {
            pkg_name: pkg_name.to_string(),
            pkg_version: pkg_version.to_string(),
            identity: vike_buildinfo::summary(),
        }
    }
}

/// The run profile in force, pinned: the run part of the settings database's ACTIVE daemon row
/// (decision 0297), rendered to
/// the TOML document `vike_config::ProfileRun::from_toml_str` parses (the daemon loads the row the
/// same way — no profile FILE is read anywhere, decision 0111).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportProfile {
    /// the active daemon row's NAME; empty when the settings store could not be read.
    pub row: String,
    /// the store was read and the row's body rendered.
    pub loaded: bool,
    /// it parsed+validated as a [`vike_config::ProfileRun`].
    pub valid: bool,
    /// [`fnv1a64_hex`](vike_utility::fnv::fnv1a64_hex) of the MASKED copy in the zip (so it is no
    /// oracle for a masked value); `None` if the store was unreadable.
    pub sha_fnv1a64: Option<String>,
    /// the masked copy's name in the zip; `None` if the store was unreadable.
    pub archive_name: Option<String>,
    /// store-read or parse/validation error, if any.
    pub error: Option<String>,
}

/// The ACTIVE daemon row's run part as the collector receives it: the row's name and its run part
/// rendered to TOML
/// (`vike_secrets::profile_store::render_run_toml`). The DOOR reads the settings database; this
/// library takes the answer as a parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportProfileRunRow {
    /// the daemon row's name, the one `vike-trader config profile create run` wrote the run part into.
    pub name: String,
    /// the body, rendered.
    pub toml: String,
}

/// One file of the zip: what it is called there, its size, what it is and how it was masked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleFile {
    /// Its name in the zip (`logs/vike-tradehub.2026-11-25`, `note.txt`).
    pub name: String,
    /// Its bytes as they went into the zip: after the window's cut and the masking.
    pub bytes: u64,
    /// What it takes in the zip, compressed, with its header.
    pub zipped_bytes: u64,
    /// What it is, in words.
    pub what: String,
    /// How it was masked, in words.
    pub masked: String,
    /// The window's OLDEST lines are not in it: the budget went to newer ones ([`BundleFile::window`] says
    /// which span was kept and which left out).
    pub truncated: bool,
    /// For a part cut to the window (a log, the transcript): the span it keeps and the span it leaves out.
    pub window: Option<FileWindow>,
}

/// The span of time a log or the transcript keeps. A budget is spent on the NEWEST lines of every
/// program at once, so one span is cut from all of them, walking back from the window's end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileWindow {
    /// The kept span's start (UTC).
    pub kept_from_utc: String,
    /// The kept span's end, the window's end (UTC).
    pub kept_until_utc: String,
    /// The span left out, `<start> to <end>` (UTC), and why; `None` when the whole window was kept.
    pub left_out: Option<String>,
}

/// One engine's triage counts from the latest `Snapshot` (full [`vike_execution::EngineSnapshot`]s ride in
/// `engine_snapshot.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportEngineSummary {
    pub venue: String,
    pub symbol: String,
    pub orders: usize,
    pub positions: usize,
}

/// The latest reachable OMS state, extracted from the journal's most recent `Snapshot` record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportEngineState {
    /// a `Snapshot` was found (`false` = no journal / no snapshot yet / left out; still valid).
    pub reachable: bool,
    pub journal_dir: Option<String>,
    /// the `hash` (its `state_hash`) the runtime stamped on the `Snapshot`.
    pub state_hash_stored: Option<u64>,
    pub state_hash_hex: Option<String>,
    /// [`vike_execution::state_hash`] recomputed over the restored engines; a divergence from the
    /// stored value is itself diagnostic.
    pub state_hash_recomputed: Option<u64>,
    pub engine_count: usize,
    pub engines: Vec<SupportEngineSummary>,
    /// the full-snapshot JSON's name in the zip; `None` if unreachable.
    pub snapshot_archive: Option<String>,
}

impl SupportEngineState {
    /// No journal dir, or no `Snapshot` in it, or the journal left out: still a valid manifest section.
    pub(super) fn unreachable(dir: Option<&Path>) -> Self {
        SupportEngineState {
            reachable: false,
            journal_dir: dir.map(|d| d.display().to_string()),
            state_hash_stored: None,
            state_hash_hex: None,
            state_hash_recomputed: None,
            engine_count: 0,
            engines: Vec::new(),
            snapshot_archive: None,
        }
    }
}

/// The bundle's plain-JSON index: `manifest.json`, the one file of the zip it does not list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportManifest {
    /// fixed tag identifying the artifact kind.
    pub kind: String,
    /// manifest schema version: 2 since the bundle became one zip.
    pub schema: u32,
    pub created_ms: i64,
    pub created_utc: String,
    pub window: SupportWindow,
    pub build: SupportBuild,
    /// The `preferences.log_file_level` row the logs were written at; `None` when no row names one
    /// (the programs' compiled default, `trace`) or the door could not read it.
    pub log_file_level: Option<String>,
    /// `--without journal`: the journal, its engine snapshot and the agent transcript were left out.
    pub without_journal: bool,
    /// `--keep-addresses`: addresses were kept; secrets are masked either way.
    pub keep_addresses: bool,
    /// Every other file of the zip.
    pub files: Vec<BundleFile>,
    /// A source that could not be read, and why: warned and skipped, never fatal.
    pub skipped: Vec<(String, String)>,
    pub profile: Option<SupportProfile>,
    pub engine_state: SupportEngineState,
    /// process environment, sorted, secret values masked ([`redact_env`]).
    pub env: Vec<(String, String)>,
}

/// The manifest of a bundle collected at `now_ms` over `since_ms`, with no file yet. Pure; REDACTS the
/// environment itself ([`redact_env`]), so it is secret-safe even if a caller forgets.
pub fn build_manifest(
    now_ms: i64,
    since_ms: i64,
    build: SupportBuild,
    env_raw: &[(String, String)],
) -> SupportManifest {
    let cutoff_ms = now_ms.saturating_sub(since_ms);
    SupportManifest {
        kind: "vike-support-bundle".to_string(),
        schema: 2,
        created_ms: now_ms,
        created_utc: epoch_ms_to_utc_timestamp_ms(now_ms),
        window: SupportWindow {
            since_ms,
            cutoff_ms,
            cutoff_utc: epoch_ms_to_utc_timestamp_ms(cutoff_ms),
            now_ms,
            now_utc: epoch_ms_to_utc_timestamp_ms(now_ms),
        },
        build,
        log_file_level: None,
        without_journal: false,
        keep_addresses: false,
        files: Vec::new(),
        skipped: Vec::new(),
        profile: None,
        engine_state: SupportEngineState::unreachable(None),
        env: redact_env(env_raw),
    }
}
