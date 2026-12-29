//! The collection: [`plan`] reads every part a bundle holds and zips it IN MEMORY, writing nothing, so
//! a door shows the exact list and size before [`crate::pack`] writes the file.
//!
//! - **The logs keep their NEWEST lines.** Every program's files of the window are counted by age first
//!   (`vike_log::log_files::bytes_by_age`), and ONE span is kept for all of them, walking back from the
//!   window's end until [`LOG_BUDGET_BYTES`] is spent; each file is then cut to that span
//!   (`vike_log::log_files::slice`). A busy log keeps the incident and loses the window's start, and the
//!   manifest says per file which span was kept and which left out ([`crate::FileWindow`]). The agent
//!   transcript is cut the same way, by its records' `ts_ms`, with a budget of its own.
//! - **The cost is bounded.** A log is read twice, streaming; one file's kept lines are held at a time and
//!   masked a chunk of whole lines at a time. The journal is read from its newest `Snapshot` on
//!   (`vike_journal::Journal::read_from_latest_snap_located`), never decoded whole. Once the zip passes the
//!   cap nothing more is compressed or masked: the parts left are listed with their raw sizes, and the
//!   plan is over the cap.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vike_execution::{state_hash, state_hash_before_commission_names};
use vike_journal::{Journal, JournalRecord};
use vike_log::log_files;
use vike_model::orders::client_id::with_order_table;
use vike_model::secret::Secret;
use vike_model::time::epoch_ms_to_utc_timestamp_ms;
use vike_order_sessions::OrderSessions;
use vike_utility::bytes::iec_bytes;
use vike_utility::zip::{Method, ZipError, ZipWriter};

use super::mask::Masker;
use super::processes::processes_text;
use super::{
    BundleFile, FileWindow, Plan, SupportBuild, SupportEngineState, SupportEngineSummary,
    SupportError, SupportProfile, SupportProfileRunRow, build_manifest, select_overlapping,
    utc_stamp_compact,
};

/// The window a door takes when the user names none: two hours (decision 0306, verdict 4).
pub const DEFAULT_SINCE: Duration = Duration::from_secs(2 * 3600);

/// The most a FINAL zip may weigh: 19 MiB, so it fits a Discord upload (decision 0306, verdict 4).
/// The alerting crate's `ATTACHMENT_CAP_BYTES`, the cap the GUI's send holds a file to, is the same number
/// (`src/lib_tests.rs` pins the two equal).
pub const BUNDLE_CAP_BYTES: u64 = 19 * 1024 * 1024;

/// The most the logs put into a bundle, every program and day together, and the same again for the
/// agent transcript: spent on the NEWEST lines first. It bounds the memory too, one file's kept lines
/// being held at a time.
pub const LOG_BUDGET_BYTES: u64 = 64 * 1024 * 1024;

/// How finely a window is cut by age: at most this many steps, never finer than a second.
const AGE_STEPS: u32 = 100_000;

/// Lines are masked this many bytes at a time, whole lines, so masking costs one chunk's copies.
const MASK_CHUNK_BYTES: usize = 1024 * 1024;

/// The words a door prints beside the packed file's path (decision 0306, verdict 9), with the support Discord's
/// invite, where each user gets a private channel.
pub const SEND_HINT: &str = "send it in Discord to support, in your private channel (https://discord.gg/CYCKqRbPW); \
                             never in an open channel: the journal shows your strategy";

/// The names the bundle writes itself, which a door's [`Part`] may not take.
const OWN_NAMES: [&str; 5] =
    ["manifest.json", "note.txt", "profile.toml", "engine_snapshot.json", "processes.txt"];

const NOT_MASKED_BINARY: &str =
    "not masked: binary; it shows the strategy, and --without journal leaves it out";

/// What a door asks a bundle to hold. Every source is a PARAMETER: this library reads no process
/// environment and no setting, so the server's CLI, the PC's CLI and the GUI button each hand in what
/// their machine has. ⚠ No `Debug`: [`Options::env`] holds the raw environment, secrets and all.
pub struct Options {
    /// The instant the bundle is collected at, epoch-ms: the window ends here and the zip is named by it.
    pub now_ms: i64,
    /// How far back the window reaches; [`DEFAULT_SINCE`] unless the user asks otherwise.
    pub since: Duration,
    /// The door's binary: its name and version and the build's compile-time identity
    /// ([`SupportBuild::of`]). [`Options::new`] fills the identity under an unnamed program; a door names
    /// itself (`SupportBuild::of("vike-trader", vike_buildinfo::VERSION)`).
    pub build: SupportBuild,
    /// The tradehub's journal directory; `None` on the PC, which has none.
    pub journal_dir: Option<PathBuf>,
    /// The log directory this machine's programs write to (`<project>/settings/state/logs`): every
    /// program's every slot and part in the window is taken, `vike-trader`'s and the GUI's `vike-app`'s too.
    pub log_dir: Option<PathBuf>,
    /// The MCP agent transcript's directory (`<project>/settings/state/agent`); `None` when there is none.
    pub transcript_dir: Option<PathBuf>,
    /// The settings database's ACTIVE `run` row: `None` = none to capture, `Some(Err(why))` = the store
    /// exists and could not be read (recorded in the manifest, never silently skipped).
    pub run_profile: Option<Result<SupportProfileRunRow, String>>,
    /// The `preferences.log_file_level` row, as the door read it; `None` = no row.
    pub log_file_level: Option<String>,
    /// The environment the door swept; masked here, whatever it holds. Its `HOSTNAME`, `COMPUTERNAME`,
    /// `USERDOMAIN`, `USER`, `USERNAME` and `LOGNAME` values are masked wherever they appear unless
    /// `keep_addresses`.
    pub env: Vec<(String, String)>,
    /// This machine's host name as its OS reports it, masked like an environment `HOSTNAME`: a shell
    /// does not export its own `HOSTNAME`, so an ssh, systemd or cron run's environment names none. Never
    /// written into the manifest's environment, which stays what the door swept.
    pub host_name: Option<String>,
    /// Every credential value the door can read (its store's venue fields, hub and device keys, webhook
    /// and bot tokens): each one of `crate::mask::SHORTEST_SECRET_VALUE` characters or more, and its
    /// percent-encoded form, is masked wherever it appears in every text part, the manifest included. A
    /// `Secret`, so a value never reaches `Debug`.
    pub secret_values: Vec<Secret<String>>,
    /// The venue account ids the door can read (the account table's books, the parked handshake
    /// answers): each one masked as `<account>` wherever it appears as a word, unless `keep_addresses`.
    pub account_ids: Vec<String>,
    /// `--without journal`: leave out the journal, its engine snapshot and the agent transcript, which
    /// show the strategy.
    pub without_journal: bool,
    /// `--keep-addresses`: keep IP addresses and host names. Secrets are masked either way.
    pub keep_addresses: bool,
    /// `--note`: the user's own words, as `note.txt`.
    pub note: Option<String>,
    /// The text parts the door made: `config_show.txt`, `config_check.txt`, `health.json`, ...
    pub parts: Vec<Part>,
    /// `processes.txt`: vike's own processes and their sockets (the server door).
    pub processes: bool,
}

impl Options {
    /// A bundle collected at `now_ms` over [`DEFAULT_SINCE`], with no source yet.
    pub fn new(now_ms: i64) -> Self {
        Options {
            now_ms,
            since: DEFAULT_SINCE,
            build: SupportBuild::of("an unnamed door", vike_buildinfo::VERSION),
            journal_dir: None,
            log_dir: None,
            transcript_dir: None,
            run_profile: None,
            log_file_level: None,
            env: Vec::new(),
            host_name: None,
            secret_values: Vec::new(),
            account_ids: Vec::new(),
            without_journal: false,
            keep_addresses: false,
            note: None,
            parts: Vec::new(),
            processes: false,
        }
    }
}

/// **This machine's host name as its kernel reports it**, for [`Options::host_name`]: the doors' one read of it
/// (the CLI's and the desktop's), never [`plan`]'s. A shell does not export its `HOSTNAME`, so an ssh, systemd,
/// cron or desktop-session run's environment names none, while every journald line carries it. Windows always
/// exports `COMPUTERNAME`, which a door's swept environment holds.
///
/// shortcut: Linux's `/proc` only, so a Mac masks its host only through an exported `HOSTNAME`; read
/// `gethostname` if a Mac ever runs a door.
pub fn os_host_name() -> Option<String> {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
    Some(host.trim().to_string()).filter(|h| !h.is_empty())
}

/// One text part a door made, masked like every other text of the bundle.
pub struct Part {
    /// Its file name in the zip: letters, digits, `.`, `_` and `-`, no folder (`health.json`).
    pub name: String,
    /// What it is, for the manifest (`the output of vike-trader config show`).
    pub what: String,
    /// Its text.
    pub text: String,
}

/// Collect the bundle `options` describe into a zip in memory: the file list with every size, the zip's
/// own size, nothing written. A source that cannot be read is warned, recorded in the manifest's
/// `skipped` and left out, never fatal.
///
/// # Errors
/// [`SupportError::PartName`] for a door's part whose name is not a plain file name or is taken;
/// [`SupportError::Zip`] past the zip format's limits.
pub fn plan(options: &Options) -> Result<Plan, SupportError> {
    plan_capped(options, LOG_BUDGET_BYTES, BUNDLE_CAP_BYTES)
}

/// [`plan`] with its budget and its cap handed in, so a test reaches them with small files.
pub(crate) fn plan_capped(o: &Options, budget: u64, cap: u64) -> Result<Plan, SupportError> {
    check_part_names(&o.parts)?;
    let since_ms = o.since.as_millis().min(i64::MAX as u128) as i64;
    let window = (instant(o.now_ms.saturating_sub(since_ms)), instant(o.now_ms));
    let machine: Vec<(String, String)> = o
        .env
        .iter()
        .cloned()
        .chain(o.host_name.iter().map(|host| ("HOSTNAME".to_string(), host.clone())))
        .collect();
    let masker = Masker::new(&o.secret_values, &machine, &o.account_ids, o.keep_addresses);
    let mut zip = Zip { sink: Sink::new(cap), masker };
    let mut manifest = build_manifest(o.now_ms, since_ms, o.build.clone(), &o.env);
    manifest.log_file_level = o.log_file_level.clone();
    manifest.without_journal = o.without_journal;
    manifest.keep_addresses = o.keep_addresses;

    if let Some(note) = &o.note {
        zip.text("note.txt", "the user's own words about what went wrong", note)?;
    }
    for part in &o.parts {
        zip.text(&part.name, &part.what, &part.text)?;
    }
    if let Some(row) = &o.run_profile {
        manifest.profile = Some(capture_profile(row, &mut zip)?);
    }
    // The journal and the transcript before the logs: what `--without journal` drops is measured even when
    // the logs then pass the cap.
    if !o.without_journal
        && let Some(dir) = &o.journal_dir
    {
        manifest.engine_state = if dir.is_dir() {
            journal_segments(dir, o.now_ms, since_ms, &mut zip)?;
            latest_engine_state(dir, &mut zip)?
        } else {
            SupportEngineState::unreachable(Some(dir))
        };
    }
    if !o.without_journal
        && let Some(dir) = &o.transcript_dir
    {
        transcript(dir, o.now_ms, since_ms, window, budget, &mut zip)?;
    }
    if let Some(dir) = &o.log_dir {
        log_slices(dir, window, budget, &mut zip)?;
    }
    if o.processes {
        let what = "vike's own processes and their TCP sockets at the moment of collection, not of \
                    the incident";
        zip.text("processes.txt", what, &processes_text(&manifest.created_utc))?;
    }

    manifest.files = zip.sink.files.clone();
    manifest.skipped = zip.sink.skipped.clone();
    let json = serde_json::to_string_pretty(&manifest).expect("SupportManifest serializes");
    zip.text(
        "manifest.json",
        "the index of this zip: every other file, the window, the build",
        &json,
    )?;
    let (files, bytes, zip_bytes) = zip.sink.finish()?;
    Ok(Plan::new(
        format!("support-{}.zip", utc_stamp_compact(o.now_ms)),
        files,
        bytes,
        zip_bytes,
        o.since,
        cap,
    ))
}

/// Epoch-ms as an instant; a pre-epoch value is the epoch.
fn instant(ms: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

/// An instant as the manifest's UTC text.
fn utc(at: SystemTime) -> String {
    let ms = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    epoch_ms_to_utc_timestamp_ms(i64::try_from(ms).unwrap_or(i64::MAX))
}

/// A door's part names a plain file of the zip's root, once, and none the bundle writes itself.
fn check_part_names(parts: &[Part]) -> Result<(), SupportError> {
    for (i, part) in parts.iter().enumerate() {
        let n = part.name.as_str();
        let plain = !n.is_empty()
            && !n.starts_with('.')
            && n.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
        if !plain || OWN_NAMES.contains(&n) || parts[..i].iter().any(|p| p.name == n) {
            return Err(SupportError::PartName(part.name.clone()));
        }
    }
    Ok(())
}

/// The zip being built, and the masking every text goes through on its way in.
struct Zip {
    sink: Sink,
    masker: Masker,
}

/// The zip in memory and the list of what went in. Past the cap it compresses nothing more.
struct Sink {
    writer: ZipWriter<Counted>,
    written: Rc<Cell<u64>>,
    files: Vec<BundleFile>,
    skipped: Vec<(String, String)>,
    cap: u64,
}

/// The in-memory sink, counting what the writer wrote so each member's zipped size is known.
struct Counted {
    bytes: Vec<u8>,
    written: Rc<Cell<u64>>,
}

impl Write for Counted {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        self.written.set(self.written.get() + buf.len() as u64);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A source, counting what it handed out: a member's size as it went into the zip.
struct Counting<R> {
    inner: R,
    bytes: u64,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }
}

impl Sink {
    fn new(cap: u64) -> Self {
        let written = Rc::new(Cell::new(0));
        let sink = Counted { bytes: Vec::new(), written: Rc::clone(&written) };
        Sink { writer: ZipWriter::new(sink), written, files: Vec::new(), skipped: Vec::new(), cap }
    }

    /// The zip passed the cap: no member added now can bring it back under, so none is compressed.
    fn over(&self) -> bool {
        self.written.get() > self.cap
    }

    /// Deflate `source` in as `file` (its `bytes` the raw size, what the list says when nothing is
    /// compressed any more). The sink is memory, so an I/O failure is the SOURCE's: that file is skipped
    /// and the zip stays whole.
    fn add(&mut self, mut file: BundleFile, source: impl Read) -> Result<(), SupportError> {
        if self.over() {
            self.files.push(file);
            return Ok(());
        }
        let before = self.written.get();
        let mut counted = Counting { inner: source, bytes: 0 };
        match self.writer.add(&file.name, &mut counted, Method::Deflated) {
            Ok(()) => {
                file.bytes = counted.bytes;
                file.zipped_bytes = self.written.get() - before;
                self.files.push(file);
                Ok(())
            }
            Err(ZipError::Io(e)) => {
                self.skip(&file.name, &e);
                Ok(())
            }
            Err(e) => Err(SupportError::Zip(e)),
        }
    }

    fn skip(&mut self, name: &str, why: &dyn std::fmt::Display) {
        tracing::warn!(name, %why, "support: cannot read a source, skipping it");
        self.skipped.push((name.to_string(), why.to_string()));
    }

    /// The files, the zip and its size; past the cap the zip is left unfinished (and empty here) and
    /// the size is where collection stopped.
    fn finish(self) -> Result<(Vec<BundleFile>, Vec<u8>, u64), SupportError> {
        if self.over() {
            return Ok((self.files, Vec::new(), self.written.get()));
        }
        let sink = self.writer.finish().map_err(SupportError::Zip)?;
        let bytes = sink.bytes.len() as u64;
        Ok((self.files, sink.bytes, bytes))
    }
}

impl Zip {
    /// A file's entry before it goes in: its name, what it is, how it is masked and its raw size.
    fn entry(&self, name: &str, what: &str, masked: &str, bytes: u64) -> BundleFile {
        BundleFile {
            name: name.to_string(),
            bytes,
            zipped_bytes: 0,
            what: what.to_string(),
            masked: masked.to_string(),
            truncated: false,
            window: None,
        }
    }

    fn how(&self) -> &'static str {
        if self.masker.keeps_addresses() {
            "secrets masked (by value, name and shape); addresses kept (--keep-addresses)"
        } else {
            "secrets (by value, name and shape) and addresses masked"
        }
    }

    /// Mask `text` (the bundle's one [`Masker`]) and add it as `name`; past the cap, list it unmasked.
    fn text(&mut self, name: &str, what: &str, text: &str) -> Result<(), SupportError> {
        if self.sink.over() {
            let file = self.entry(name, what, self.how(), text.len() as u64);
            return self.sink.add(file, io::empty());
        }
        let masked = self.masker.mask(text);
        self.masked(name, what, &masked)
    }

    /// Add `masked`, a text the bundle's masker already masked, as `name`.
    fn masked(&mut self, name: &str, what: &str, masked: &str) -> Result<(), SupportError> {
        let file = self.entry(name, what, self.how(), masked.len() as u64);
        self.sink.add(file, masked.as_bytes())
    }

    /// Add `lines`, a file cut to its kept span, masked a chunk of whole lines at a time.
    fn lines(
        &mut self,
        name: &str,
        what: &str,
        lines: &[u8],
        window: FileWindow,
    ) -> Result<(), SupportError> {
        let mut file = self.entry(name, what, self.how(), lines.len() as u64);
        file.truncated = window.left_out.is_some();
        file.window = Some(window);
        let source = MaskedLines { rest: lines, masker: &self.masker, chunk: Vec::new(), at: 0 };
        self.sink.add(file, source)
    }
}

/// Lines masked a chunk of whole lines ([`MASK_CHUNK_BYTES`]) at a time, so masking a slice costs one
/// chunk's copies however long the slice is. A chunk ends on a newline, which masking never crosses.
struct MaskedLines<'a> {
    rest: &'a [u8],
    masker: &'a Masker,
    chunk: Vec<u8>,
    at: usize,
}

impl Read for MaskedLines<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.chunk.len() {
            if self.rest.is_empty() {
                return Ok(0);
            }
            let end = self
                .rest
                .get(MASK_CHUNK_BYTES..)
                .and_then(|tail| tail.iter().position(|&c| c == b'\n'))
                .map_or(self.rest.len(), |newline| MASK_CHUNK_BYTES + newline + 1);
            let (chunk, rest) = self.rest.split_at(end);
            self.rest = rest;
            self.chunk = self.masker.mask(&String::from_utf8_lossy(chunk)).into_bytes();
            self.at = 0;
        }
        let n = (self.chunk.len() - self.at).min(buf.len());
        buf[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// `dir`'s regular files whose name `keep` accepts and whose last write overlaps the window
/// ([`select_overlapping`]), sorted by name: `(name, path, length)`.
fn window_files(
    dir: &Path,
    keep: impl Fn(&str) -> bool,
    now_ms: i64,
    since_ms: i64,
) -> io::Result<Vec<(String, PathBuf, u64)>> {
    let mut items = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || !keep(&name) {
            continue;
        }
        items.push(((name, entry.path(), meta.len()), mtime_ms(&meta)));
    }
    let mut files = select_overlapping(&items, now_ms, since_ms);
    files.sort();
    Ok(files)
}

/// mtime as epoch-ms; 0 when pre-epoch or unavailable.
fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The journal's segments whose last write overlaps the window, as they are (binary).
fn journal_segments(
    dir: &Path,
    now_ms: i64,
    since_ms: i64,
    zip: &mut Zip,
) -> Result<(), SupportError> {
    let keep = |n: &str| n.starts_with("journal-") && n.ends_with(".vjl");
    let segments = match window_files(dir, keep, now_ms, since_ms) {
        Ok(s) => s,
        Err(e) => {
            zip.sink.skip("journal/", &e);
            return Ok(());
        }
    };
    for (name, path, len) in segments {
        let member = format!("journal/{name}");
        let file = zip.entry(&member, "a tradehub journal segment", NOT_MASKED_BINARY, len);
        match File::open(&path) {
            Ok(source) => zip.sink.add(file, source)?,
            Err(e) => zip.sink.skip(&member, &e),
        }
    }
    Ok(())
}

/// Every program's log lines of the window, the newest first: every slot and part of every prefix
/// ([`log_files::in_window`], which never takes a slot's `.lock` dotfile), cut to one span
/// ([`newest_first`]).
fn log_slices(
    dir: &Path,
    window: (SystemTime, SystemTime),
    budget: u64,
    zip: &mut Zip,
) -> Result<(), SupportError> {
    let files = match log_files::in_window(dir, None, window.0, window.1) {
        Ok(f) => f,
        Err(e) => {
            zip.sink.skip("logs/", &e);
            return Ok(());
        }
    };
    let files = files
        .into_iter()
        .map(|f| {
            let name =
                f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            (format!("logs/{name}"), f.path, format!("{}'s log lines inside the window", f.prefix))
        })
        .collect();
    newest_first(files, window, budget, log_files::line_time, zip)
}

/// The MCP agent transcript's files whose last write overlaps the window, cut to the window by their
/// records' `ts_ms` and to a span of the newest records ([`newest_first`]), and redacted again by the
/// strict rule (the bundle's [`Masker`]): the transcript redacts by `is_secret`, and a bundle is the
/// strict side.
fn transcript(
    dir: &Path,
    now_ms: i64,
    since_ms: i64,
    window: (SystemTime, SystemTime),
    budget: u64,
    zip: &mut Zip,
) -> Result<(), SupportError> {
    let files = match window_files(dir, |n| n.ends_with(".jsonl"), now_ms, since_ms) {
        Ok(f) => f,
        Err(e) => {
            zip.sink.skip("agent/", &e);
            return Ok(());
        }
    };
    let what = "the MCP agent transcript: what the agent called, redacted again by the strict rule";
    let files =
        files.into_iter().map(|(name, path, _)| (format!("agent/{name}"), path, what.into()));
    newest_first(files.collect(), window, budget, transcript_stamp, zip)
}

/// The instant an MCP transcript record carries, its `ts_ms`. The line is parsed, not matched: the order
/// of its keys is the JSON writer's, and an argument may hold the same words.
fn transcript_stamp(line: &[u8]) -> Option<SystemTime> {
    let record: serde_json::Value = serde_json::from_slice(line).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_millis(record.get("ts_ms")?.as_u64()?))
}

/// One stream of stamped lines (the logs, or the transcript), `files` being `(member, path, what)`: every
/// file's bytes of the window are counted by age, ONE span is kept for all of them, walking back from the
/// window's end until `budget` is spent, and each file's lines in that span go into the zip. A file the
/// span cut says from when to when it was cut ([`FileWindow`]).
fn newest_first(
    files: Vec<(String, PathBuf, String)>,
    (since, until): (SystemTime, SystemTime),
    budget: u64,
    stamp: fn(&[u8]) -> Option<SystemTime>,
    zip: &mut Zip,
) -> Result<(), SupportError> {
    let step =
        (until.duration_since(since).unwrap_or_default() / AGE_STEPS).max(Duration::from_secs(1));
    let (mut ages, mut counted) = (Vec::<u64>::new(), Vec::new());
    for (member, path, what) in files {
        let mut own = Vec::new();
        let read = File::open(&path).and_then(|f| {
            log_files::bytes_by_age(BufReader::new(f), since, until, step, stamp, &mut own)
        });
        match read {
            Ok(()) => {
                if ages.len() < own.len() {
                    ages.resize(own.len(), 0);
                }
                ages.iter_mut().zip(&own).for_each(|(sum, bytes)| *sum += bytes);
                // How many steps back its oldest line of the window lies.
                counted.push((member, path, what, own.len()));
            }
            Err(e) => zip.sink.skip(&member, &e),
        }
    }
    let kept = steps_kept(&ages, budget);
    let from = match step.checked_mul(u32::try_from(kept).unwrap_or(u32::MAX)) {
        Some(back) if kept < ages.len() => {
            until.checked_sub(back).map_or(since, |at| at + Duration::from_nanos(1)).max(since)
        }
        _ => since,
    };
    for (member, path, what, steps) in counted {
        let mut lines = Vec::new();
        let cut = File::open(&path).and_then(|f| {
            log_files::slice(BufReader::new(f), from, until, budget, stamp, &mut lines)
        });
        match cut {
            Ok(_) if lines.is_empty() => {}
            Ok(sliced) => {
                let left_out = if sliced.truncated {
                    // One step of the window held more than the whole budget: `slice`'s bound cut it.
                    Some(format!(
                        "the lines after the first {} from {}: one moment of the window held more \
                         than the whole budget",
                        iec_bytes(budget),
                        utc(from)
                    ))
                } else {
                    (steps > kept).then(|| {
                        format!(
                            "{} to {}: the window's oldest lines; the {} budget went to newer ones",
                            utc(since),
                            utc(from),
                            iec_bytes(budget)
                        )
                    })
                };
                let window =
                    FileWindow { kept_from_utc: utc(from), kept_until_utc: utc(until), left_out };
                zip.lines(&member, &what, &lines, window)?;
            }
            Err(e) => zip.sink.skip(&member, &e),
        }
    }
    Ok(())
}

/// How many steps of `ages` (newest first) fit `budget`, at least one: the newest lines are never all
/// lost, and `slice`'s own bound holds a step that is larger alone.
fn steps_kept(ages: &[u64], budget: u64) -> usize {
    let mut spent = 0u64;
    for (i, bytes) in ages.iter().enumerate() {
        spent = spent.saturating_add(*bytes);
        if spent > budget {
            return i.max(1);
        }
    }
    ages.len()
}

/// The journal's LATEST `Snapshot` → engines + `state_hash`; the full engines go in as
/// `engine_snapshot.json`. Read from the newest `Snapshot` on (the boot restore's read), never the whole
/// journal. No snapshot is `unreachable` (normal before the first one); a read that fails is that too,
/// with the reason in the manifest's `skipped`.
fn latest_engine_state(dir: &Path, zip: &mut Zip) -> Result<SupportEngineState, SupportError> {
    // the bundle's own table: the journal's ids are read into it and said from it, here only
    let sessions = std::sync::Arc::new(OrderSessions::new());
    let records = match Journal::read_from_latest_snap_located(dir, &sessions) {
        Ok((records, _halt)) => records,
        Err(e) => {
            zip.sink.skip("engine_snapshot.json", &e);
            return Ok(SupportEngineState::unreachable(Some(dir)));
        }
    };
    let latest = records.into_iter().rev().find_map(|r| match r {
        JournalRecord::Snapshot { engines, hash, .. } => Some((engines, hash)),
        _ => None,
    });
    let Some((engines, hash)) = latest else {
        return Ok(SupportEngineState::unreachable(Some(dir)));
    };
    let recomputed = with_order_table(&sessions, || {
        let now = state_hash(&engines);
        // a `Snapshot` a build before journal format 50 wrote recorded its hash in that build's words
        let before = state_hash_before_commission_names(&engines);
        if now != hash && before == hash { before } else { now }
    });
    let summaries: Vec<SupportEngineSummary> = engines
        .iter()
        .map(|e| SupportEngineSummary {
            venue: e.venue.word().to_owned(),
            symbol: e.symbol.to_string(),
            // The orders the engine's registry held: the journal `Snapshot` leaves its ended ones out and counts them.
            orders: e.registry.len() + e.ended_orders_left_out as usize,
            positions: e.account.positions.len(),
        })
        .collect();
    let archive = "engine_snapshot.json";
    let mut snapshot_archive = None;
    if let Ok(json) = with_order_table(&sessions, || serde_json::to_string_pretty(&engines)) {
        zip.text(archive, "the engines of the journal's latest snapshot", &json)?;
        snapshot_archive = Some(archive.to_string());
    }
    Ok(SupportEngineState {
        reachable: true,
        journal_dir: Some(dir.display().to_string()),
        state_hash_stored: Some(hash),
        state_hash_hex: Some(format!("{hash:016x}")),
        state_hash_recomputed: Some(recomputed),
        engine_count: summaries.len(),
        engines: summaries,
        snapshot_archive,
    })
}

/// The active `run` row's rendered body: masked into the zip as `profile.toml`, hashed
/// ([`fnv1a64_hex`](vike_utility::fnv::fnv1a64_hex)) AS MASKED, so the hash beside the masked copy is no
/// oracle for a masked value, and whether it validates as a [`vike_config::ProfileRun`]. An unreadable
/// store is `loaded: false`, with the reason.
fn capture_profile(
    src: &Result<SupportProfileRunRow, String>,
    zip: &mut Zip,
) -> Result<SupportProfile, SupportError> {
    Ok(match src {
        Ok(row) => {
            let archive = "profile.toml";
            let masked = zip.masker.mask(&row.toml);
            zip.masked(archive, "the active run profile row, rendered to TOML", &masked)?;
            let parsed = vike_config::ProfileRun::from_toml_str(&row.toml);
            SupportProfile {
                row: row.name.clone(),
                loaded: true,
                valid: parsed.is_ok(),
                sha_fnv1a64: Some(vike_utility::fnv::fnv1a64_hex(masked.as_bytes())),
                archive_name: Some(archive.to_string()),
                error: parsed.err().map(|e| e.to_string()),
            }
        }
        Err(e) => SupportProfile {
            row: String::new(),
            loaded: false,
            valid: false,
            sha_fnv1a64: None,
            archive_name: None,
            error: Some(e.clone()),
        },
    })
}
