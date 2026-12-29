//! **What a run computed, written as its PARTS** (decision 0078's amendments of 2026-12-15: "one logic", then "one
//! SQLite per home"): NAMED SECTIONS, each fact kept ONCE in the form it was computed, and the FILES the run keeps under
//! a file name (what the script wrote, a study's artifacts), each compressed on its own in the runs database
//! (`crate::store`'s module doc), so a read inflates only the part it reads. The documents a reader asks for
//! ([`crate::RUN_DOCUMENTS`]) are MADE from the sections on read ([`crate::read_document`]), byte for byte what a run
//! directory held as loose files before.
//!
//! # Written in ONE transaction, the manifest with it
//!
//! [`RunWriter`] holds every part in memory (a profile search's report streamed in row by row, [`RunWriter::begin`],
//! compressed as it arrives) and [`RunWriter::finish_run`] writes them and the manifest in one transaction: a run is
//! finished the moment it commits, and a writer that stops before leaves the run UNFINISHED (no manifest), which the
//! one remover takes away (`crate::remove_unfinished_run`).

use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::write::DeflateEncoder;

use vike_utility::calendar::{MissingZone, parse_rfc3339_ms};

use super::listing::bounded_curve;
use super::store::{self, Columns, Part, Source, Stored};
use super::write::pretty;
use super::{
    JOB_FILE, JOB_SECTION, MANIFEST_FILE, RunKind, RunListing, RunManifest, RunPersistError,
    RunReadError, Sha256,
};

/// The key under [`RunManifest::detail`] naming the sha256 of the strategy text the run ran: every backtest
/// producer's, and a forward run's (`crate::ForwardRun::strategy_sha256`).
const STRATEGY_SHA256_KEY: &str = "strategy_sha256";

/// The section being written ([`RunWriter::begin`]).
struct Open {
    name: String,
    raw: u64,
    encoder: DeflateEncoder<Vec<u8>>,
}

/// **The parts of ONE run, being written** (this module's doc): sections and files in, then [`Self::finish_run`],
/// which writes them with the manifest in one transaction. Dropped unfinished, it writes nothing, and the run stays
/// unfinished for its writer to remove.
pub struct RunWriter {
    dir: PathBuf,
    parts: Vec<Stored>,
    open: Option<Open>,
    /// [`Self::listing`]'s.
    listing: Option<RunListing>,
    /// [`Self::strategy_text`]'s.
    source: Option<Source>,
}

impl RunWriter {
    /// Start the parts of the run at `dir` (its address: `<runs root>/<run id>`, [`crate::create_run_dir`]'s or
    /// [`crate::open_run`]'s). A path that names no run (no parent, no name) is refused.
    pub fn create_in(dir: &Path) -> Result<Self, RunPersistError> {
        if store::address(dir).is_none() {
            let why = "it names no run: a run is <runs database>/<run id>".to_string();
            return Err(RunPersistError::Write { path: dir.to_path_buf(), why });
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            parts: Vec::new(),
            open: None,
            listing: None,
            source: None,
        })
    }

    /// **What the runs list shows of the run** beside its manifest (decision 0331, `crate::listing`'s module doc): its
    /// series, window, units and numbers, written as its row's columns by [`Self::finish_run`], a curve longer than
    /// [`crate::RunFigures::CURVE_POINTS`] thinned to it. A run finished without one lists them absent.
    pub fn listing(&mut self, mut listing: RunListing) {
        listing.figures.curve = bounded_curve(&listing.figures.curve);
        self.listing = Some(listing);
    }

    /// **The exact text of the strategy file the run ran** (the owner's word of 2026-12-15), kept ONCE per distinct
    /// text in the runs database and read as the run's document [`crate::SOURCE_FILE`] (`crate::store`'s module doc).
    /// [`Self::finish_run`] keeps it only when its sha256 is the one the manifest's `detail.strategy_sha256` names, so
    /// the kept text is always the one that ran; another is said at `warn` and the run is saved without it.
    pub fn strategy_text(&mut self, text: &str) -> Result<(), RunPersistError> {
        let source = Source::of(text).map_err(|e| self.refused(e.to_string()))?;
        self.source = Some(source);
        Ok(())
    }

    /// The section `name`, whole: [`Self::begin`], [`Self::write`], [`Self::end`].
    pub fn section(&mut self, name: &str, bytes: &[u8]) -> Result<(), RunPersistError> {
        self.begin_into(name, store::deflated_room(bytes.len()))?;
        self.write(bytes)?;
        self.end()
    }

    /// Open the section `name`, to be written in parts ([`Self::write`]) and closed ([`Self::end`]). A name the run
    /// holds already, or a second section while one is open, is refused.
    pub fn begin(&mut self, name: &str) -> Result<(), RunPersistError> {
        self.begin_into(name, Vec::new())
    }

    /// [`Self::begin`], the section deflated into `out` (empty: its room is what a caller that knows the size gives).
    fn begin_into(&mut self, name: &str, out: Vec<u8>) -> Result<(), RunPersistError> {
        if self.holds(Part::Section, name) {
            return Err(self.refused(format!("the section {name:?} is written twice")));
        }
        if self.open.is_some() {
            return Err(self.refused(format!("the section {name:?} began inside another")));
        }
        let encoder = DeflateEncoder::new(out, store::DEFLATE_LEVEL);
        self.open = Some(Open { name: name.to_string(), raw: 0, encoder });
        Ok(())
    }

    /// The next part of the open section.
    pub fn write(&mut self, part: &[u8]) -> Result<(), RunPersistError> {
        let Some(open) = self.open.as_mut() else {
            return Err(self.refused("a part was written with no section open".to_string()));
        };
        if let Err(e) = open.encoder.write_all(part) {
            return Err(self.refused(e.to_string()));
        }
        open.raw += part.len() as u64;
        Ok(())
    }

    /// Close the open section.
    pub fn end(&mut self) -> Result<(), RunPersistError> {
        let Some(Open { name, raw, encoder }) = self.open.take() else {
            return Err(self.refused("a section was closed with none open".to_string()));
        };
        let bytes = encoder.finish().map_err(|e| self.refused(e.to_string()))?;
        self.parts.push(Stored { part: Part::Section, name, raw, bytes });
        Ok(())
    }

    /// The FILE `name` the run keeps (what the script wrote, a study's artifact), whole. A name written twice is
    /// refused.
    pub fn file(&mut self, name: &str, bytes: &[u8]) -> Result<(), RunPersistError> {
        if self.holds(Part::File, name) {
            return Err(self.refused(format!("the file {name:?} is written twice")));
        }
        let stored =
            Stored::of(Part::File, name, bytes).map_err(|e| self.refused(e.to_string()))?;
        self.parts.push(stored);
        Ok(())
    }

    /// **Finish the run**: the job's record ([`JOB_FILE`], written at submit) folded in as [`JOB_SECTION`], then every
    /// part, the strategy text `manifest` names ([`Self::strategy_text`]), `manifest`, the completion marker, and the
    /// columns the list reads (its kind, [`RunKind::of`], when it finished, whether it is a library test,
    /// [`Self::listing`]) in ONE transaction; the record's file goes in it, every fact of it in the section. A section
    /// still open is refused.
    pub fn finish_run(mut self, manifest: &RunManifest) -> Result<(), RunPersistError> {
        if self.open.is_some() {
            return Err(self.refused("the run finished with a section open".to_string()));
        }
        let Some((root, id)) = store::address(&self.dir) else {
            return Err(self.refused("it names no run".to_string()));
        };
        let (root, id) = (root.to_path_buf(), id.to_string());
        let job =
            store::read_part(&root, &id, Part::File, JOB_FILE).map_err(|why| self.refused(why))?;
        if let Some(record) = job {
            self.section(JOB_SECTION, &folded_job(&record)?)?;
        }
        let text = pretty(MANIFEST_FILE, manifest)?;
        let columns = Columns {
            kind: &manifest.kind,
            strategy_file: manifest.strategy_file(),
            input_key: manifest.input_key(),
            run_kind: RunKind::of(manifest),
            finished_ms: parse_rfc3339_ms(&manifest.finished_at, MissingZone::Refuse),
            library_test: manifest.library_test(),
            listing: self.listing.as_ref(),
        };
        let source = self.source.take().filter(|source| ran(manifest, source));
        store::finish(&root, &id, text.as_bytes(), &columns, &self.parts, source.as_ref())
            .map_err(|why| self.refused(why))
    }

    fn holds(&self, part: Part, name: &str) -> bool {
        self.parts.iter().any(|stored| stored.part == part && stored.name == name)
            || self.open.as_ref().is_some_and(|open| part == Part::Section && open.name == name)
    }

    fn refused(&self, why: String) -> RunPersistError {
        RunPersistError::Write { path: self.dir.clone(), why }
    }
}

/// Whether `manifest` names `source` as the text its run ran (`detail.strategy_sha256`); a text it does not name is
/// said at `warn`, and the run is saved without it.
fn ran(manifest: &RunManifest, source: &Source) -> bool {
    let named = manifest.detail.get(STRATEGY_SHA256_KEY).and_then(serde_json::Value::as_str);
    if named.map(Sha256::parse).as_ref() == Some(&source.sha256) {
        return true;
    }
    tracing::warn!(
        run = %manifest.run_id,
        text = %source.sha256,
        named = named.unwrap_or("nothing"),
        "vike-runs: the strategy text handed to this run is not the one its manifest names; the run is saved without it"
    );
    false
}

/// The job's `record` as [`JOB_SECTION`] keeps it: every key but its `request`, which is the run's config again
/// ([`crate::CONFIG_SECTION`]); a record that is no JSON object kept as it is.
fn folded_job(record: &[u8]) -> Result<Vec<u8>, RunPersistError> {
    let Ok(serde_json::Value::Object(mut record)) = serde_json::from_slice(record) else {
        return Ok(record.to_vec());
    };
    record.remove("request");
    serde_json::to_vec(&record)
        .map_err(|e| RunPersistError::Serialize { file: JOB_FILE, why: e.to_string() })
}

/// **The section `name` of the run in `dir`**, inflated: an opaque one a producer above this crate wrote (the
/// backtesthub's kept answer and points, the event log). [`RunReadError::Missing`] when the run holds no such section
/// (or there is no such run), an ORDINARY answer for every optional section.
pub fn read_section(dir: &Path, name: &str) -> Result<Vec<u8>, RunReadError> {
    let missing = || RunReadError::Missing { path: dir.join(name) };
    if store::is_folder(dir) {
        return Err(missing());
    }
    let Some((root, id)) = store::address(dir) else { return Err(missing()) };
    let read = store::read_part(root, id, Part::Section, name);
    read.map_err(|why| RunReadError::Read { path: dir.join(name), why })?.ok_or_else(missing)
}

/// The names of the sections the run in `dir` holds, in the order written; `None` when there is no such run (or `dir`
/// is a folder of documents).
pub fn run_sections(dir: &Path) -> Result<Option<Vec<String>>, RunReadError> {
    if store::is_folder(dir) {
        return Ok(None);
    }
    let Some((root, id)) = store::address(dir) else { return Ok(None) };
    store::part_names(root, id, Part::Section)
        .map_err(|why| RunReadError::Read { path: dir.to_path_buf(), why })
}
