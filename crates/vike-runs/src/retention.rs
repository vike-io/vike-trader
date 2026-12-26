//! RETENTION of saved runs: which backtest runs the rule "keep the newest N per strategy file" lets go
//! ([`RunRetention::runs_to_prune`]), the prune that removes them ([`RunRetention::prune`]), and the one remover
//! of a run with its two entry points: [`remove_run`] for a FINISHED run (the prune's) and
//! [`remove_unfinished_run`] for one a writer of this process minted and could not finish. A removal hands the
//! database's freed pages back (`incremental_vacuum`, `crate::store`'s module doc), so the file shrinks with it.
//!
//! # Why
//!
//! The backtesthub saves every backtest it answers as a run (book W35), and nothing removed one, so a box that
//! backtests hundreds of strategy files again and again only grows its disk. The rule is OFF unless the operator
//! sets `config.saved_runs_per_strategy`: these are the user's results, and an automatic delete is never a
//! silent default. The backtesthub applies it after each save; `vike-trader backtest prune --dry-run` lists what it
//! would remove.
//!
//! # What is counted
//!
//! Only a run of kind [`BACKTEST_RUN_KIND`] whose manifest names its strategy file
//! ([`RunManifest::strategy_file`]). Per strategy file the newest [`RunRetention::keep_per_strategy`] are kept,
//! newest by the INSTANT [`RunManifest::finished_at`] names (then by run id), so the run a save has just written is
//! never the one that goes. The instant is read as RFC 3339 with its zone applied
//! (`vike_utility::calendar::parse_rfc3339_ms`), never compared as text: a fraction or an offset another producer
//! writes sorts where it happened. Every backtest the backtesthub saves names its file, whatever its `detail.protocol` (a single run, a
//! walk-forward, a scan, a combinatorial walk, a permutation test:
//! `crates/vike-backtesthub/src/backtesthub_server/saved_run.rs`'s `detail_of`), so they count
//! together. A run of ANY other kind (a study, a `forward` test, a kind invented next year), a backtest naming
//! no strategy file (one saved before its protocol recorded it), a backtest whose `finished_at` names no instant (its
//! place in the order is unknown, so no other run goes in its stead; said once per process) and a run whose
//! manifest does not read are never counted and never pruned.
//!
//! A LIBRARY TEST (a run whose manifest's `detail` marks it, [`crate::LIBRARY_TEST_KEY`]: the server's test of a library
//! file, decision 0331) is counted APART: of each strategy file's tests on one market (the series its row lists) the
//! newest is kept and every older one goes, whatever [`RunRetention::keep_per_strategy`] says; a run of the same file that
//! is no test (a user's answer shared into the library's home) is counted as above, so it can never prune a test.
//!
//! # What is kept although it is over the count
//!
//! - a run a MARK points at, now or in the mark's history ([`Mark::history`]): a moved mark still names a run a
//!   person once chose;
//! - a run whose tag sidecar ([`META_FILE`]) holds a tag or a note, or cannot be read;
//! - a run ANOTHER RUN names: its id appears in the manifest, report or config of a run that is not counted (a
//!   study's recipe names the runs it reads, a forward test its backtest).
//!
//! The naming check is a substring match on the run id, so a false match only KEEPS a run. A MARK is the one way
//! anything outside the runs tree pins a run: a drift alert rule's `reference_run` is kept by the mark the tradehub
//! writes for it (`crates/vike-tradehub/src/tradehub_cli/reference_marks.rs`), so the retention reads the runs root
//! and the mark store beside it, never a file under `settings/`.
//!
//! # A doubt is a refusal
//!
//! A marks store or a mark that EXISTS and cannot be read refuses the whole prune: what it points at cannot be
//! known, so nothing is deleted. A run whose sidecar cannot be read is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use vike_utility::calendar::{MissingZone, parse_rfc3339_ms};

use super::read::{is_one_run_id, parse};
#[cfg(doc)]
use super::scan_runs;
use super::store;
use super::{
    BACKTEST_RUN_KIND, CONFIG_FILE, MANIFEST_FILE, REPORT_FILE, RunConfig, RunDir, RunManifest,
    RunReadError, RunScan, ScanDiagnostic, ScannedRun, all_marks, finished_run_dir, read_meta,
};

#[cfg(doc)]
use super::{META_FILE, Mark};

/// The key under [`RunManifest::detail`] where a backtest producer records the strategy FILE it ran
/// (`crates/vike-backtesthub/src/backtesthub_server/saved_run.rs`'s `detail_of`,
/// `crates/vike-backtesthub/src/backtest_cli.rs`'s `persist_run`).
const STRATEGY_FILE_KEY: &str = "strategy_file";

/// The key under [`RunManifest::detail`] where a saved run keeps the INPUT KEY an identical request is answered from it
/// by (`crates/vike-backtesthub/src/backtesthub_server/answer_from_saved.rs`'s `keep_into` writes it, its `newest_keyed`
/// looks it up through [`crate::scan_runs_indexed`]).
pub const INPUT_KEY: &str = "input_key";

/// The `detail` keys the common read keeps ([`CountedDetail`]), each a top-level string.
const KEPT_DETAIL_KEYS: [&str; 2] = [STRATEGY_FILE_KEY, INPUT_KEY];

/// The runs whose `finished_at` named no instant, each said once in this process ([`finished_ms`]).
static UNORDERED_SAID: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// When `run` finished, unix ms: its [`RunManifest::finished_at`] read as RFC 3339, its zone applied. `None`, said once
/// per run in this process, for a text that names no instant (no zone included): such a run is neither counted nor
/// pruned.
fn finished_ms(run: &ScannedRun) -> Option<i64> {
    let ms = parse_rfc3339_ms(&run.manifest.finished_at, MissingZone::Refuse);
    if ms.is_none() && vike_utility::mutex::lock(&UNORDERED_SAID).insert(run.dir.clone()) {
        tracing::warn!(
            run = %run.run_id,
            finished_at = %run.manifest.finished_at,
            "vike-runs: this run's finished_at names no RFC 3339 instant, so the retention neither counts nor prunes it"
        );
    }
    ms
}

impl RunManifest {
    /// The strategy file this run is counted under by [`RunRetention`]: `detail.strategy_file` of a run of kind
    /// [`BACKTEST_RUN_KIND`], `None` for every other kind and for a backtest that names none.
    pub fn strategy_file(&self) -> Option<&str> {
        if self.kind != BACKTEST_RUN_KIND {
            return None;
        }
        self.detail.get(STRATEGY_FILE_KEY)?.as_str()
    }

    /// The input key this run answers an identical request by: `detail.input_key` ([`INPUT_KEY`]), `None` for a run
    /// that keeps none.
    pub fn input_key(&self) -> Option<&str> {
        self.detail.get(INPUT_KEY)?.as_str()
    }
}

/// The retention rule for saved runs, with the one place outside the runs root it reads: the marks store. Built
/// by a BINARY (the backtesthub daemon, `vike-trader`), which resolved the path; this crate resolves none.
#[derive(Clone, Debug)]
pub struct RunRetention {
    /// How many backtest runs of one strategy file are kept, the newest. At least 1: [`Self::runs_to_prune`]
    /// refuses 0, which would delete the run a save has just written.
    pub keep_per_strategy: usize,
    /// The mark store, `<user_data>/marks` (a sibling of the runs root).
    pub marks_root: PathBuf,
}

impl RunRetention {
    /// The runs of `scan` this rule removes, oldest first within each strategy file. Reads nothing when no
    /// strategy file is over the count.
    pub fn runs_to_prune<'a>(&self, scan: &'a RunScan) -> Result<Vec<&'a ScannedRun>, String> {
        if self.keep_per_strategy == 0 {
            return Err("keeping 0 runs per strategy file would delete the run just saved; the \
                        least is 1"
                .to_string());
        }
        if let Some(root) =
            scan.diagnostics.iter().find(|d| matches!(d, ScanDiagnostic::RootUnreadable { .. }))
        {
            return Err(root.to_string());
        }
        // The library's tests, counted apart: the newest of each file and market kept, whatever the count.
        let tests: BTreeMap<String, bool> = store::library_tests(&scan.root)?.into_iter().collect();
        let mut by_file: BTreeMap<&str, Vec<(i64, &ScannedRun)>> = BTreeMap::new();
        let mut over: Vec<&ScannedRun> = Vec::new();
        for run in &scan.runs {
            if let Some(newer) = tests.get(&run.run_id) {
                over.extend(newer.then_some(&**run));
            } else if let Some(file) = run.manifest.strategy_file()
                && let Some(finished) = finished_ms(run)
            {
                by_file.entry(file).or_default().push((finished, run));
            }
        }
        for runs in by_file.values_mut() {
            runs.sort_by(|(a_ms, a), (b_ms, b)| (a_ms, &a.run_id).cmp(&(b_ms, &b.run_id)));
            let pruned = runs.len().saturating_sub(self.keep_per_strategy);
            over.extend(runs[..pruned].iter().map(|(_, run)| *run));
        }
        if over.is_empty() {
            return Ok(over);
        }

        let marked = marked_runs(&self.marks_root)?;
        // shortcut: a counted backtest's documents name a strategy file and a data slice, never a run, so only
        // the runs that are not counted are read for names; read the backtests too the day a profile names a run.
        let mut naming: Vec<String> = Vec::new();
        for run in scan.runs.iter().filter(|run| run.manifest.strategy_file().is_none()) {
            for file in [MANIFEST_FILE, REPORT_FILE, CONFIG_FILE] {
                naming.extend(text_if_present(&run.dir, file)?);
            }
        }
        Ok(over
            .into_iter()
            .filter(|run| {
                !marked.contains(&run.run_id)
                    && !annotated(&run.dir)
                    && !naming.iter().any(|text| text.contains(run.run_id.as_str()))
            })
            .collect())
    }

    /// Scan the runs database `runs_root` and remove every run [`Self::runs_to_prune`] names, then hand its freed pages
    /// back (`incremental_vacuum`). `Ok` holds the removed run ids; the first failure stops the prune and names the
    /// runs already removed. Every manifest is read only when a strategy file is over the count (one indexed count
    /// first); the scan is [`crate::scan_runs_indexed`]'s: [`scan_runs`]'s runs with each manifest read for what this
    /// rule counts by ([`parse_counted_manifest`]), counted the same.
    pub fn prune(&self, runs_root: &Path) -> Result<Vec<String>, String> {
        if self.keep_per_strategy > 0
            && !store::over_count(runs_root, self.keep_per_strategy)
                .map_err(|why| format!("{}: {why}", runs_root.display()))?
        {
            return Ok(Vec::new());
        }
        let scan = crate::scan_runs_indexed(runs_root);
        let mut removed = Vec::new();
        for run in self.runs_to_prune(&scan)? {
            match remove_finished(runs_root, &run.run_id) {
                Ok(true) => removed.push(run.run_id.clone()),
                // A prune after a concurrent save may have removed it first.
                Ok(false) => {}
                Err(why) => return Err(format!("{why} (removed before it: {removed:?})")),
            }
        }
        if !removed.is_empty() {
            store::vacuum(runs_root).map_err(|why| format!("{}: {why}", runs_root.display()))?;
        }
        Ok(removed)
    }
}

/// A manifest as the common read reads it ([`super::scan_runs_common`], [`crate::scan_runs_indexed`] and so the prune):
/// [`RunManifest`]'s every common field, read and checked as that type reads it, and `detail` kept as its
/// [`KEPT_DETAIL_KEYS`] alone ([`CountedDetail`]). A bar run's event-log recipe stamps every day of its bars under
/// `detail` (26 kB for six months, 145 kB for three years): each `detail` is checked, none is built. A manifest one
/// read refuses, the other refuses (the retention tests mutate every field), so the prune counts exactly the runs
/// [`scan_runs`] lists.
#[derive(Deserialize)]
struct CountedManifest {
    #[serde(default)]
    schema: u32,
    run_id: String,
    kind: String,
    produced_by: String,
    started_at: String,
    finished_at: String,
    git_sha: Option<String>,
    #[serde(default)]
    strategy_sdk: Option<u32>,
    #[serde(default)]
    fingerprint: Option<String>,
    config: RunConfig,
    #[serde(default)]
    detail: CountedDetail,
    #[serde(default)]
    kept_rows: Vec<vike_model::Instrument>,
    #[serde(default)]
    cost: Option<super::RunCost>,
}

/// A manifest's `detail` as the common read keeps it: the string under each of its top-level [`KEPT_DETAIL_KEYS`], in
/// that order (an object's LAST such key, which is the one `serde_json::Value` keeps: [`RunManifest::strategy_file`]'s
/// reading). Every other value is visited as `serde_json::Value` visits it (each number parsed, each string's escapes
/// decoded), so it refuses what that refuses, and then dropped.
#[derive(Default)]
struct CountedDetail([Option<String>; 2]);

impl<'de> Deserialize<'de> for CountedDetail {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Checked { top: true }.deserialize(deserializer).map(CountedDetail)
    }
}

/// One JSON value, visited and dropped; at the `top`, an object's [`KEPT_DETAIL_KEYS`] strings are kept
/// ([`CountedDetail`]).
struct Checked {
    top: bool,
}

impl<'de> DeserializeSeed<'de> for Checked {
    type Value = [Option<String>; 2];

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Checked {
    type Value = [Option<String>; 2];

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(Default::default())
    }

    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(Default::default())
    }

    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(Default::default())
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(Default::default())
    }

    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(Default::default())
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(Default::default())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element_seed(Checked { top: false })?.is_some() {}
        Ok(Default::default())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut kept: [Option<String>; 2] = Default::default();
        while let Some(named) = map.next_key_seed(KeyAt(&KEPT_DETAIL_KEYS))? {
            match named {
                Some(at) if self.top => kept[at] = map.next_value_seed(KeptText)?,
                _ => {
                    map.next_value_seed(Checked { top: false })?;
                }
            }
        }
        Ok(kept)
    }
}

/// A kept key's value: its text when it is a string (the decoded string itself, no `serde_json::Value` built around
/// it), `None` for any other value, which is visited as [`Checked`] visits one.
struct KeptText;

impl<'de> DeserializeSeed<'de> for KeptText {
    type Value = Option<String>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for KeptText {
    type Value = Option<String>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
        Ok(Some(text.to_string()))
    }

    fn visit_string<E: serde::de::Error>(self, text: String) -> Result<Self::Value, E> {
        Ok(Some(text))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Checked { top: false }.visit_seq(seq).map(|_| None)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        Checked { top: false }.visit_map(map).map(|_| None)
    }
}

/// A map key, read as `serde_json::Value` reads one (a string, its escapes decoded): its place among the given names.
struct KeyAt(&'static [&'static str]);

impl<'de> DeserializeSeed<'de> for KeyAt {
    type Value = Option<usize>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<usize>, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for KeyAt {
    type Value = Option<usize>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string key")
    }

    fn visit_str<E: serde::de::Error>(self, key: &str) -> Result<Option<usize>, E> {
        Ok(self.0.iter().position(|name| *name == key))
    }
}

/// The common read of `bytes`, the manifest of the run in `dir`: a [`CountedManifest`] as the [`RunManifest`] it is
/// counted as, its `detail` an object of the [`KEPT_DETAIL_KEYS`] it names, `null` when it names none. Its failures
/// are [`super::read_manifest`]'s, for the same bytes.
pub(crate) fn parse_counted_manifest(
    dir: &Path,
    bytes: &[u8],
) -> Result<RunManifest, RunReadError> {
    let counted: CountedManifest = parse(dir, MANIFEST_FILE, bytes)?;
    let kept: serde_json::Map<String, serde_json::Value> = KEPT_DETAIL_KEYS
        .iter()
        .zip(counted.detail.0)
        .filter_map(|(key, value)| Some((key.to_string(), serde_json::Value::String(value?))))
        .collect();
    let detail =
        if kept.is_empty() { serde_json::Value::Null } else { serde_json::Value::Object(kept) };
    Ok(RunManifest {
        schema: counted.schema,
        run_id: counted.run_id,
        kind: counted.kind,
        produced_by: counted.produced_by,
        started_at: counted.started_at,
        finished_at: counted.finished_at,
        git_sha: counted.git_sha,
        strategy_sdk: counted.strategy_sdk,
        fingerprint: counted.fingerprint,
        config: counted.config,
        detail,
        kept_rows: counted.kept_rows,
        cost: counted.cost,
    })
}

/// **Remove the FINISHED run `run_id` from the runs database `runs_root`**, every part of it, then hand the freed pages
/// back (`incremental_vacuum`).
///
/// The id is held to the run-id alphabet and its manifest must be there ([`finished_run_dir`]'s rule), so a run still
/// being written is not touched.
pub fn remove_run(runs_root: &Path, run_id: &str) -> Result<(), String> {
    finished_run_dir(runs_root, run_id).map_err(|e| format!("not removing {run_id:?}: {e}"))?;
    if !remove_finished(runs_root, run_id)? {
        return Err(format!(
            "not removing {run_id:?}: it is no finished run of {}",
            runs_root.display()
        ));
    }
    store::vacuum(runs_root).map_err(|why| format!("{}: {why}", runs_root.display()))
}

/// The finished run `run_id` removed from `runs_root` (no vacuum): `Ok(false)` when there is none. Its id is a key of
/// the database, never a path: [`remove_run`] holds a caller's id to the alphabet first, and a prune's ids are rows.
fn remove_finished(runs_root: &Path, run_id: &str) -> Result<bool, String> {
    store::delete(runs_root, run_id, true).map_err(|why| format!("cannot remove {run_id:?}: {why}"))
}

/// **Remove the UNFINISHED run `run`, the run a writer of THIS process minted ([`super::create_run_dir`]'s [`RunDir`])
/// and could not finish**: the other end of a run's life from [`remove_run`]'s, for a writer that stops part-way (the
/// backtesthub's summarized search, whose half-written report is no document and which no prune would ever count; a
/// job that saved nothing). The same guards: `run`'s id is of the run-id alphabet and its address is that id in
/// `runs_root`. A run whose manifest is there is FINISHED and refused here: removing it is [`remove_run`]'s, under the
/// retention's rules. An unfinished run holds a job's record at most, so no vacuum follows.
pub fn remove_unfinished_run(runs_root: &Path, run: &RunDir) -> Result<(), String> {
    if !is_one_run_id(&run.run_id) || run.path != runs_root.join(&run.run_id) {
        return Err(format!(
            "not removing {}: it is not the run {:?} of {}",
            run.path.display(),
            run.run_id,
            runs_root.display()
        ));
    }
    match store::delete(runs_root, &run.run_id, false) {
        Ok(true) => Ok(()),
        Ok(false) if finished_run_dir(runs_root, &run.run_id).is_ok() => Err(format!(
            "not removing {}: it holds a manifest, so it is a finished run (`remove_run` removes those)",
            run.path.display()
        )),
        // Gone already: nothing is left behind.
        Ok(false) => Ok(()),
        Err(why) => Err(format!("cannot remove {}: {why}", run.path.display())),
    }
}

/// Every run id a mark under `marks_root` points at, now or in its history. No store is no mark.
fn marked_runs(marks_root: &Path) -> Result<BTreeSet<String>, String> {
    let refuse = |why: String| format!("{why} — no run is pruned while a mark cannot be read");
    let marks = all_marks(marks_root).map_err(refuse)?;
    let mut ids = BTreeSet::new();
    for (_, mark) in marks {
        ids.insert(mark.run_id);
        ids.extend(mark.history.into_iter().map(|moved| moved.run_id));
    }
    Ok(ids)
}

/// Whether a person attached a tag or a note to the run, or its sidecar cannot be read (then nobody can say).
fn annotated(dir: &Path) -> bool {
    match read_meta(dir) {
        Ok(meta) => !meta.tags.is_empty() || !meta.notes.is_empty(),
        Err(_) => true,
    }
}

/// The text of the document `file` of the run in `dir` (`crate::read_document`), `None` when it holds none; any other
/// failure refuses the prune.
fn text_if_present(dir: &Path, file: &str) -> Result<Option<String>, String> {
    match crate::read_document(dir, file) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(RunReadError::Missing { .. }) => Ok(None),
        Err(e) => Err(format!("{e} — no run is pruned while what it names cannot be known")),
    }
}
