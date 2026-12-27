//! **The venues' KEPT instrument lists: the file, its one reader, and this process's read of them.**
//!
//! A venue's list lives in ONE place, `<project>/instruments/<venue>.json`
//! (`vike_paths::state_path::PROJECT_INSTRUMENTS_DIR`), and the datahub is its only writer: the operator's refresh
//! writes it whole, and the daily update and a detected change write only its differences beside it (below)
//! (`crates/vike-datahub/src/instrument_lists.rs`; the owner's ruling of 2026-11-12, `docs/decisions/0062`'s
//! amendments, decision 0337). [`VenueInstrumentList`] is the file's body and a row of the datahub's
//! `InstrumentLists` reply; [`read_kept_list`] is the ONE reader of it, here at the bottom of the graph so the datahub,
//! the tradehub, the gatewayhub's bridges and the CLI read it alike.
//!
//! # Numbers on disk (the owner's rule of 2026-12-19), the words beside them for a person
//!
//! The list is written as MSGPACK, `<venue>.msgpack` ([`kept_msgpack_file`], [`kept_list_bytes`]): every coded value
//! (the contract and its tags, the asset class, the margining, the option kind, the venue) is its NUMBER, the
//! `vike_model::lease_codes` binary form. The JSON `<venue>.json` ([`kept_file`]) is the same list in WORDS, the form
//! a person reads and decides from (the owner, 2026-12-26: it stays), and the datahub writes it beside the msgpack,
//! first, so a build downgraded past this one reads a current list too.
//! [`read_kept_list`] reads the msgpack, and the JSON only when there is no msgpack file or it does not read (a code a
//! newer build appended: the JSON keeps its row-by-row read). The datahub's start writes the msgpack again from a JSON
//! file NEWER than it (a list an older build wrote, refreshed by a downgraded one, or edited by hand), and keeps the
//! JSON as it is (`crates/vike-datahub/src/instrument_lists.rs`'s `number_kept_lists`). The JSON is not a transition
//! file: do not drop it (the owner, 2026-12-26).
//!
//! # The DIFFERENCES beside a list (decision 0337)
//!
//! Beside the whole list, `<venue>.changes.msgpack` ([`kept_changes_file`]) holds the venue's DIFFERENCES since that
//! list was written whole ([`KeptListChanges`]): rows that changed or are new, and the names the venue no longer lists.
//! The daily update and a detected change write only these, so a list of tens of thousands of rows (polymarket's) is
//! never rewritten for one row; the operator's refresh writes the list whole. [`read_kept_list`] folds them over the
//! list, so every reader sees one list and none reads the file of differences itself. They apply to the list they were
//! written over only: a list written whole since (another `refreshed_ms`) makes them stale, and they are read as none.
//! [`kept_file_stamp`] stamps both files, so a reader that keeps a parse reads again when either moves.
//!
//! # This process's read ([`use_kept_lists`], [`kept_list`])
//!
//! A composition root that holds a project hands its `instruments/` folder in once; a library then asks
//! [`kept_list`] for a venue's rows wherever it would otherwise have read a symbol's NAME (bybit's book, decision C4
//! of the 2026-11-13 "remove all hardcoded symbols" package). A venue's list is read at its first ask; from then on
//! the refresher thread `use_kept_lists` starts looks at its file each [`KEPT_LIST_REREAD`] and swaps new rows in whole
//! only when the file's bytes changed, so a list the datahub refreshed counts within that, no ask ever reads a file or
//! waits on a parse, and an unchanged list keeps what was worked out over it (the respell answers). A process that
//! installed no folder (a test, a tool with no project) holds no list: every lookup misses, and each reader says what
//! it does then.

use std::collections::HashMap;
use std::hash::Hasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use vike_model::Instrument;

/// **One venue's FETCHED list as the datahub KEEPS it**: the body of `<project>/instruments/<venue>.json` and a row
/// of the datahub's `InstrumentLists` reply (`vike_datahub_client::catalog::InstrumentListsReply`). The datahub is
/// its only writer. A failed or empty answer keeps the list and says why in [`Self::last_error`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct VenueInstrumentList {
    /// The roster slug.
    // Its venue's code on a binary wire, the word in JSON and the kept file (`vike_model::venues::venue_coded::text`).
    #[serde(with = "vike_model::venues::venue_coded::text")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
    pub venue: String,
    /// When the kept list was fetched, epoch ms; `None` until the first success.
    pub refreshed_ms: Option<i64>,
    /// The kept list hit the catalog's instrument cap (`vike_datahub_client::catalog::CATALOG_MAX_INSTRUMENTS`).
    #[serde(default)]
    pub truncated: bool,
    /// Why the LAST attempt kept the old list (a failure, or an empty answer over a list); `None` when it replaced it.
    #[serde(default)]
    pub last_error: Option<String>,
    /// When the last attempt ran, epoch ms.
    #[serde(default)]
    pub last_try_ms: Option<i64>,
    /// The kept list.
    pub instruments: Vec<Instrument>,
    /// The `raw_symbol`s of [`Self::instruments`] the operator added BY HAND (the datahub's
    /// `vike_datahub_client::proto::Request::OperatorInstruments`), folded in by the datahub where the venue's own
    /// listing has no row of that name; every other row is the venue's. Absent on the wire when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_by_operator: Vec<String>,
}

/// `<dir>/<venue>.json`, a venue's kept list in WORDS, the form a person reads: written beside [`kept_msgpack_file`]
/// and read when that is missing or does not read, or when it is newer (a hand edit; the module doc).
#[must_use]
pub fn kept_file(dir: &Path, venue: &str) -> PathBuf {
    dir.join(format!("{venue}.json"))
}

/// `<dir>/<venue>.msgpack`, a venue's kept list's file in NUMBERS: what the datahub writes and [`read_kept_list`] reads
/// first ([`kept_list_bytes`]).
#[must_use]
pub fn kept_msgpack_file(dir: &Path, venue: &str) -> PathBuf {
    dir.join(format!("{venue}.msgpack"))
}

/// **`list` as its two files' bytes, `(msgpack, json)`, the msgpack READ BACK**: decoded again it must write the very
/// JSON `list` writes, so a msgpack file never answers other than the words written beside it. The msgpack is
/// `rmp_serde`'s named form, every coded value its number.
///
/// # Errors
/// `list` does not write, or its msgpack does not read back as it: neither file is to be written.
pub fn kept_list_bytes(list: &VenueInstrumentList) -> Result<(Vec<u8>, Vec<u8>), String> {
    let venue = &list.venue;
    let failed =
        |e: &dyn std::fmt::Display| format!("the kept list of `{venue}` was not written: {e}");
    let json = serde_json::to_vec(list).map_err(|e| failed(&e))?;
    let msgpack = rmp_serde::to_vec_named(list).map_err(|e| failed(&e))?;
    let back: VenueInstrumentList = rmp_serde::from_slice(&msgpack).map_err(|e| failed(&e))?;
    if serde_json::to_vec(&back).map_err(|e| failed(&e))? != json {
        return Err(failed(&"its msgpack does not read back as the list"));
    }
    Ok((msgpack, json))
}

/// `<dir>/<venue>.changes.msgpack`, the venue's DIFFERENCES from its whole list ([`KeptListChanges`], the module doc).
#[must_use]
pub fn kept_changes_file(dir: &Path, venue: &str) -> PathBuf {
    dir.join(format!("{venue}.changes.msgpack"))
}

/// **A venue's DIFFERENCES from its kept list** (decision 0337): the body of [`kept_changes_file`], written by the
/// datahub alone (the daily update and a detected change write only these; the operator's refresh writes the list
/// whole) and folded over the list by [`read_kept_list`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KeptListChanges {
    /// The `refreshed_ms` of the whole list these differences were written over. A list written whole since states
    /// another, and the differences are then stale and read as none: a whole write never needs to delete them.
    pub base_refreshed_ms: Option<i64>,
    /// The rows that differ from the whole list or are not in it, the latest of each `(venue, raw_symbol)`.
    pub rows: Vec<Instrument>,
    /// The `raw_symbol`s of the list's venue that the venue no longer lists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delisted: Vec<String>,
}

impl KeptListChanges {
    /// No difference at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.delisted.is_empty()
    }

    /// How many differences: the rows and the delisted names.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len() + self.delisted.len()
    }

    /// **`later` over these**: a later row replaces the earlier of its key and takes it off the delisted names; a later
    /// delisted name drops the row of its key. The base is `later`'s.
    pub fn merge(&mut self, later: KeptListChanges) {
        self.base_refreshed_ms = later.base_refreshed_ms;
        for row in later.rows {
            self.delisted.retain(|name| *name != row.raw_symbol);
            match self.rows.iter_mut().find(|r| same_row_key(r, &row)) {
                Some(kept) => *kept = row,
                None => self.rows.push(row),
            }
        }
        for name in later.delisted {
            self.rows.retain(|r| r.raw_symbol != name);
            if !self.delisted.contains(&name) {
                self.delisted.push(name);
            }
        }
    }

    /// **These differences folded over `list`**: a row replaces the row of its key where it stands, a new one is
    /// appended, and a delisted name takes the rows of `list`'s venue of that name out. `list` is left as it is when the
    /// differences were written over another whole list (`base_refreshed_ms`).
    #[must_use]
    pub fn folded_over(&self, mut list: VenueInstrumentList) -> VenueInstrumentList {
        if self.base_refreshed_ms != list.refreshed_ms {
            return list;
        }
        for row in &self.rows {
            match list.instruments.iter_mut().find(|r| same_row_key(r, row)) {
                Some(kept) => *kept = row.clone(),
                None => list.instruments.push(row.clone()),
            }
        }
        let venue = list.venue.clone();
        list.instruments
            .retain(|row| row.venue.word() != venue || !self.delisted.contains(&row.raw_symbol));
        list
    }
}

/// Two rows of one instrument: the same venue and the same own name.
fn same_row_key(a: &Instrument, b: &Instrument) -> bool {
    a.venue == b.venue && a.raw_symbol == b.raw_symbol
}

/// **What `fetched` (a fresh listing, its rows prepared as a whole write would write them) differs by from `kept`**
/// (decision 0337's daily update): every fetched row that is not in `kept` or differs from its row there (any field: the
/// grid, the contract, the naming), and the name of every row of `venue` in `kept` that `fetched` no longer lists. The
/// base is left `None` for the writer to state. An operator's own row is the caller's to keep in `fetched`, or it reads
/// as delisted.
#[must_use]
pub fn kept_list_diff(venue: &str, kept: &[Instrument], fetched: &[Instrument]) -> KeptListChanges {
    // Indexed by row key, so polymarket's tens of thousands of rows are diffed in one pass, not one per row.
    let kept_at = rows_by_key(kept);
    let fetched_at = rows_by_key(fetched);
    let rows = fetched
        .iter()
        .filter(|row| kept_at.get(&(row.venue, row.raw_symbol.as_str())) != Some(row))
        .cloned()
        .collect();
    let delisted = kept
        .iter()
        .filter(|row| {
            row.venue.word() == venue
                && !fetched_at.contains_key(&(row.venue, row.raw_symbol.as_str()))
        })
        .map(|row| row.raw_symbol.clone())
        .collect();
    KeptListChanges { base_refreshed_ms: None, rows, delisted }
}

/// Each row of `rows` by its key ([`same_row_key`]'s), the FIRST of a key where two share one.
fn rows_by_key(rows: &[Instrument]) -> HashMap<(vike_model::Venue, &str), &Instrument> {
    let mut at = HashMap::with_capacity(rows.len());
    for row in rows {
        at.entry((row.venue, row.raw_symbol.as_str())).or_insert(row);
    }
    at
}

/// **`changes` as their file's bytes** ([`kept_changes_file`]): `rmp_serde`'s named form, every coded value its number
/// (the list's own form, [`kept_list_bytes`]), READ BACK before they are handed out, so a file is never written that
/// [`read_kept_changes`] would not read as `changes`.
///
/// # Errors
/// `changes` does not write, or its bytes do not read back as it: the file is not to be written.
pub fn kept_changes_bytes(changes: &KeptListChanges) -> Result<Vec<u8>, String> {
    let failed =
        |e: &dyn std::fmt::Display| format!("the list's differences were not written: {e}");
    let bytes = rmp_serde::to_vec_named(changes).map_err(|e| failed(&e))?;
    let back: KeptListChanges = rmp_serde::from_slice(&bytes).map_err(|e| failed(&e))?;
    // compared as their words, as `kept_list_bytes` compares a list: a float that is no number never equals itself
    let words = |c: &KeptListChanges| serde_json::to_vec(c).map_err(|e| failed(&e));
    if words(&back)? != words(changes)? {
        return Err(failed(&"their msgpack does not read back as them"));
    }
    Ok(bytes)
}

/// **The read of a venue's differences** ([`kept_changes_file`]), `None` when there is no file. A file that exists and
/// does not read is an ERROR naming it, read as none: the list is read without it until the datahub writes it again.
#[must_use]
pub fn read_kept_changes(dir: &Path, venue: &str) -> Option<KeptListChanges> {
    parse_kept_changes(
        dir,
        venue,
        vike_utility::atomic_file::read_if_present(&kept_changes_file(dir, venue)),
    )
}

/// [`read_kept_changes`] over a read already made.
fn parse_kept_changes(
    dir: &Path,
    venue: &str,
    read: io::Result<Option<Vec<u8>>>,
) -> Option<KeptListChanges> {
    let failure = match read {
        Ok(None) => return None,
        Ok(Some(bytes)) => match rmp_serde::from_slice(&bytes) {
            Ok(changes) => return Some(changes),
            Err(e) => e.to_string(),
        },
        Err(e) => e.to_string(),
    };
    tracing::error!(
        path = %kept_changes_file(dir, venue).display(),
        error = %failure,
        "the instrument list's differences exist and cannot be read, so the list is read without them: refresh it \
         (`vike-trader data catalog refresh --venue {venue}`)"
    );
    None
}

/// The length and modification time of one file.
type FileStamp = (u64, Option<SystemTime>);

/// **What a reader that keeps a parse of `venue`'s list compares to read it again** ([`kept_file_stamp`]): the stamp of
/// the file the whole list is read from, and of the file of its differences.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeptFileStamp {
    list: FileStamp,
    changes: Option<FileStamp>,
}

impl KeptFileStamp {
    /// **When the list's answer last moved**: the newer of its file's and its differences' modification times (`None`
    /// when neither states one): what a reader that acts when a list moved compares.
    #[must_use]
    pub fn written(&self) -> Option<SystemTime> {
        self.list.1.max(self.changes.and_then(|(_, at)| at))
    }
}

/// The length and modification time of the files [`read_kept_list`] reads `venue`'s list from under `dir`: its msgpack
/// file, else its JSON one, and the file of its differences ([`kept_changes_file`]); `None` when no list file is there.
/// What a reader that keeps a parse compares to read it again.
#[must_use]
pub fn kept_file_stamp(dir: &Path, venue: &str) -> Option<KeptFileStamp> {
    let meta = |path: PathBuf| std::fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()));
    let list = meta(kept_msgpack_file(dir, venue)).or_else(|| meta(kept_file(dir, venue)))?;
    Some(KeptFileStamp { list, changes: meta(kept_changes_file(dir, venue)) })
}

/// **The kept list of `venue` under `dir`** (`<project>/instruments`), or `None` when there is none: the whole list
/// with its differences folded over it ([`KeptListChanges::folded_over`]). The ONE reader of the files the datahub
/// writes: the msgpack, else the JSON (the module doc). A file that exists and cannot be read or
/// does not parse is an ERROR naming it, and read as none: the operator's next refresh replaces it, and it holds
/// nothing a fetch cannot bring back (the operator's own rows are the settings database's). A JSON file whose list
/// reads and one of whose ROWS does not (a field a newer build types) loses that row alone, each said at `error` with
/// the same cure ([`parse_kept_json`]'s row-by-row read). It is NOT set aside: every process reads this file, the
/// datahub alone writes it, and a reader moving it would take a list that failed one read away from every other
/// process until a refresh.
#[must_use]
pub fn read_kept_list(dir: &Path, venue: &str) -> Option<VenueInstrumentList> {
    let list = read_kept_list_whole(dir, venue)?;
    Some(match read_kept_changes(dir, venue) {
        Some(changes) => changes.folded_over(list),
        None => list,
    })
}

/// **The WHOLE list of `venue` alone**, its differences not folded: what the datahub writes differences over. Every
/// other reader reads [`read_kept_list`].
#[must_use]
pub fn read_kept_list_whole(dir: &Path, venue: &str) -> Option<VenueInstrumentList> {
    let (msgpack, read) = read_kept_bytes(dir, venue);
    parse_kept_list(dir, venue, msgpack, read)
}

/// **`venue`'s list from its JSON file alone** ([`kept_file`]), whatever the msgpack beside it holds: what the
/// datahub's start writes a newer JSON file's msgpack from.
#[must_use]
pub fn read_kept_json(dir: &Path, venue: &str) -> Option<VenueInstrumentList> {
    let path = kept_file(dir, venue);
    parse_kept_json(&path, venue, vike_utility::atomic_file::read_if_present(&path))
}

/// The bytes [`read_kept_list`] reads `venue`'s list from under `dir`, and whether they are msgpack: its msgpack
/// file's, else, only when that file is missing, its JSON file's.
fn read_kept_bytes(dir: &Path, venue: &str) -> (bool, io::Result<Option<Vec<u8>>>) {
    match vike_utility::atomic_file::read_if_present(&kept_msgpack_file(dir, venue)) {
        Ok(None) => (false, vike_utility::atomic_file::read_if_present(&kept_file(dir, venue))),
        read => (true, read),
    }
}

/// [`read_kept_list`] over a read already made ([`read_kept_bytes`]: a look hashes the bytes first). Msgpack bytes
/// that do not read are an ERROR naming the file, and the JSON file answers in their place.
fn parse_kept_list(
    dir: &Path,
    venue: &str,
    msgpack: bool,
    read: io::Result<Option<Vec<u8>>>,
) -> Option<VenueInstrumentList> {
    if !msgpack {
        return parse_kept_json(&kept_file(dir, venue), venue, read);
    }
    let failure = match read {
        Ok(Some(bytes)) => match rmp_serde::from_slice(&bytes) {
            Ok(list) => return Some(list),
            Err(e) => e.to_string(),
        },
        Ok(None) => return read_kept_json(dir, venue),
        Err(e) => e.to_string(),
    };
    tracing::error!(
        path = %kept_msgpack_file(dir, venue).display(),
        error = %failure,
        "the instrument list exists and cannot be read, so its JSON copy beside it is read: refresh it \
         (`vike-trader data catalog refresh --venue {venue}`)"
    );
    read_kept_json(dir, venue)
}

/// The JSON file's read at `path` already made. The whole-file parse is the fast path; when it fails the file is read
/// again ROW BY ROW ([`kept_rows_one_by_one`]), so one row a newer build no longer reads costs that row, not the
/// venue's list.
fn parse_kept_json(
    path: &Path,
    venue: &str,
    read: io::Result<Option<Vec<u8>>>,
) -> Option<VenueInstrumentList> {
    let failure = match read {
        Ok(None) => return None,
        Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
            Ok(list) => return Some(list),
            Err(e) => match kept_rows_one_by_one(path, venue, &bytes) {
                Some(list) => return Some(list),
                None => e.to_string(),
            },
        },
        Err(e) => e.to_string(),
    };
    tracing::error!(
        path = %path.display(),
        error = %failure,
        "the instrument list exists and cannot be read, so this venue has none: refresh it \
         (`vike-trader data catalog refresh --venue {venue}`)"
    );
    None
}

/// **A kept list whose whole-file parse failed, read again row by row** (`vike_model::read_instrument_rows`): the list's
/// other fields read strictly as before, so a broken header (or an `instruments` that is no array) is still `None`, the
/// whole-file error [`parse_kept_list`] says; each row that does not read is left out with one error naming the file,
/// the venue, the row, the reason and the cure, and every other row is kept.
fn kept_rows_one_by_one(path: &Path, venue: &str, bytes: &[u8]) -> Option<VenueInstrumentList> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let rows = value
        .as_object_mut()?
        .insert("instruments".into(), serde_json::Value::Array(Vec::new()))?;
    let mut list: VenueInstrumentList = serde_json::from_value(value).ok()?;
    let (instruments, unread) = vike_model::read_instrument_rows(rows);
    if unread.iter().any(|row| row.index.is_none()) {
        return None;
    }
    for row in &unread {
        tracing::error!(
            path = %path.display(),
            venue,
            row = %row,
            "a row of the kept instrument list does not read, so it is left out and the rest of the list is kept: \
             refresh it (`vike-trader data catalog refresh --venue {venue}`)"
        );
    }
    list.instruments = instruments;
    Some(list)
}

/// Every kept list under `dir`, in roster order.
#[must_use]
pub fn read_kept_lists(dir: &Path) -> Vec<VenueInstrumentList> {
    vike_model::VENUES.iter().filter_map(|v| read_kept_list(dir, v)).collect()
}

/// **The kept rows a process judging a market's closed time reads**: those of every venue whose row can name a
/// session class (`crate::session_venue`: alpaca and the FX-week brokers), from `dir` (`<project>/instruments`).
/// Empty with no `dir` (no project) or no list: every symbol's class is then unknown (`crate::session_class_of`).
/// Read whole each call: the files are small, and a list the datahub fetched after this process started is read at
/// its next use.
#[must_use]
pub fn read_session_rows(dir: Option<&Path>) -> Vec<Instrument> {
    let Some(dir) = dir else { return Vec::new() };
    vike_model::VENUES
        .iter()
        .filter(|v| crate::session_venue(v))
        .filter_map(|v| read_kept_list(dir, v))
        .flat_map(|list| list.instruments)
        .collect()
}

/// How often this process's refresher looks at each venue's file it has read ([`use_kept_lists`]): a minute. A list
/// changes when the operator refreshes it or the datahub writes a difference beside it, and either counts here within
/// the minute.
pub const KEPT_LIST_REREAD: Duration = Duration::from_secs(60);

/// The folder [`use_kept_lists`] installed, and each venue's rows as last looked at.
struct KeptLists {
    dir: PathBuf,
    read: Mutex<HashMap<String, KeptRead>>,
    /// Held across one look at a file ([`KeptLists::refresh`]), so an older read never lands over a newer one. A
    /// reader's ask never takes it: it takes `read`, which no file read or parse is done under.
    looking: Mutex<()>,
}

/// One venue's files as last looked at: their lengths and modification times, a hash of their bytes (`None`: no list
/// file), and its rows (`None`: no list).
struct KeptRead {
    stamp: Option<KeptFileStamp>,
    hash: Option<u64>,
    rows: Option<Arc<KeptRows>>,
}

impl KeptLists {
    fn new(dir: PathBuf) -> Self {
        Self { dir, read: Mutex::default(), looking: Mutex::default() }
    }

    /// **`venue`'s rows as last looked at**, reading no file but at the venue's FIRST ask (a cold path: an adapter's
    /// start, a mount), which [`Self::refresh`] answers; the refresher looks at it from then on.
    fn rows(&self, venue: &str) -> Option<Arc<KeptRows>> {
        if let Some(last) = lock(&self.read).get(venue) {
            return last.rows.clone();
        }
        self.refresh(venue)
    }

    /// **Look at `venue`'s file and replace its rows only when its BYTES changed**: its length and modification time,
    /// its bytes (hashed) only when those moved, and a parse only when the hash moved too, so an unchanged list keeps
    /// its `KeptRows` (the maps and the respell answers with it). New rows are swapped in whole: a reader holds the old
    /// rows or the new, never a mix. ⚠ A file put back with its old length AND time is not seen; the datahub writes
    /// through a rename, which moves the time.
    fn refresh(&self, venue: &str) -> Option<Arc<KeptRows>> {
        let _one = lock(&self.looking);
        // The stamp BEFORE the bytes: a write between the two moves the stamp again, so the next look reads it.
        let stamp = kept_file_stamp(&self.dir, venue);
        let last = lock(&self.read).get(venue).map(|r| (r.stamp, r.hash, r.rows.clone()));
        if let Some((was, _, rows)) = &last
            && *was == stamp
        {
            return rows.clone();
        }
        let (msgpack, bytes) = read_kept_bytes(&self.dir, venue);
        let changes =
            vike_utility::atomic_file::read_if_present(&kept_changes_file(&self.dir, venue));
        let hash = bytes.as_ref().ok().and_then(Option::as_deref).map(|list| {
            hash_of(list, changes.as_ref().ok().and_then(Option::as_deref).unwrap_or_default())
        });
        let rows = match last {
            Some((_, was, rows)) if hash.is_some() && was == hash => rows,
            _ => parse_kept_list(&self.dir, venue, msgpack, bytes).map(|list| {
                let list = match parse_kept_changes(&self.dir, venue, changes) {
                    Some(changes) => changes.folded_over(list),
                    None => list,
                };
                Arc::new(KeptRows::of(venue, Arc::new(list.instruments)))
            }),
        };
        lock(&self.read).insert(venue.to_string(), KeptRead { stamp, hash, rows: rows.clone() });
        moved();
        rows
    }

    /// One look at the file of every venue this process has asked for ([`Self::refresh`]): the refresher's tick.
    fn refresh_all(&self) {
        let venues: Vec<String> = lock(&self.read).keys().cloned().collect();
        for venue in venues {
            let _ = self.refresh(&venue);
        }
    }
}

/// The hash a look compares a list's bytes and its differences' bytes by.
fn hash_of(list: &[u8], changes: &[u8]) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    hasher.write(list);
    hasher.write_u8(0xff);
    hasher.write(changes);
    hasher.finish()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// **One venue's kept rows as this process holds them, and the maps of their STORED names**, built once per read of
/// the file (or per hold): a lookup reads them and spells nothing (the owner's ruling «Б», 2026-11-16).
struct KeptRows {
    rows: Arc<Vec<Instrument>>,
    /// Each stored user name of a row of the venue, ASCII upper case, to the indexes of the rows that store it.
    by_user: HashMap<String, Vec<usize>>,
    /// Each row's own name (`raw_symbol`) to the user name it stores.
    user_of_raw: HashMap<String, String>,
    /// Every row of the venue stores its naming; a file written before names were stored does not.
    named: bool,
    /// [`crate::respelled_symbol`]'s answer per name AS WRITTEN, worked out at its first ask over these rows
    /// ([`KeptRows::respelled`]): a gatewayhub lease asks it on every submit, and the scan is linear in the list.
    respelled: Mutex<HashMap<String, Option<String>>>,
}

/// The most names [`KeptRows::respelled`] keeps an answer for: past it the memo starts again, so a client that sends
/// ever new names cannot grow it without bound.
const RESPELLED_MEMO_MAX: usize = 4096;

impl KeptRows {
    /// The maps of `rows`' stored names on `venue`.
    fn of(venue: &str, rows: Arc<Vec<Instrument>>) -> Self {
        let mut by_user: HashMap<String, Vec<usize>> = HashMap::new();
        let mut user_of_raw = HashMap::new();
        for (at, row) in rows.iter().enumerate().filter(|(_, row)| row.venue.word() == venue) {
            if let Ok(user) = crate::user_name_of_row(row) {
                by_user.entry(user.to_ascii_uppercase()).or_default().push(at);
                user_of_raw.insert(row.raw_symbol.clone(), user);
            }
        }
        let named = rows.iter().all(|row| row.venue.word() != venue || row.naming.is_some());
        Self { rows, by_user, user_of_raw, named, respelled: Mutex::default() }
    }

    /// [`crate::respelled_symbol`] of `raw` over these rows: the scan (`crate::venue_symbol`'s `respelled_in`) at the
    /// first ask, then the kept answer until the rows change (a changed file or a new hold makes a new `KeptRows`, an
    /// empty memo). ⚠ Sound only while that scan answers from `(venue, raw, rows)` alone.
    fn respelled(&self, venue: &str, raw: &str) -> Option<String> {
        let mut memo = lock(&self.respelled);
        if let Some(answer) = memo.get(raw) {
            return answer.clone();
        }
        let answer = crate::venue_symbol::respelled_in(venue, raw, &self.rows);
        if memo.len() >= RESPELLED_MEMO_MAX {
            memo.clear();
        }
        memo.insert(raw.to_string(), answer.clone());
        answer
    }

    /// The one row whose stored user name is `user` (ASCII case and blanks ignored), off the map; else
    /// `crate::kept_row_of_user_name`'s words for why there is none (no row, two, a list that predates names).
    fn row_of_user(&self, venue: &str, user: &str) -> Result<&Instrument, String> {
        match self.by_user.get(&user.trim().to_ascii_uppercase()).map(Vec::as_slice) {
            Some([at]) if self.named => Ok(&self.rows[*at]),
            _ => crate::kept_row_of_user_name(&self.rows, venue, user),
        }
    }
}

static KEPT: OnceLock<KeptLists> = OnceLock::new();

/// [`kept_lists_generation`]'s number.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// **A number that moves AFTER every change of what this process's kept lists answer**, for any venue: a held list
/// ([`hold_kept_list`]), a file read or looked at again, the folder installed ([`use_kept_lists`]). A reader that keeps an
/// answer worked out over the rows (the gatewayhub's per-symbol order facts) reads it BEFORE it works the answer out and
/// works it out again once it has moved; compared for equality only. It also moves when a look finds the same bytes
/// under a new time, which costs such a reader one more working out and never a stale answer.
#[must_use]
pub fn kept_lists_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// After the rows a reader may see changed: never before, or a reader could keep an old answer under the new number.
fn moved() {
    GENERATION.fetch_add(1, Ordering::Release);
}

/// **Read this process's kept lists from `dir`** (`<project>/instruments`,
/// `vike_paths::state_path::instruments_dir_beside` over the booted settings directory). Called once by a
/// composition root that holds a project; the first call wins, and starts the refresher (`kept-lists`), which looks at
/// every venue's file this process has asked for each [`KEPT_LIST_REREAD`], off every reader's path.
pub fn use_kept_lists(dir: PathBuf) {
    if KEPT.set(KeptLists::new(dir)).is_err() {
        return;
    }
    moved();
    if let Err(e) = std::thread::Builder::new().name("kept-lists".into()).spawn(refresh_forever) {
        tracing::error!(
            error = %e,
            "the kept lists' refresher did not start: a venue's list is read at its first ask, and again only by a \
             cold start's read now"
        );
    }
}

/// The refresher's loop: a look at every list this process has asked for, each [`KEPT_LIST_REREAD`].
fn refresh_forever() {
    loop {
        std::thread::sleep(KEPT_LIST_REREAD);
        if let Some(kept) = KEPT.get() {
            kept.refresh_all();
        }
    }
}

/// Rows held for a venue in place of its file ([`hold_kept_list`]): a process that reads no folder (a test).
fn held() -> &'static Mutex<HashMap<String, Arc<KeptRows>>> {
    static HELD: OnceLock<Mutex<HashMap<String, Arc<KeptRows>>>> = OnceLock::new();
    HELD.get_or_init(Mutex::default)
}

/// **Hold `rows` as `venue`'s kept list in this process**, in place of its file: what a test hands the readers of
/// [`kept_list`] (a process that reads no folder). Replaces the venue's last held rows. A test is a writer too: each
/// row that stores no naming is spelled as the datahub's write spells it (`crate::spelled`).
pub fn hold_kept_list(venue: &str, rows: Vec<Instrument>) {
    let rows = KeptRows::of(venue, Arc::new(crate::spelled(rows)));
    lock(held()).insert(venue.to_string(), Arc::new(rows));
    moved();
}

/// **`venue`'s kept rows as this process reads them**: the rows [`hold_kept_list`] held, else the installed folder's
/// file ([`use_kept_lists`]), or `None` when neither holds the venue's list. A file is read at the venue's first ask;
/// after it the refresher swaps in new rows when the file changed (within [`KEPT_LIST_REREAD`]), so an ask reads no
/// file and waits on no parse.
#[must_use]
pub fn kept_list(venue: &str) -> Option<Arc<Vec<Instrument>>> {
    read_kept(venue).map(|kept| Arc::clone(&kept.rows))
}

/// **[`kept_list`] with its file looked at NOW**, whatever the refresher last saw: its length and time, its bytes when
/// those moved, and new rows only when the bytes changed. For a COLD path that must see a list the datahub has just
/// refreshed (an account's start, asked again because its venue's list was refreshed: `vike-tradehub`'s account
/// watcher), never a per-order one.
#[must_use]
pub fn kept_list_now(venue: &str) -> Option<Arc<Vec<Instrument>>> {
    if let Some(rows) = lock(held()).get(venue) {
        return Some(Arc::clone(&rows.rows));
    }
    KEPT.get()?.refresh(venue).map(|kept| Arc::clone(&kept.rows))
}

/// [`kept_list`]'s body: the held rows, else the installed folder's rows as last looked at, with the maps of their
/// stored names.
fn read_kept(venue: &str) -> Option<Arc<KeptRows>> {
    if let Some(rows) = lock(held()).get(venue) {
        return Some(Arc::clone(rows));
    }
    KEPT.get()?.rows(venue)
}

/// **The kept row of the USER name `symbol` on `venue` as this process reads them** (decision 0290): the one row of
/// [`kept_list`] whose STORED user name it is, ignoring ASCII case, read off the map built when the list was read; or
/// `None` when no list is held, it carries no such row, or two, or it predates stored names. What a reader of an
/// engine's, an order's or a fill's symbol asks instead of reading the NAME (a paper book's quote and unit, a mount's
/// money, a commission lane): bybit's `BTCUSDT.P` is the perpetual's row and `BTCUSDT` the spot pair's (audit flag BYB-7).
#[must_use]
pub fn kept_row_of(venue: &str, symbol: &str) -> Option<Instrument> {
    read_kept(venue)?.row_of_user(venue, symbol).ok().cloned()
}

/// [`crate::respelled_symbol`] over this process's kept list of `venue` ([`kept_list`]), off that read's memo
/// ([`KeptRows::respelled`]); with no list, over none.
pub(crate) fn kept_respelled(venue: &str, raw: &str) -> Option<String> {
    match read_kept(venue) {
        Some(kept) => kept.respelled(venue, raw),
        None => crate::venue_symbol::respelled_in(venue, raw, &[]),
    }
}

/// **The KEPT row's own name (`raw_symbol`) of the USER name `user` on `venue`** (decision 0290), as this process reads
/// the list ([`kept_list`]): the name a bridge whose code speaks its venue's listing signs, streams and reads history
/// by (okx's instId `BTC-USDT-SWAP` for `BTCUSDT.P`, deribit's `BTC-PERPETUAL` for `BTCUSD.P`, binance's laned
/// `BTCUSD_PERP.P` for `BTCUSD.P`). Its way back is [`kept_user_name_of_raw`].
///
/// # Errors
/// No list of `venue` is held, it predates stored names, no row answers `user`, or two do:
/// `crate::kept_row_of_user_name`'s words.
pub fn kept_raw_of_user_name(venue: &str, user: &str) -> Result<String, String> {
    match read_kept(venue) {
        Some(kept) => kept.row_of_user(venue, user).map(|row| row.raw_symbol.clone()),
        None => crate::kept_row_of_user_name(&[], venue, user).map(|row| row.raw_symbol.clone()),
    }
}

/// **The USER name the kept row named `raw` on `venue` stores** (`BTCUSDT.P` for okx's `BTC-USDT-SWAP`), or `None` when
/// no kept row of this process's list is named so (no list, a row the venue listed after the last refresh) or its row
/// stores no user name: the caller says what it books then. Read off the map built when the list was read (a fill asks
/// on every row the venue sends).
#[must_use]
pub fn kept_user_name_of_raw(venue: &str, raw: &str) -> Option<String> {
    read_kept(venue)?.user_of_raw.get(raw).cloned()
}

#[path = "kept_list_tests.rs"]
#[cfg(test)]
mod kept_list_tests;
