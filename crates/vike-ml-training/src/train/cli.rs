//! The process driver: run the pinned LightGBM binary and read its output back.
//!
//! # Why a process and not a linked library
//!
//! A measured bakeoff disqualified every Rust binding: they drop `categorical_feature` at Dataset
//! construction, SILENTLY, and still record it in the saved model's parameter block. Driving the
//! upstream binary gets the feature right and costs no crate, no FFI, no `unsafe`, no cmake or
//! bindgen, and nothing in the `cargo deny --all-features` surface. The precedent, cited as
//! evidence the shape was accepted here before (it is deleted, and this driver is now the only
//! subprocess-instead-of-a-crate site): `crates/vike-backfill/src/clickhouse_poly/ingest.rs`'s
//! `run_export`, which shelled `clickhouse-client` rather than linking a client.
//!
//! # The binary is a PARAMETER
//!
//! [`LightGbmCli::new`] takes a path. This module reads no environment variable and knows no
//! default location — `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s
//! `LIBRARY_PIN` is a ratchet that may shrink and never grow. A binary resolves the path and hands
//! it down.
//!
//! # And it is CHECKED — by reading a file, because the binary cannot answer
//!
//! A different LightGBM than the one the walker was validated against produces a model that
//! parses, predicts, and is wrong in ways only the equality gate would see, so
//! [`LightGbmCli::new`] REFUSES a mismatch. ⚠ It reads the `PROVENANCE` file
//! `scripts/build_lightgbm.sh` writes beside the binary, because **the binary cannot name itself**
//! (see [`provenance_version`]).
//!
//! ⚠ **The weakness:** that file is SELF-REPORTED by our own build recipe and only its `tag=` line
//! is READ. The check catches a binary with no `PROVENANCE` and one whose recipe recorded a
//! different tag — nothing else. **It does not catch a different BUILD of the pinned tag: nothing
//! in this crate hashes the binary**, and the recipe's `sha256=` line is provenance for an
//! auditor, never a comparison. A genuine `v4.7.0` rebuilt `-DUSE_OPENMP=ON` passes, which is why
//! [`crate::search::grid::check_grid_params`] refuses `thread_count != 1` where the fits happen. The
//! EQUALITY GATE, not this check, is the real bump proof. See [`crate::pins`].

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::pins::PINNED_LIGHTGBM_TAG;
use crate::train::{Task, TrainConfig, write_predict_csv};
use vike_ml_prediction::MlError;

/// A handle to a LightGBM binary that has been confirmed to be the pinned release.
#[derive(Clone, Debug)]
pub struct LightGbmCli {
    binary: PathBuf,
}

impl LightGbmCli {
    /// Point at a binary and verify its `PROVENANCE` records [`PINNED_LIGHTGBM_TAG`].
    pub fn new(binary: &Path) -> Result<Self, MlError> {
        let version = provenance_version(binary)?;
        if !version_matches_pin(&version) {
            return Err(refuse_version(version.trim()));
        }
        Ok(Self { binary: binary.to_path_buf() })
    }

    /// Skip the version probe — TEST-ONLY, for tests that are ABOUT the failure paths. It was a
    /// public door that trained with an UNPINNED binary, and its other stated use (per-worker
    /// handles in a hot loop) had no caller: a verified handle is `Clone`, so clone it instead.
    #[cfg(test)]
    pub(crate) fn unchecked(binary: &Path) -> Self {
        Self { binary: binary.to_path_buf() }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// Run one config file to completion and RETURN LightGBM's captured stdout.
    ///
    /// ⚠ The return value is not a convenience. `Log::Info`, `Log::Warning` and `Log::Debug` all
    /// `printf` to **stdout**; only `Log::Fatal` writes to stderr. So the unknown-parameter
    /// warnings — the ONLY detector for a renamed or deprecated training parameter after a version
    /// bump — arrive here and nowhere else; discarding stdout would blind the equality gate's
    /// `verbosity=1` log (`crates/vike-ml-training/CLAUDE.md`'s "The bump procedure").
    ///
    /// A non-zero exit carries the tail of stderr, where `Log::Fatal` lands.
    pub fn run_config(&self, conf_path: &Path) -> Result<String, MlError> {
        let bin = self.binary.display();
        // The trainer is a child of this thread's job, when it has one (`crate::train::job`).
        let out = crate::train::job::output(
            Command::new(&self.binary).arg(format!("config={}", conf_path.display())),
        )
        .map_err(|e| MlError::Trainer(format!("spawn {bin}: {e}")))?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let last: String = err.lines().rev().take(10).collect::<Vec<_>>().join("\n");
            return Err(MlError::Backend(format!("{bin} exited {}: {last}", out.status)));
        }
        Ok(stdout)
    }

    /// Write `conf` into `scratch`, run it, and read the trained model text back.
    ///
    /// The config file is written per CALL rather than per fit-name, so a caller reusing one
    /// scratch directory per worker reuses one config path (why: [`crate::search::grid`]).
    pub fn train(&self, conf: &TrainConfig<'_>, scratch: &Path) -> Result<String, MlError> {
        let Some(model) = conf.output_model else {
            return Err(MlError::Shape("train needs `output_model`".into()));
        };
        let conf_path = scratch.join("train.conf");
        write_file(&conf_path, conf.render()?.as_bytes())?;
        self.run_config(&conf_path)?;
        std::fs::read_to_string(model)
            .map_err(|e| MlError::Io(format!("reading {}: {e}", model.display())))
    }

    /// LightGBM's own scorer over a model file, in row order: one value per row (a probability,
    /// or a regression value), or K per row, row-major, for a multiclass model.
    ///
    /// What the equality gate compares the walker against, on the same model file.
    pub fn predict(
        &self,
        model: &Path,
        flat_x: &[f64],
        n_features: usize,
        scratch: &Path,
    ) -> Result<Vec<f64>, MlError> {
        self.predict_inner(model, flat_x, n_features, scratch, false)
    }

    /// The PRE-transform twin: the summed leaf values (K per row for multiclass), before the
    /// objective's transform.
    ///
    /// It enforces the "raw scores compare EXACTLY" rule: both sides sum the same leaf values in the
    /// same tree order with a plain `+`, no transcendental involved, so a difference is a row
    /// reaching a different leaf, not rounding. [`vike_ml_prediction::GbdtModel::raw_scores_batch`] is the other
    /// side.
    pub fn predict_raw(
        &self,
        model: &Path,
        flat_x: &[f64],
        n_features: usize,
        scratch: &Path,
    ) -> Result<Vec<f64>, MlError> {
        self.predict_inner(model, flat_x, n_features, scratch, true)
    }

    fn predict_inner(
        &self,
        model: &Path,
        flat_x: &[f64],
        n_features: usize,
        scratch: &Path,
        raw: bool,
    ) -> Result<Vec<f64>, MlError> {
        let data = scratch.join("predict.csv");
        let mut buffer = Vec::new();
        // ⚠ Carries a DUMMY LABEL COLUMN — see `write_predict_csv`'s doc.
        write_predict_csv(flat_x, n_features, &mut buffer)?;
        write_file(&data, &buffer)?;

        let result = scratch.join("predict.out");
        let params = crate::train::params::GbdtParams::default();
        let conf = TrainConfig {
            task: Task::Predict,
            params: &params,
            data: &data,
            output_model: None,
            input_model: Some(model),
            output_result: Some(&result),
            predict_raw_score: raw,
        };
        let conf_path = scratch.join("predict.conf");
        write_file(&conf_path, conf.render()?.as_bytes())?;
        self.run_config(&conf_path)?;

        let text = std::fs::read_to_string(&result)
            .map_err(|e| MlError::Io(format!("reading {}: {e}", result.display())))?;
        prediction_values(&text, flat_x.len() / n_features)
    }
}

/// LightGBM's `output_result` text: one line per row, a multiclass model's K values
/// tab-separated on it. Every line must hold the same count, and there must be `want_rows` lines.
fn prediction_values(text: &str, want_rows: usize) -> Result<Vec<f64>, MlError> {
    let mut out = Vec::new();
    let mut rows = 0;
    let mut width = None;
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let before = out.len();
        for field in l.split_whitespace() {
            out.push(field.parse::<f64>().map_err(|e| {
                MlError::Backend(format!("prediction line {l:?} holds a non-number: {e}"))
            })?);
        }
        let this_width = out.len() - before;
        if *width.get_or_insert(this_width) != this_width {
            return Err(MlError::Backend(format!(
                "prediction line {l:?} holds {this_width} values; the first held {width:?}"
            )));
        }
        rows += 1;
    }
    if rows != want_rows {
        return Err(MlError::Shape(format!("predicted {rows} rows, expected {want_rows}")));
    }
    Ok(out)
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), MlError> {
    std::fs::write(path, bytes).map_err(|e| MlError::Io(format!("writing {}: {e}", path.display())))
}

/// The provenance file's path: `PROVENANCE` beside the binary.
///
/// The one spelling of the convention: [`provenance_version`] reads its `tag=` line, and a learner
/// building the fit identity [`crate::seam::fit_cache`] keys on digests the FILE BYTES into every cache
/// key (`crates/vike-ml-training/src/train/gbdt_learner.rs`'s `GbdtLearner`) — the closest thing to the binary's
/// identity that exists.
pub fn provenance_path(binary: &Path) -> PathBuf {
    binary.with_file_name("PROVENANCE")
}

/// The upstream tag a binary was built from, per the `PROVENANCE` file beside it.
///
/// ⚠ Not a process probe, because there is nothing to probe: LightGBM's `src/main.cpp` has no
/// version handling, `src/application/application.cpp` never mentions a version, and `--version`
/// yields an unknown-parameter warning plus "No training/prediction data, application quit" on a
/// non-zero exit.
///
/// A MISSING file is an ordinary state — somebody built the binary by hand — so it is an error
/// naming both paths and the recipe, never a panic.
pub fn provenance_version(binary: &Path) -> Result<String, MlError> {
    let path = provenance_path(binary);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        MlError::Trainer(format!(
            "no PROVENANCE beside the binary {} (looked at {}): {e}. This crate cannot ask the \
             binary what it is — upstream LightGBM has no version flag — so the build recipe \
             records it instead. Rebuild with `just lightgbm-build`",
            binary.display(),
            path.display()
        ))
    })?;
    text.lines()
        .find_map(|l| l.trim().strip_prefix("tag="))
        .map(str::to_string)
        .ok_or_else(|| MlError::Trainer(format!("{} has no `tag=` line", path.display())))
}

/// Does a recorded tag equal the pinned release?
///
/// Exact, not a substring: a substring test would accept `v4.7.01`.
fn version_matches_pin(recorded: &str) -> bool {
    recorded.trim() == PINNED_LIGHTGBM_TAG
}

/// The refusal — long on purpose, because the alternative is training with the wrong library.
fn refuse_version(found: &str) -> MlError {
    MlError::Trainer(format!(
        "this binary's PROVENANCE records `{found}`, but vike-ml is pinned to upstream LightGBM \
         `{PINNED_LIGHTGBM_TAG}`. Training with a different release produces a model this crate's \
         walker was never validated against — it will parse and predict, and only \
         `tests/train_infer_equality.rs` would notice. Rebuild with `just lightgbm-build`, or, if \
         the bump is INTENDED, follow `crates/vike-ml-training/CLAUDE.md`: move `crate::pins`, re-run the \
         equality gate on the box that holds the binary, and regenerate the golden fixtures."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    /// A path nothing will ever be at. The idiom's origin, now deleted (the `DEAD_PATH_EXCEPTIONS`
    /// row in `crates/vike-ops/tests/docs/citation_gate.rs` excuses it):
    /// `crates/vike-backfill/src/backtest_bridge.rs`'s `sweep_runs_every_point_over_this_store`,
    /// which pointed a store at a deliberately nonexistent client and asserted the error named it.
    const MISSING_BIN: &str = "vike-no-such-lightgbm-binary";

    /// A scratch directory NO OTHER RUN can already own, removed when the returned guard drops.
    ///
    /// ⚠ A FIXED `/tmp/<name>` is a CI-RELIABILITY hazard: CI and agents run as different users on
    /// the same box, whichever creates the directory first OWNS it, and the other gets
    /// `PermissionDenied` forever. `crates/vike-ops/tests/hygiene/temp_path_gate.rs` keeps the shape
    /// out. [`vike_paths::scratch::ScratchDir`]'s `Drop` removes the directory, so none leaks.
    ///
    /// ⚠ `ScratchDir`, not `tempfile::TempDir`: a new dev-dependency is a new crate against this
    /// crate's deliberately small dependency set (`crates/vike-ml-training/Cargo.toml`), while `ScratchDir`
    /// is std-only and lives in `vike-model`, already a dev-dependency.
    fn scratch(tag: &str) -> vike_paths::scratch::ScratchDir {
        vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), &format!("vike_ml_{tag}"))
            .expect("scratch dir")
    }

    #[test]
    fn a_binary_that_is_not_there_is_a_trainer_error_naming_the_path_and_the_recipe() {
        let err = LightGbmCli::new(Path::new(MISSING_BIN)).unwrap_err();
        let msg = err.to_string();
        assert_matches!(err, MlError::Trainer(_), "{msg}");
        assert!(msg.contains(MISSING_BIN), "the operator must see WHICH path: {msg}");
        assert!(msg.contains("just lightgbm-build"), "...and how to get one: {msg}");
    }

    #[test]
    fn running_a_config_through_a_missing_binary_reaches_the_spawn_and_says_so() {
        // `unchecked` skips the version probe, so this proves the RUN path's own error, not the
        // constructor's.
        let cli = LightGbmCli::unchecked(Path::new(MISSING_BIN));
        let err = cli.run_config(Path::new("whatever.conf")).unwrap_err();
        assert!(err.to_string().contains(MISSING_BIN), "{err}");
    }

    #[test]
    fn a_version_that_is_not_the_pin_is_refused_rather_than_trained_with() {
        // The compare half is pure, so it is tested without a process and without a file.
        assert!(version_matches_pin("v4.7.0"));
        assert!(!version_matches_pin("v4.6.0"));
        assert!(!version_matches_pin(""));

        let err = refuse_version("v4.6.0").to_string();
        assert!(err.contains("v4.6.0"), "what it found: {err}");
        assert!(err.contains(crate::pins::PINNED_LIGHTGBM_TAG), "what it wants: {err}");
        assert!(err.contains("train_infer_equality"), "what proves a bump: {err}");
    }

    #[test]
    fn a_binary_with_no_provenance_beside_it_names_both_paths_rather_than_panicking() {
        // The ORDINARY state of a binary somebody built by hand: an error with a fix, not a panic.
        let dir = scratch("no_provenance");
        let fake = dir.join("lightgbm");
        std::fs::write(&fake, b"not really a binary").unwrap();
        let err = provenance_version(&fake).unwrap_err();
        let msg = err.to_string();
        assert_matches!(err, MlError::Trainer(_), "{msg}");
        assert!(msg.contains("PROVENANCE"), "the file it wanted: {msg}");
        assert!(msg.contains("lightgbm"), "the binary it was asked about: {msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_provenance_tag_line_is_what_is_read() {
        let dir = scratch("provenance_ok");
        let fake = dir.join("lightgbm");
        std::fs::write(&fake, b"x").unwrap();
        std::fs::write(
            dir.join("PROVENANCE"),
            b"tag=v4.7.0\nsha=8f7036f0\ncmake_flags=-DUSE_OPENMP=OFF\n",
        )
        .unwrap();
        assert_eq!(provenance_version(&fake).unwrap(), "v4.7.0");
        assert!(LightGbmCli::new(&fake).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recorded_sha256_is_provenance_and_is_never_compared_against_the_bytes_on_disk() {
        // ⚠ Pins what this check does NOT do (the module doc's "weakness"): `provenance_version`
        // reads `tag=` and nothing else, so two DIFFERENT binaries under one unchanged PROVENANCE
        // — whose sha256 matches neither — are both accepted. A genuine v4.7.0 rebuilt
        // -DUSE_OPENMP=ON is exactly that; `grid::check_grid_params` is what guards the effect.
        let dir = scratch("provenance_sha");
        let fake = dir.join("lightgbm");
        std::fs::write(
            dir.join("PROVENANCE"),
            format!(
                "tag={PINNED_LIGHTGBM_TAG}\ncmake_flags=-DUSE_OPENMP=OFF\nsha256={}\n",
                "0".repeat(64)
            ),
        )
        .unwrap();

        std::fs::write(&fake, b"one build of the pinned tag").unwrap();
        assert!(LightGbmCli::new(&fake).is_ok(), "a sha256 that matches nothing is still accepted");
        std::fs::write(&fake, b"a DIFFERENT build of the same tag, e.g. -DUSE_OPENMP=ON").unwrap();
        assert!(
            LightGbmCli::new(&fake).is_ok(),
            "the bytes changed and the PROVENANCE did not — if this ever fails, somebody made the \
             check verify the hash, which is a real improvement: update the module doc and \
             crates/vike-ml-training/CLAUDE.md's failure table to say so, and delete this test"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prediction_file_is_one_line_per_row_with_k_values_for_multiclass() {
        assert_eq!(prediction_values("0.25\n0.75\n", 2).unwrap(), vec![0.25, 0.75]);
        assert_eq!(
            prediction_values("0.1\t0.2\t0.7\n0.3\t0.3\t0.4\n", 2).unwrap(),
            vec![0.1, 0.2, 0.7, 0.3, 0.3, 0.4],
            "row-major, K per row"
        );
        assert_matches!(prediction_values("0.1\t0.9\n0.5\n", 2), Err(MlError::Backend(_)));
        assert_matches!(prediction_values("0.5\n", 2), Err(MlError::Shape(_)));
        assert_matches!(prediction_values("nan-ish\n", 1), Err(MlError::Backend(_)));
    }
}
