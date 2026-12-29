//! `observe_names` — the NUMBERED observe form (the observe typed-wire spec's §2.3 to §2.8, decision 0323), the ONLY form
//! of protocol 6 (`crate::proto::NODE_PROTO_VERSION`): a subscriber is sent each identity and word of its stream as a
//! NUMBER, its names declared once per connection, inside the first frame that uses them
//! ([`crate::proto::SnapshotPatchWire::names`]). The words come back at the reader, and every edge that prints a frame
//! (the CLI's `--json`, MCP's JSON, Telegram) writes them again from the typed values, outside every numbered scope.
//!
//! - **The numbers.** A venue is its roster code (`vike_model::Venue::code`). Every other word (a symbol, an asset, a
//!   label, a strategy, a build, a log target, an interval, a mount, one of our words) is the publisher's word number
//!   ([`ObserveWords`]: dense from 1, append-only, never reused, one table per hub process). An account is `[venue code,
//!   label number]`, `0` the default account. One of OUR order keys is `vike_model::orders::client_id::OrderIdKey` as the
//!   trade lease writes it, its session row declared as the lease declares it
//!   (`vike_model::orders::client_id::OrderKeyDeclarations`); a FOREIGN id is its text, which crosses once a connection
//!   either way (`crate::wire`'s `order_key` codec). The decision-0270 codes are their base36 value. An enum of ours
//!   inside a model type the frame carries whole (a trading status's cause, a group note's verdict; protocol 9) is its
//!   PLACE in its declaration, which needs no declaration on the connection (`crate::wire`'s `codecs`). A value
//!   with no number (a venue this node's roster lacks, an account it cannot name) stays its word. The field codecs that
//!   write them are `crate::wire`'s; outside a numbered scope each writes today's word, byte for byte.
//! - **The writer** ([`NamesOut`], one per numbered subscription): runs the patch's diff inside its scope, noting each
//!   name the tree uses, and hands back what this connection was not told yet; the declaration of a WHOLE frame (the
//!   first, a resync's) says the hub process's identity, a later patch's does not. Numbers are scoped to one connection
//!   and a hub restart ends the connection, so the new subscription's first frame is whole and says the new process: no
//!   patch needs a stamp of its own.
//! - **The reader** ([`NamesIn`], one per connection): takes each declaration once (a word into its handle, an order row
//!   or foreign id into the reader's one table, [`crate::observe_decode::reader_sessions`]) and decodes a numbered frame
//!   inside its scope. A number not declared on this connection, a declaration before the process is said and a
//!   declaration of another process are a PROTOCOL VIOLATION: the reader ends the link and its caller dials again. A
//!   name is never guessed, and no hub number leaves the decode (§2.8).
//! - **No text twin.** A phrase of ours crosses as its typed twin alone (a `vike_errors::KeptError`); the words a
//!   reader shows are put together from it (`vike_errors_table`). Protocol 6 deleted every text beside a twin.
//! - **One-shot replies** (`crate::proto::Response::SnapshotFrame`, `crate::proto::Response::StrategyStatus`):
//!   SELF-CONTAINED, a fresh writer's tree and every name it uses, read by a fresh reader (the serde codecs
//!   [`snapshot_reply`] and [`status_reply`]), no connection state on either side.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use vike_marketdata::Symbol;
use vike_model::orders::client_id::{
    OrderIdKey, OrderKeyLease, OrderKeysIn, OrderKeysOut, OrderSessionsRead, OrderSessionsRender,
    order_table_in_scope, with_order_lease,
};
use vike_model::{Asset, Venue};

use crate::proto::ObserveNamesWire;
use crate::wire::{CoreSnapshotWire, StrategyStatusWire};

/// The most entries a reader takes on one connection, and the highest word number it takes (its words are an array by
/// number): past either the link ends.
pub const MAX_DECLARED_ENTRIES: u64 = 1 << 24;

/// The longest word a reader takes in a declaration.
pub const MAX_DECLARED_WORD_BYTES: usize = 64 * 1024;

/// **This process's identity on the numbered stream**: a `u32` drawn at random the first time a writer asks, then
/// fixed; enough to tell one hub run from the next on one link. Every whole frame's declaration and every self-contained
/// reply says it. The standard library's per-process random hash keys are the randomness (no generator to link for one
/// number).
#[must_use]
pub fn process() -> u32 {
    use std::hash::BuildHasher;
    static PROCESS: LazyLock<u32> = LazyLock::new(|| {
        let drawn = std::collections::hash_map::RandomState::new()
            .hash_one((std::process::id(), std::time::SystemTime::now()));
        // The high half of a 64-bit hash: as random as the low.
        (drawn >> 32) as u32
    });
    *PROCESS
}

/// What a word's number is keyed by in [`ObserveWords`]: its value's handle, never its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum WordKey {
    /// A `&'static str` word (one of our words), by its address and length.
    Static(usize, usize),
    /// An interned word (a symbol, a label, a word this build does not read), by its entry.
    Symbol(Symbol),
    /// An asset, by its bytes.
    Asset(Asset),
    /// A mount, by its process number (`vike_model::MountId::number`).
    Mount(u32),
}

impl WordKey {
    /// A static word's key.
    pub(crate) fn of_static(word: &'static str) -> Self {
        WordKey::Static(word.as_ptr().addr(), word.len())
    }
}

/// **The publisher's word numbers**, one table per hub process (`vike-tradehub`'s `publish::observe_words`): a word's
/// number is given the first time any numbered writer of the process writes it, dense from 1 and never reused, so every
/// subscription reads one number for one word, and a frame of one process means nothing under another's.
#[derive(Debug, Default)]
pub struct ObserveWords(Mutex<Words>);

#[derive(Debug, Default)]
struct Words {
    numbers: HashMap<WordKey, u32>,
    /// By number less one.
    words: Vec<Symbol>,
}

impl ObserveWords {
    /// `key`'s number and its word (`word` made only for a key not numbered yet).
    fn number(&self, key: WordKey, word: impl FnOnce() -> Symbol) -> (u32, Symbol) {
        let mut table = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&n) = table.numbers.get(&key) {
            return (n, table.words[n as usize - 1]);
        }
        let word = word();
        table.words.push(word);
        let n = u32::try_from(table.words.len()).unwrap_or(u32::MAX);
        table.numbers.insert(key, n);
        (n, word)
    }
}

/// `n` set in `bits`; whether it was not before.
fn mark(bits: &mut Vec<u64>, n: usize) -> bool {
    let (at, bit) = (n / 64, 1u64 << (n % 64));
    if bits.len() <= at {
        bits.resize(at + 1, 0);
    }
    let fresh = bits[at] & bit == 0;
    bits[at] |= bit;
    fresh
}

/// A numbered writer's state on its thread: the process's words, what this subscription was told, and what is due.
#[derive(Debug)]
struct Writing {
    words: Arc<ObserveWords>,
    /// The venue codes told, a bit each.
    venues: Vec<u64>,
    /// The word numbers told, a bit each.
    told: Vec<u64>,
    due_venues: Vec<(u8, String)>,
    due_words: Vec<(u32, String)>,
}

impl Writing {
    /// A writer that told nothing yet.
    fn new(words: Arc<ObserveWords>) -> Self {
        Writing {
            words,
            venues: Vec::new(),
            told: Vec::new(),
            due_venues: Vec::new(),
            due_words: Vec::new(),
        }
    }
}

/// A numbered reader's state on its thread: the words this connection was told, and the first violation met.
#[derive(Debug, Default)]
struct Reading {
    /// By venue code.
    venues: Vec<Option<Symbol>>,
    /// By word number.
    words: Vec<Option<Symbol>>,
    violation: Option<String>,
}

impl Reading {
    /// `why` kept as the frame's violation (the first one stays), and returned.
    fn violated(&mut self, why: String) -> String {
        self.violation.get_or_insert_with(|| why.clone());
        why
    }
}

/// What the field codecs read on this thread: the writer's or the reader's state, moved in for one frame (a field reads
/// it with no lock).
#[derive(Debug)]
enum Numbering {
    Write(Writing),
    Read(Reading),
}

thread_local! {
    /// The numbered scope of this thread ([`NamesOut::write`], [`NamesIn::read`]); `None` everywhere else, where every
    /// field writes and reads its word.
    static NUMBERED: RefCell<Option<Numbering>> = const { RefCell::new(None) };
}

/// `f` with `scope` as this thread's numbered scope, and the scope as `f` left it. The scope before is back after, a
/// panic included.
fn within<R>(scope: Numbering, f: impl FnOnce() -> R) -> (R, Option<Numbering>) {
    struct Restore(Option<Numbering>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            NUMBERED.with(|n| *n.borrow_mut() = before);
        }
    }
    let restore = Restore(NUMBERED.with(|n| n.replace(Some(scope))));
    let out = f();
    let left = NUMBERED.with(|n| n.borrow_mut().take());
    drop(restore);
    (out, left)
}

/// Whether this thread writes the numbered form now.
pub(crate) fn writing() -> bool {
    NUMBERED.with(|n| matches!(*n.borrow(), Some(Numbering::Write(_))))
}

/// Whether this thread reads the numbered form now.
pub(crate) fn reading() -> bool {
    NUMBERED.with(|n| matches!(*n.borrow(), Some(Numbering::Read(_))))
}

fn with_writing<R>(f: impl FnOnce(&mut Writing) -> R) -> Option<R> {
    NUMBERED.with(|n| match &mut *n.borrow_mut() {
        Some(Numbering::Write(writing)) => Some(f(writing)),
        _ => None,
    })
}

fn with_reading<R>(f: impl FnOnce(&mut Reading) -> R) -> Option<R> {
    NUMBERED.with(|n| match &mut *n.borrow_mut() {
        Some(Numbering::Read(reading)) => Some(f(reading)),
        _ => None,
    })
}

/// `venue`'s code, noted for this subscription's next declaration when it was not told yet.
pub(crate) fn venue_code(venue: Venue) -> u8 {
    let code = venue.code();
    with_writing(|w| {
        if mark(&mut w.venues, usize::from(code)) {
            w.due_venues.push((code, venue.word().to_owned()));
        }
    });
    code
}

/// The word number of `key` (its word made by `word` the first time the process writes it), noted for this
/// subscription's next declaration when it was not told yet. Asked only while [`writing`]; `0`, which no reader was
/// told, anywhere else.
pub(crate) fn word_number(key: WordKey, word: impl FnOnce() -> Symbol) -> u32 {
    with_writing(|w| {
        let (n, word) = w.words.number(key, word);
        if mark(&mut w.told, n as usize) {
            w.due_words.push((n, word.as_str().to_owned()));
        }
        n
    })
    .unwrap_or(0)
}

/// The word venue `code` was declared as on this connection; a code not declared is the frame's violation.
pub(crate) fn venue_word(code: u64) -> Result<Symbol, String> {
    with_reading(|r| {
        let declared =
            usize::try_from(code).ok().and_then(|at| r.venues.get(at).copied().flatten());
        declared.ok_or_else(|| r.violated(format!("venue code {code} was never declared")))
    })
    // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
    .unwrap_or_else(|| Err(format!("venue code {code} read outside a numbered scope")))
}

/// The word `n` was declared as on this connection; a number not declared is the frame's violation.
pub(crate) fn declared_word(n: u64) -> Result<Symbol, String> {
    with_reading(|r| {
        let declared = usize::try_from(n).ok().and_then(|at| r.words.get(at).copied().flatten());
        declared.ok_or_else(|| r.violated(format!("word number {n} was never declared")))
    })
    // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
    .unwrap_or_else(|| Err(format!("word number {n} read outside a numbered scope")))
}

/// **One numbered subscription's writer** (the module doc): what this connection was told, and the hub process it
/// speaks for. Both start empty with the connection and die with it.
#[derive(Debug)]
pub struct NamesOut {
    process: u32,
    /// The process was told (the first frame's declaration after the subscription began or was forgotten, a whole
    /// frame's, carries it, whatever else it carries).
    told_process: bool,
    /// The process's words.
    words: Arc<ObserveWords>,
    /// What this connection was told and what is due (moved into the thread's scope while a frame is written).
    writing: Writing,
    keys: Arc<Mutex<OrderKeysOut>>,
}

impl NamesOut {
    /// A writer for a new subscription of hub process `process`, numbering words through `words`.
    #[must_use]
    pub fn new(process: u32, words: Arc<ObserveWords>) -> Self {
        NamesOut {
            process,
            told_process: false,
            writing: Writing::new(Arc::clone(&words)),
            words,
            keys: Arc::default(),
        }
    }

    /// The hub process this writer speaks for.
    #[must_use]
    pub fn process(&self) -> u32 {
        self.process
    }

    /// **`f` (a frame's tree made) in the numbered form**: every field it serializes writes its number, an order key of
    /// `sessions` its numbers as the lease writes them. Returns `f`'s result and the declaration due WITH that frame
    /// (what it named that this connection was not told; the first one after [`Self::new`] or [`Self::forget`] always,
    /// saying the process), `None` when nothing is due. A name is marked told as it is noted, so the caller sends the
    /// declaration whenever it sends the frame, and ends the link when it cannot.
    pub fn write<S: OrderSessionsRead + ?Sized, R>(
        &mut self,
        sessions: &Arc<S>,
        f: impl FnOnce() -> R,
    ) -> (R, Option<ObserveNamesWire>) {
        let lease: Arc<Mutex<dyn OrderKeyLease>> = self.keys.clone();
        let writing = std::mem::replace(&mut self.writing, Writing::new(Arc::clone(&self.words)));
        let (out, left) =
            within(Numbering::Write(writing), || with_order_lease(sessions, lease, f));
        // The scope `within` set is the one it hands back; were it not, a writer that told nothing would declare all again.
        if let Some(Numbering::Write(writing)) = left {
            self.writing = writing;
        }
        let venues = std::mem::take(&mut self.writing.due_venues);
        let words = std::mem::take(&mut self.writing.due_words);
        let orders = self.keys.lock().unwrap_or_else(PoisonError::into_inner).take_due();
        let process = (!self.told_process).then_some(self.process);
        let names = ObserveNamesWire { process, venues, words, orders };
        let due = process.is_some()
            || !names.venues.is_empty()
            || !names.words.is_empty()
            || !names.orders.is_empty();
        self.told_process = true;
        (out, due.then_some(names))
    }

    /// Forget what this connection was told: the next frame (a resync's whole one) is declared whole again.
    pub fn forget(&mut self) {
        self.told_process = false;
        self.writing = Writing::new(Arc::clone(&self.words));
        self.keys = Arc::default();
    }
}

/// The reader's order keys on one connection: the lease reader's translation, whose refusal of a key is the frame's
/// violation too (a lenient field that drops its value would otherwise hide it).
#[derive(Debug, Default)]
struct KeysIn(OrderKeysIn);

impl OrderKeyLease for KeysIn {
    fn write(&mut self, key: OrderIdKey, sessions: &dyn OrderSessionsRender) -> Result<(), String> {
        self.0.write(key, sessions)
    }

    fn read(&mut self, key: OrderIdKey) -> Result<OrderIdKey, String> {
        self.0.read(key).map_err(|why| with_reading(|r| r.violated(why.clone())).unwrap_or(why))
    }
}

/// **One connection's numbered reader** (the module doc): the names it was told, by number, and the hub process they
/// are of. Made anew with every connection.
#[derive(Debug, Default)]
pub struct NamesIn {
    process: Option<u32>,
    /// The words this connection was told (moved into the thread's scope while a frame is read).
    reading: Reading,
    /// How many entries this connection declared.
    entries: u64,
    keys: Arc<Mutex<KeysIn>>,
}

impl NamesIn {
    /// **The node's declaration taken**: each word turned into its handle once, each order row and foreign id into the
    /// reader's one table. `Err` (a protocol violation) for a declaration before the process was said, one of another
    /// process, an entry past the bounds, or an order declaration the lease reader refuses.
    pub fn take(&mut self, names: ObserveNamesWire) -> Result<(), String> {
        match (self.process, names.process) {
            (Some(held), Some(said)) if held != said => {
                // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
                return Err(format!(
                    "a declaration of hub process {said} on a connection of process {held}"
                ));
            }
            (None, None) => {
                // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
                return Err("a declaration before the hub process was said".to_string());
            }
            (_, Some(said)) => self.process = Some(said),
            (Some(_), None) => {}
        }
        let count = names.venues.len()
            + names.words.len()
            + names.orders.rows.len()
            + names.orders.foreign.len();
        self.entries = self.entries.saturating_add(count as u64);
        if self.entries > MAX_DECLARED_ENTRIES {
            // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
            return Err(format!(
                "{} entries declared on one connection, past {MAX_DECLARED_ENTRIES}",
                self.entries
            ));
        }
        let reading = &mut self.reading;
        for (code, word) in names.venues {
            let word = bounded(word)?;
            let at = usize::from(code);
            if reading.venues.len() <= at {
                reading.venues.resize(at + 1, None);
            }
            reading.venues[at] = Some(word);
        }
        for (n, word) in names.words {
            if n == 0 || u64::from(n) > MAX_DECLARED_ENTRIES {
                // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
                return Err(format!("a declared word number {n} out of bounds"));
            }
            let word = bounded(word)?;
            let at = n as usize;
            if reading.words.len() <= at {
                reading.words.resize(at + 1, None);
            }
            reading.words[at] = Some(word);
        }
        let sessions = crate::observe_decode::reader_sessions();
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).0.take(names.orders, &sessions)
    }

    /// **`f` (a numbered frame decoded) inside this connection's scope**: every field reads its number from what was
    /// declared, an order key into the reader's one table. `Err` (a protocol violation) before any declaration said the
    /// process, or for a number `f` met that was not declared.
    pub fn read<R>(&mut self, f: impl FnOnce() -> R) -> Result<R, String> {
        if self.process.is_none() {
            // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
            return Err("a numbered frame before any declaration".to_string());
        }
        let lease: Arc<Mutex<dyn OrderKeyLease>> = self.keys.clone();
        let sessions = crate::observe_decode::reader_sessions();
        let reading = std::mem::take(&mut self.reading);
        let (out, left) =
            within(Numbering::Read(reading), || with_order_lease(&sessions, lease, f));
        // The scope `within` set is the one it hands back; were it not, the next frame would read no word and end the link.
        if let Some(Numbering::Read(reading)) = left {
            self.reading = reading;
        }
        self.reading.violation.take().map_or(Ok(out), Err)
    }
}

/// A declared word as its handle; past [`MAX_DECLARED_WORD_BYTES`] a violation.
fn bounded(word: String) -> Result<Symbol, String> {
    if word.len() > MAX_DECLARED_WORD_BYTES {
        // not-a-refusal: a peer program broke the numbered protocol (or a bug), no person's input
        return Err(format!("a declared word of {} bytes", word.len()));
    }
    Ok(Symbol::new(&word))
}

/// **One value of a numbered frame as read**, before its field reads it: a number (a word, a venue, a code), a pair (an
/// account), a text (a value the writer kept as its word), or any other shape.
#[derive(Debug)]
pub(crate) enum Raw {
    Number(u64),
    Pair(u64, u64),
    Text(String),
    Other,
}

impl Raw {
    /// The words of a value that is not `what`.
    pub(crate) fn unread(&self, what: &str) -> String {
        format!("{self:?} is not {what} in the numbered form")
    }
}

impl<'de> Deserialize<'de> for Raw {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Raw, D::Error> {
        struct RawVisitor;
        impl<'de> Visitor<'de> for RawVisitor {
            type Value = Raw;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a number, a pair of numbers or a word")
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Raw, E> {
                Ok(Raw::Other)
            }
            fn visit_u64<E: serde::de::Error>(self, n: u64) -> Result<Raw, E> {
                Ok(Raw::Number(n))
            }
            fn visit_i64<E: serde::de::Error>(self, n: i64) -> Result<Raw, E> {
                Ok(u64::try_from(n).map_or(Raw::Other, Raw::Number))
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Raw, E> {
                Ok(Raw::Other)
            }
            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Raw, E> {
                Ok(Raw::Text(text.to_owned()))
            }
            fn visit_string<E: serde::de::Error>(self, text: String) -> Result<Raw, E> {
                Ok(Raw::Text(text))
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Raw, E> {
                Ok(std::str::from_utf8(bytes).map_or(Raw::Other, |text| Raw::Text(text.to_owned())))
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Raw, E> {
                Ok(Raw::Other)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Raw, E> {
                Ok(Raw::Other)
            }
            fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Raw, D2::Error> {
                Raw::deserialize(d)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Raw, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<Raw>()? {
                    items.push(item);
                }
                Ok(match items.as_slice() {
                    [Raw::Number(a), Raw::Number(b)] => Raw::Pair(*a, *b),
                    _ => Raw::Other,
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Raw, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Raw::Other)
            }
        }
        d.deserialize_any(RawVisitor)
    }
}

/// **A self-contained reply's tree** ([`snapshot_reply`], [`status_reply`]): `value`'s tree made inside a FRESH writer's
/// scope over a FRESH word table, so the reply's numbers are its own (1, 2, .. in the order it names them) and lean on no
/// connection's declarations, its order keys those of the table in scope (a node frames inside its core's) or else the
/// reader's one table; and every name the tree uses, with this process's identity.
fn numbered_reply<T: Serialize>(
    value: &T,
) -> Result<(serde_json::Value, ObserveNamesWire), String> {
    let sessions = order_table_in_scope()
        .unwrap_or_else(|| crate::observe_decode::reader_sessions().into_reader());
    let (tree, names) =
        NamesOut::new(process(), Arc::default()).write(&sessions, || serde_json::to_value(value));
    let tree = tree.map_err(|e| e.to_string())?;
    // A fresh writer's first declaration is always due (it carries the process).
    let names = names.unwrap_or_else(|| ObserveNamesWire {
        process: Some(process()),
        venues: Vec::new(),
        words: Vec::new(),
        orders: vike_model::orders::client_id::OrderKeyDeclarations::default(),
    });
    Ok((tree, names))
}

/// A self-contained snapshot reply on the wire.
#[derive(Serialize, Deserialize)]
struct SnapshotReply<T> {
    names: ObserveNamesWire,
    frame: T,
}

/// A self-contained strategy status reply on the wire.
#[derive(Serialize, Deserialize)]
struct StatusReply<T> {
    names: ObserveNamesWire,
    status: T,
}

/// **`crate::proto::Response::SnapshotFrame`'s codec**: the snapshot as `{"names": .., "frame": ..}`, its tree in numbers
/// beside every name it uses ([`numbered_reply`]), read back by a fresh reader into the reader's one table. A reply that
/// breaks the numbered protocol, or whose tree does not decode, is a reply that does not decode.
pub mod snapshot_reply {
    use super::{CoreSnapshotWire, Deserialize, Deserializer, Serialize, SnapshotReply};

    pub fn serialize<S: serde::Serializer>(
        wire: &CoreSnapshotWire,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let (frame, names) = super::numbered_reply(wire).map_err(serde::ser::Error::custom)?;
        SnapshotReply { names, frame }.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Box<CoreSnapshotWire>, D::Error> {
        let SnapshotReply { names, frame } = SnapshotReply::<serde_json::Value>::deserialize(d)?;
        super::read_reply(names, &frame).map(Box::new).map_err(serde::de::Error::custom)
    }
}

/// **`crate::proto::Response::StrategyStatus`'s codec**, as [`snapshot_reply`]: `{"names": .., "status": ..}`.
pub mod status_reply {
    use super::{Deserialize, Deserializer, Serialize, StatusReply, StrategyStatusWire};

    pub fn serialize<S: serde::Serializer>(
        status: &StrategyStatusWire,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let (tree, names) = super::numbered_reply(status).map_err(serde::ser::Error::custom)?;
        StatusReply { names, status: tree }.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Box<StrategyStatusWire>, D::Error> {
        let StatusReply { names, status } = StatusReply::<serde_json::Value>::deserialize(d)?;
        super::read_reply(names, &status).map(Box::new).map_err(serde::de::Error::custom)
    }
}

/// `tree` decoded by a fresh reader told `names`.
fn read_reply<T: serde::de::DeserializeOwned>(
    names: ObserveNamesWire,
    tree: &serde_json::Value,
) -> Result<T, String> {
    let mut reader = NamesIn::default();
    reader.take(names)?;
    reader.read(|| T::deserialize(tree))?.map_err(|e| e.to_string())
}

#[path = "observe_names_tests.rs"]
#[cfg(test)]
mod observe_names_tests;
