//! The typed journal's WORD TABLE (journal format 39, decision 0316): [`SegmentDictionary`], one per segment file and
//! one inside every `Snapshot`, so a segment, and a `Snapshot`, decodes alone.
//!
//! - A record names a symbol, an asset, an account label, a mount or another identity word ([`DictKind`]) by an id.
//!   Ids are DENSE from 1 in the order the scope defines them, one id space for every kind; id 0 is each kind's NULL
//!   word ([`DictKind::null_word`]: `""`, or `DEFAULT` for an account label) and is never defined.
//! - The writer defines a word at its first use ([`SegmentDictionary::id_for`]) and puts every word defined since its
//!   last dictionary frame into the next one, written right BEFORE the record that first names them
//!   ([`SegmentDictionary::take_new`]). The reader defines them as it meets the frame ([`SegmentDictionary::define`]).
//! - A word the writer holds as a typed HANDLE is found by the handle after its first use in the scope, its text never
//!   hashed again: a mount id by its number ([`SegmentDictionary::id_for_mount`]), a symbol by the address of its
//!   interned text ([`SegmentDictionary::id_for_symbol`]), and an order key's prefix by its session row
//!   ([`SegmentDictionary::session_row`]). Each is a cache in front of the word table: its first use goes through
//!   [`SegmentDictionary::id_for`], so the id, and every byte written, is the word's. The same holds for a word held
//!   as a typed VALUE one-to-one with its text in the process ([`DictHandle`]): an order key's suffix by its three
//!   numbers, an asset by its eight bytes, a named account by its label's interned text
//!   ([`SegmentDictionary::id_for_handle`]).
//! - A READER decodes each entry's typed value once, where it defines the entry ([`SegmentDictionary::define`]): a
//!   symbol interned, a mount named, an asset and an account label read ([`SegmentDictionary::typed`]), so a record's
//!   read of the word reads no text. A word its type refuses keeps no value, and its read refuses it from the text.
//! - Refused, never guessed: an entry whose id is not the next one (a gap, or an id bound a second time even to the same
//!   word), a reference to an id the scope has not defined, and a reference to an entry of another kind. A stale id can
//!   therefore never resolve to another instrument: a table never outlives the file (or the `Snapshot`) that defines it.

use std::hash::{BuildHasher, BuildHasherDefault, RandomState};

use hashbrown::{HashMap, HashTable};
use vike_marketdata::{Symbol, WordHash};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::orders::client_id::{OrderIdSuffix, OrderSessionsRender};
use vike_model::{Asset, MountId};

use super::wire::{CodecError, CodecResult, Dec, Enc};

/// What a dictionary entry names. Its code is the byte a dictionary frame writes before the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DictKind {
    /// An instrument's user name (decision 0290).
    Symbol,
    /// An asset or currency word, exactly as stated.
    Asset,
    /// The `LABEL` of `venue#LABEL`.
    AccountLabel,
    /// A mount id.
    Mount,
    /// Any other identity word: an order client id session or part, a refusal catalog id, an interval, an input
    /// series name, an instance origin, a venue word off the roster, an order type this build does not know.
    Name,
}

impl DictKind {
    /// Every kind, for the code table's pin (`crate::codec::codec_tests::text_pins`' `golden_code_tables`).
    #[cfg(test)]
    pub(crate) const ALL: [DictKind; 5] = [
        DictKind::Symbol,
        DictKind::Asset,
        DictKind::AccountLabel,
        DictKind::Mount,
        DictKind::Name,
    ];

    pub(crate) fn code(self) -> u8 {
        match self {
            DictKind::Symbol => 1,
            DictKind::Asset => 2,
            DictKind::AccountLabel => 3,
            DictKind::Mount => 4,
            DictKind::Name => 5,
        }
    }

    pub(crate) fn of_code(code: u8) -> CodecResult<DictKind> {
        match code {
            1 => Ok(DictKind::Symbol),
            2 => Ok(DictKind::Asset),
            3 => Ok(DictKind::AccountLabel),
            4 => Ok(DictKind::Mount),
            5 => Ok(DictKind::Name),
            _ => Err(CodecError::UnknownCode),
        }
    }

    /// The word id 0 stands for: the default account for a label, the empty word for every other kind.
    pub(crate) fn null_word(self) -> &'static str {
        match self {
            DictKind::AccountLabel => vike_model::accounts::account_keys::RESERVED_DEFAULT_LABEL,
            DictKind::Symbol | DictKind::Asset | DictKind::Mount | DictKind::Name => "",
        }
    }

    fn slot(self) -> usize {
        usize::from(self.code() - 1)
    }
}

/// A word the writer holds as a typed VALUE one-to-one with its text in the process, so its id is found by the value
/// after its first use ([`SegmentDictionary::id_for_handle`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DictHandle {
    /// An order key's suffix (a Name): its intent, role and generation, one byte each.
    Suffix([u8; 3]),
    /// An asset word.
    Asset(Asset),
    /// A named account's label, by its interned text.
    Label(Symbol),
}

impl DictHandle {
    /// An order key's suffix.
    pub(crate) fn suffix(s: OrderIdSuffix) -> DictHandle {
        DictHandle::Suffix([s.intent, s.role, s.generation])
    }

    fn kind(self) -> DictKind {
        match self {
            DictHandle::Suffix(_) => DictKind::Name,
            DictHandle::Asset(_) => DictKind::Asset,
            DictHandle::Label(_) => DictKind::AccountLabel,
        }
    }
}

/// An entry's typed value as a READER decoded it where it defined the entry ([`SegmentDictionary::typed`]).
#[derive(Debug, Clone, Copy)]
pub(crate) enum DictTyped {
    /// None: a Name, an entry the writer defined, or a word its type refuses. The word is read as text.
    Text,
    Symbol(Symbol),
    Mount(MountId),
    Asset(Asset),
    Label(AccountLabel),
}

impl DictTyped {
    /// The value `word` of `kind` decodes to, once.
    fn of(kind: DictKind, word: &str) -> DictTyped {
        match kind {
            DictKind::Symbol => DictTyped::Symbol(Symbol::new(word)),
            DictKind::Mount => DictTyped::Mount(MountId::new(word)),
            DictKind::Asset => Asset::from_word(word).map_or(DictTyped::Text, DictTyped::Asset),
            DictKind::AccountLabel => {
                AccountLabel::parse(word).map_or(DictTyped::Text, DictTyped::Label)
            }
            DictKind::Name => DictTyped::Text,
        }
    }
}

/// One scope's words: a segment's (from its header to where a walk stands) or one `Snapshot`'s.
///
/// Its words are ONE buffer and its indexes hold numbers, so the table holds one copy of each word and is freed as
/// a few buffers: nothing to walk. A `Journal` holds one, and the core that holds the `Journal` compiles its drop (a
/// word apiece and five maps of them moved that core's code: F0 of 2026-12-02, `folio-core` +3 instr/step).
#[derive(Debug, Default, Clone)]
pub(crate) struct SegmentDictionary {
    /// Every word, one after another.
    words: String,
    /// Entry `id - 1`: its kind and where its word ENDS in `words` (it starts where the entry before it ends).
    entries: Vec<(DictKind, usize)>,
    /// The writer's reverse table, per kind: a word's id, found by the word's hash (`hasher`) and its text in `words`.
    ids: [HashTable<u32>; 5],
    /// The reverse table's hasher, keyed per table (SipHash): words come from venues and users.
    hasher: RandomState,
    /// How many entries a dictionary frame (or a `Snapshot`'s own list) carries already.
    written: usize,
    /// The writer's ids by HANDLE (the module doc), each `0` until the handle's first use in the scope. A mount id's
    /// by its number (dense from 0 in the process).
    mounts: Vec<u32>,
    /// A symbol's by the address of its interned text: one allocation per text and table, never freed, so an address
    /// names one text for the process's life (a strategy file's table gives the same text another address, which
    /// finds the same id). No peer chooses an address, so the hash needs no key.
    symbols: HashMap<usize, u32, BuildHasherDefault<WordHash>>,
    /// An order key's session row's: its prefix's `Name` id and its form, under the table `rows_of` (its address)
    /// numbers the rows of.
    rows: Vec<(u32, u8)>,
    rows_of: usize,
    /// The writer's ids by every other handle ([`DictHandle`]). No peer chooses a handle's bytes: each word came in
    /// through its type's door already.
    handles: HashMap<DictHandle, u32, BuildHasherDefault<WordHash>>,
    /// Entry `id - 1`'s typed value, as a reader decoded it ([`Self::define`]); [`DictTyped::Text`] for a writer's.
    typed: Vec<DictTyped>,
}

/// The word of entry `id` (from 1) in `words`, `None` for an id the entries do not hold.
fn word_of<'w>(
    words: &'w str,
    entries: &[(DictKind, usize)],
    id: u64,
) -> Option<(DictKind, &'w str)> {
    let at = usize::try_from(id.checked_sub(1)?).ok()?;
    let &(kind, end) = entries.get(at)?;
    let start = at.checked_sub(1).and_then(|before| entries.get(before)).map_or(0, |&(_, end)| end);
    Some((kind, words.get(start..end)?))
}

impl SegmentDictionary {
    /// How many words the scope defines.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// The id of `word` as a `kind`: 0 for the kind's null word, its id when the scope has it, else the next id,
    /// defined now and pending until [`SegmentDictionary::take_new`].
    pub(crate) fn id_for(&mut self, kind: DictKind, word: &str) -> u32 {
        if word == kind.null_word() {
            return 0;
        }
        let hash = self.hasher.hash_one(word);
        if let Some(&id) = self.find(kind, word, hash) {
            return id;
        }
        self.push(kind, word, hash)
    }

    /// [`Self::id_for`] of mount `mount`'s name, found by its number after its first use.
    pub(crate) fn id_for_mount(&mut self, mount: MountId) -> u32 {
        let at = mount.number() as usize;
        if let Some(&id) = self.mounts.get(at).filter(|&&id| id != 0) {
            return id;
        }
        let id = self.id_for(DictKind::Mount, mount.name());
        if at >= self.mounts.len() {
            self.mounts.resize(at + 1, 0);
        }
        self.mounts[at] = id;
        id
    }

    /// [`Self::id_for`] of `symbol`'s word, found by its text's address after its first use.
    pub(crate) fn id_for_symbol(&mut self, symbol: Symbol) -> u32 {
        let text = symbol.as_str();
        if text.is_empty() {
            return 0;
        }
        let at = text.as_ptr().addr();
        if let Some(&id) = self.symbols.get(&at) {
            return id;
        }
        let id = self.id_for(DictKind::Symbol, text);
        self.symbols.insert(at, id);
        id
    }

    /// [`Self::id_for`] of the word `handle` holds, found by the handle after its first use: `word` renders the text
    /// only then.
    pub(crate) fn id_for_handle<W: AsRef<str>>(
        &mut self,
        handle: DictHandle,
        word: impl FnOnce() -> W,
    ) -> u32 {
        if let Some(&id) = self.handles.get(&handle) {
            return id;
        }
        let id = self.id_for(handle.kind(), word().as_ref());
        self.handles.insert(handle, id);
        id
    }

    /// Session row `row`'s prefix id and form, as [`Self::note_session_row`] noted them under `sessions`; `None`
    /// before that (or under another table).
    pub(crate) fn session_row(
        &mut self,
        sessions: &dyn OrderSessionsRender,
        row: u32,
    ) -> Option<(u32, u8)> {
        let of = std::ptr::from_ref(sessions).addr();
        if self.rows_of != of {
            self.rows.clear();
            self.rows_of = of;
        }
        self.rows.get(row as usize).copied().filter(|&(id, _)| id != 0)
    }

    /// Forgets every noted session row: the writer's table was replaced, and a new one may sit at the old address.
    pub(crate) fn forget_session_rows(&mut self) {
        self.rows.clear();
    }

    /// Notes session row `row`'s prefix id (an id of this scope) and form, for [`Self::session_row`] under the table
    /// it last asked of.
    pub(crate) fn note_session_row(&mut self, row: u32, prefix: u32, form: u8) {
        let at = row as usize;
        if at >= self.rows.len() {
            self.rows.resize(at + 1, (0, 0));
        }
        self.rows[at] = (prefix, form);
    }

    /// The id `word` has as a `kind`, its `hash` the table's.
    fn find(&self, kind: DictKind, word: &str, hash: u64) -> Option<&u32> {
        let (words, entries) = (&self.words, &self.entries);
        self.ids[kind.slot()].find(hash, |&id| {
            word_of(words, entries, u64::from(id)).is_some_and(|(_, w)| w == word)
        })
    }

    /// Appends `word` as the next entry, a `kind`, and indexes it under `hash` unless the kind holds it already (the
    /// first id of a word a reader meets twice answers it). Its id.
    fn push(&mut self, kind: DictKind, word: &str, hash: u64) -> u32 {
        self.words.push_str(word);
        self.entries.push((kind, self.words.len()));
        self.typed.push(DictTyped::Text);
        let id = self.entries.len() as u32;
        if self.find(kind, word, hash).is_none() {
            let (words, entries, hasher) = (&self.words, &self.entries, &self.hasher);
            self.ids[kind.slot()].insert_unique(hash, id, |&id| {
                hasher.hash_one(word_of(words, entries, u64::from(id)).map_or("", |(_, w)| w))
            });
        }
        id
    }

    /// The word `id` names as a `kind`, refusing an id the scope never defined and an entry of another kind.
    pub(crate) fn word(&self, kind: DictKind, id: u64) -> CodecResult<&str> {
        if id == 0 {
            return Ok(kind.null_word());
        }
        let (held, word) =
            word_of(&self.words, &self.entries, id).ok_or(CodecError::UndefinedId)?;
        if held != kind {
            return Err(CodecError::WrongKind);
        }
        Ok(word)
    }

    /// The typed value entry `id` of `kind` decoded to ([`DictTyped::Text`] for id 0 and for an entry that decoded
    /// none), refusing what [`Self::word`] refuses.
    pub(crate) fn typed(&self, kind: DictKind, id: u64) -> CodecResult<DictTyped> {
        if id == 0 {
            return Ok(DictTyped::Text);
        }
        let at = usize::try_from(id - 1).map_err(|_| CodecError::UndefinedId)?;
        let &(held, _) = self.entries.get(at).ok_or(CodecError::UndefinedId)?;
        if held != kind {
            return Err(CodecError::WrongKind);
        }
        Ok(self.typed.get(at).copied().unwrap_or(DictTyped::Text))
    }

    /// Defines entry `id`, which must be the next one: a gap or a second binding of an id is refused.
    pub(crate) fn define(&mut self, kind: DictKind, id: u64, word: &str) -> CodecResult<()> {
        if id != self.entries.len() as u64 + 1 {
            return Err(CodecError::NotDense);
        }
        let hash = self.hasher.hash_one(word);
        self.push(kind, word, hash);
        if let Some(typed) = self.typed.last_mut() {
            *typed = DictTyped::of(kind, word);
        }
        self.written = self.entries.len();
        Ok(())
    }

    /// Whether the scope defined words no dictionary frame carries yet.
    pub(crate) fn has_new(&self) -> bool {
        self.written < self.entries.len()
    }

    /// Writes `count:u` and every entry defined since the last call, `(kind:u8, id:u, len:u, UTF-8)` each, and marks
    /// them written.
    pub(crate) fn take_new(&mut self, w: &mut Enc<'_>) {
        w.u((self.entries.len() - self.written) as u64);
        for id in self.written as u64 + 1..=self.entries.len() as u64 {
            let Some((kind, word)) = word_of(&self.words, &self.entries, id) else { break };
            w.byte(kind.code());
            w.u(id);
            w.bytes(word.as_bytes());
        }
        self.written = self.entries.len();
    }

    /// Reads a `count:u` list of entries ([`SegmentDictionary::take_new`]'s shape) and defines each.
    pub(crate) fn read_entries(&mut self, r: &mut Dec<'_>) -> CodecResult<()> {
        let count = r.count()?;
        for _ in 0..count {
            let kind = DictKind::of_code(r.byte()?)?;
            let id = r.u()?;
            let word = r.text()?;
            self.define(kind, id, word)?;
        }
        Ok(())
    }

    /// Forgets every entry past the first `len` (an encode that failed half-way defines nothing), and every id a
    /// handle found (rare: the next use of each finds it by its word again).
    pub(crate) fn truncate(&mut self, len: usize) {
        if len >= self.entries.len() {
            return;
        }
        self.mounts.clear();
        self.symbols.clear();
        self.rows.clear();
        self.handles.clear();
        for id in len as u64 + 1..=self.entries.len() as u64 {
            let Some((kind, word)) = word_of(&self.words, &self.entries, id) else { break };
            let hash = self.hasher.hash_one(word);
            if let Ok(entry) = self.ids[kind.slot()].find_entry(hash, |&held| u64::from(held) == id)
            {
                entry.remove();
            }
        }
        let end = len.checked_sub(1).and_then(|at| self.entries.get(at)).map_or(0, |&(_, end)| end);
        self.entries.truncate(len);
        self.typed.truncate(len);
        self.words.truncate(end);
        self.written = self.written.min(len);
    }
}
