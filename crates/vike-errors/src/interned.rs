//! The three process-wide tables behind [`ParamValue`]'s handles, so a param is `Copy` and an [`ErrorCode`] has no
//! drop glue: [`TextId`] (a `Text`, or the name of a `Symbol`, an `Account`, a `Mount` or an `Order`), [`NestedError`]
//! (an `Error`, a carried refusal's code) and [`ListId`] (a `List`: its items and its `more` mark).
//!
//! Each table DEDUPS (one entry per distinct value: building one error a million times adds nothing) and is BOUNDED
//! (at most [`TEXT_SLOTS`] texts of [`TEXT_BYTES`] bytes in all, at most [`ERROR_SLOTS`] carried codes, at most
//! [`LIST_SLOTS`] lists), so a refusal repeated with a new text on every bar for a month holds the process at that
//! bound. Past it the table drops the entry its CLOCK hand finds unused since the hand last passed (an approximate
//! least-recently-used), and the slot's generation moves on, so a handle to the dropped entry reads as gone, never as
//! another value.
//!
//! shortcut: a handle that outlived its entry (an error held while [`TEXT_SLOTS`] newer distinct texts were made)
//! serializes [`EVICTED_TEXT`] in its text's place (a carried code: [`EVICTED_ERROR`], an id no table knows, which a
//! screen shows as the record's own text; a list: one `Text` item [`EVICTED_TEXT`]), and a screen in this process
//! renders the whole error as the record's text.
//! Every error is written to the journal and the wires when it is made, so only a value collected or held before it
//! is written can meet one: a row of such a value holds a [`KeptError`](crate::KeptError), its words by value (a
//! datahub reply of many order rows, a stored row, a retried window, an order's last refusal, a recent note and the
//! core's fault in a snapshot, a mount's and an account's refusal on the observe wire, a queued alert, a count of
//! repeated denials, a boot's owed reports, an event the gatewayhub's ring holds for a late send, an iceberg's stop),
//! and a reader of a whole journal keeps a record's words as it decodes it (`vike_journal::Journal::read_all_each`:
//! the replay's tail and its scratch). A new value of that kind keeps its words the same way. An order event's
//! `error` is a [`NestedError`] itself, so such a value keeps even an error of numbers alone.
//!
//! The u32 generation wraps after four billion reuses of one slot: a handle held across exactly that many would read
//! the slot's new value. It is never 0, so an `Option` of a handle is the handle's 8 bytes (an event's
//! `Option<NestedError>` is no bigger than the box it replaced).

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::num::NonZeroU32;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{ErrorCode, MAX_LIST_ITEMS, ParamValue};

/// The most texts the text table holds at once.
pub const TEXT_SLOTS: usize = 16_384;
/// The most bytes of text the text table holds at once (one text longer than this is held alone).
pub const TEXT_BYTES: usize = 4 << 20;
/// The most carried codes the error table holds at once.
pub const ERROR_SLOTS: usize = 4_096;
/// The most lists the list table holds at once.
pub const LIST_SLOTS: usize = 4_096;
/// What a [`TextId`] whose entry is gone serializes as.
pub const EVICTED_TEXT: &str = "<evicted>";
/// What a [`NestedError`] whose entry is gone serializes as: id 0, which `vike-errors-table` does not hold (its
/// `an_error_it_cannot_render_shows_todays_text` renders it as the record's text).
pub const EVICTED_ERROR: ErrorCode = ErrorCode::of(crate::ErrorId(0), []);

/// A slot and its generation: equal exactly when one live entry, since a table holds a value once.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Handle {
    slot: u32,
    generation: NonZeroU32,
}

struct Slot<T> {
    value: Option<T>,
    generation: NonZeroU32,
    /// Read or interned since the CLOCK hand last passed.
    hot: bool,
    bytes: usize,
}

/// One bounded dedup table (the module doc).
struct Table<T> {
    slots: Vec<Slot<T>>,
    index: HashMap<T, u32>,
    hand: usize,
    bytes: usize,
}

impl<T: Hash + Eq + Clone> Table<T> {
    fn new() -> Self {
        Table { slots: Vec::new(), index: HashMap::new(), hand: 0, bytes: 0 }
    }

    /// The live handle of `key`'s value, if the table holds it.
    fn find<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<Handle>
    where
        T: Borrow<Q>,
    {
        let slot = *self.index.get(key)?;
        let entry = &mut self.slots[slot as usize];
        entry.hot = true;
        Some(Handle { slot, generation: entry.generation })
    }

    /// `value`'s handle: a new entry of `bytes`, room made first under `max_slots` and `max_bytes`.
    fn insert(&mut self, value: T, bytes: usize, max_slots: usize, max_bytes: usize) -> Handle {
        while self.bytes > 0 && self.bytes + bytes > max_bytes {
            self.evict();
        }
        let slot = if self.slots.len() < max_slots {
            self.slots.push(Slot {
                value: None,
                generation: NonZeroU32::MIN,
                hot: false,
                bytes: 0,
            });
            self.slots.len() - 1
        } else {
            self.evict()
        };
        self.index.insert(value.clone(), slot as u32);
        self.bytes += bytes;
        let entry = &mut self.slots[slot];
        *entry = Slot { value: Some(value), generation: entry.generation, hot: true, bytes };
        Handle { slot: slot as u32, generation: entry.generation }
    }

    /// The slot under the CLOCK hand that is not hot (each hot one passed is cooled), emptied, its generation moved on.
    fn evict(&mut self) -> usize {
        loop {
            let at = self.hand;
            self.hand = (self.hand + 1) % self.slots.len();
            let entry = &mut self.slots[at];
            if entry.hot {
                entry.hot = false;
                continue;
            }
            if let Some(old) = entry.value.take() {
                self.index.remove(&old);
                self.bytes -= entry.bytes;
            }
            entry.generation = entry.generation.checked_add(1).unwrap_or(NonZeroU32::MIN);
            return at;
        }
    }

    /// The value of a live `handle`, `None` once its entry is gone.
    fn get(&mut self, handle: Handle) -> Option<T> {
        let entry = self.slots.get_mut(handle.slot as usize)?;
        if entry.generation != handle.generation {
            return None;
        }
        entry.hot = true;
        entry.value.clone()
    }

    fn len(&self) -> usize {
        self.index.len()
    }
}

static TEXTS: LazyLock<Mutex<Table<Arc<str>>>> = LazyLock::new(|| Mutex::new(Table::new()));
static ERRORS: LazyLock<Mutex<Table<ErrorCode>>> = LazyLock::new(|| Mutex::new(Table::new()));
static LISTS: LazyLock<Mutex<Table<ListEntry>>> = LazyLock::new(|| Mutex::new(Table::new()));

/// How many texts, carried codes and lists this process's tables hold: what a test of the bound reads.
#[must_use]
pub fn table_sizes() -> (usize, usize, usize) {
    let texts = TEXTS.lock().unwrap_or_else(PoisonError::into_inner).len();
    let errors = ERRORS.lock().unwrap_or_else(PoisonError::into_inner).len();
    (texts, errors, LISTS.lock().unwrap_or_else(PoisonError::into_inner).len())
}

/// A text param's handle (`Text`, and a named kind's name): 8 bytes, `Copy`, its text in this process's text table.
/// Serde reads and writes the text, so its bytes are a `String`'s.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(with = "String"))]
pub struct TextId(Handle);

impl TextId {
    /// The handle of `text`, interned on its first sight.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let mut table = TEXTS.lock().unwrap_or_else(PoisonError::into_inner);
        let handle = match table.find(text) {
            Some(handle) => handle,
            None => table.insert(Arc::from(text), text.len(), TEXT_SLOTS, TEXT_BYTES),
        };
        TextId(handle)
    }

    /// The text, `None` once the table dropped it (the module doc's shortcut).
    #[must_use]
    pub fn get(self) -> Option<Arc<str>> {
        TEXTS.lock().unwrap_or_else(PoisonError::into_inner).get(self.0)
    }

    /// What every encoding writes: the text, or [`EVICTED_TEXT`] once the table dropped it.
    #[must_use]
    pub fn written(self) -> Arc<str> {
        self.get().unwrap_or_else(|| Arc::from(EVICTED_TEXT))
    }
}

impl core::fmt::Debug for TextId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&*self.written(), f)
    }
}

impl Serialize for TextId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.written())
    }
}

impl<'de> Deserialize<'de> for TextId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(TextId::new(&String::deserialize(deserializer)?))
    }
}

/// A carried refusal's handle (`Error`): 8 bytes, `Copy`, its code in this process's error table. Serde reads and
/// writes the code, so its bytes are an [`ErrorCode`]'s.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NestedError(Handle);

impl NestedError {
    /// The handle of `code`, interned on its first sight. Cold: a refusal is the rare path, and its interning kept
    /// out of line keeps a hot caller's refusal arms out of its inlining (F0 2026-12-20: inlined into the simulator's
    /// `place_keyed`, they pushed the order request's terms out of it, 267 instr/bar on the 100-symbol portfolio row).
    #[cold]
    #[must_use]
    pub fn new(code: ErrorCode) -> Self {
        let mut table = ERRORS.lock().unwrap_or_else(PoisonError::into_inner);
        let handle = match table.find(&code) {
            Some(handle) => handle,
            None => table.insert(code, 1, ERROR_SLOTS, ERROR_SLOTS),
        };
        NestedError(handle)
    }

    /// The code, `None` once the table dropped it (the module doc's shortcut).
    #[must_use]
    pub fn get(self) -> Option<ErrorCode> {
        ERRORS.lock().unwrap_or_else(PoisonError::into_inner).get(self.0)
    }

    /// What every encoding writes: the code, or [`EVICTED_ERROR`] once the table dropped it.
    #[must_use]
    pub fn written(self) -> ErrorCode {
        self.get().unwrap_or(EVICTED_ERROR)
    }
}

impl From<ErrorCode> for NestedError {
    fn from(code: ErrorCode) -> Self {
        NestedError::new(code)
    }
}

impl core::fmt::Debug for NestedError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&self.written(), f)
    }
}

impl Serialize for NestedError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.written().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for NestedError {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(NestedError::new(ErrorCode::deserialize(deserializer)?))
    }
}

/// Its bytes are an [`ErrorCode`]'s, so its schema is a reference to that one.
#[cfg(feature = "ws-schema")]
impl schemars::JsonSchema for NestedError {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "NestedError".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<ErrorCode>()
    }
}

/// A list's entry in the list table: its items and whether its producer left more out.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ListEntry {
    items: Arc<[ParamValue]>,
    more: bool,
}

/// A list param's handle (`List`): 8 bytes, `Copy`, its items and its `more` mark in this process's list table. Serde
/// reads and writes `{"items": [..], "more": true}`, `more` left out while false, and refuses a list past
/// [`MAX_LIST_ITEMS`] or one that holds a list.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListId(Handle);

impl ListId {
    /// The handle of `items` and `more`, interned on their first sight; `None` past [`MAX_LIST_ITEMS`] or with a list
    /// among the items (one level only). [`ParamValue::list`] is its one door.
    pub(crate) fn new(items: &[ParamValue], more: bool) -> Option<Self> {
        if items.len() > MAX_LIST_ITEMS
            || items.iter().any(|item| matches!(item, ParamValue::List(_)))
        {
            return None;
        }
        let entry = ListEntry { items: Arc::from(items), more };
        let mut table = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
        let handle = match table.find(&entry) {
            Some(handle) => handle,
            None => table.insert(entry, 1, LIST_SLOTS, LIST_SLOTS),
        };
        Some(ListId(handle))
    }

    /// The items and the `more` mark, `None` once the table dropped them (the module doc's shortcut).
    #[must_use]
    pub fn get(self) -> Option<(Arc<[ParamValue]>, bool)> {
        let entry = LISTS.lock().unwrap_or_else(PoisonError::into_inner).get(self.0)?;
        Some((entry.items, entry.more))
    }

    /// What every encoding writes: the items and the mark, or one `Text` item [`EVICTED_TEXT`] once the table dropped
    /// them.
    #[must_use]
    pub fn written(self) -> (Arc<[ParamValue]>, bool) {
        self.get().unwrap_or_else(|| (Arc::from([ParamValue::text(EVICTED_TEXT)]), false))
    }

    /// [`Self::written`], its items in a `Vec`: what its serde writer writes them as.
    fn written_vec(self) -> (Vec<ParamValue>, bool) {
        let (items, more) = self.written();
        (items.to_vec(), more)
    }
}

impl core::fmt::Debug for ListId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (items, more) = self.written();
        f.debug_struct("List").field("items", &&*items).field("more", &more).finish()
    }
}

/// Whether a `more` mark is unset: serde leaves the key out then.
pub(crate) fn is_false(more: &bool) -> bool {
    !*more
}

impl Serialize for ListId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        // its items as the `Vec` an error's params are written as, so this writes them through the field writer
        // `ErrorCode`'s own wire already has a serializer make (F0 2026-12-13: a list writer of its own, made in every
        // crate that writes an error, moved those crates' codegen)
        let (items, more) = self.written_vec();
        let mut list = serializer.serialize_struct("List", 1 + usize::from(more))?;
        list.serialize_field("items", &items)?;
        if more {
            list.serialize_field("more", &more)?;
        } else {
            list.skip_field("more")?;
        }
        list.end()
    }
}

impl<'de> Deserialize<'de> for ListId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (items, more) =
            deserializer.deserialize_struct("List", &["items", "more"], ListBody)?;
        let refused = || {
            // not-a-refusal: serde's own message for a list no build writes; every wire reads it through
            // `error_or_none`, which turns it into no error, so no person reads these words
            serde::de::Error::custom("a list past MAX_LIST_ITEMS items, or one that holds a list")
        };
        ListId::new(&items, more).ok_or_else(refused)
    }
}

/// What its serde writes: `{"items": [..], "more": true}`, at most [`MAX_LIST_ITEMS`] items, `more` left out while false.
#[cfg(feature = "ws-schema")]
impl schemars::JsonSchema for ListId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ListId".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "items": generator.subschema_for::<ParamValue>(),
                    "maxItems": MAX_LIST_ITEMS,
                },
                "more": { "type": "boolean" },
            },
            "required": ["items"],
        })
    }
}

/// A [`ListId`]'s serde body read, `{"items": [..], "more": true}` or `[[..], true]`, `more` false when left out, a
/// key it does not know skipped, a key twice refused. Its keys are read as text, the reader an error's text param
/// already has a deserializer make, not by an identifier reader of their own (F0 2026-12-13, as its writer's).
struct ListBody;

impl<'de> serde::de::Visitor<'de> for ListBody {
    type Value = (Vec<ParamValue>, bool);

    fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("struct List")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let missing = || serde::de::Error::invalid_length(0, &"struct List with 2 elements");
        let items = seq.next_element()?.ok_or_else(missing)?;
        Ok((items, seq.next_element()?.unwrap_or_default()))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        use serde::de::Error as _;
        let (mut items, mut more) = (None, None);
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                // not-a-refusal: serde's own error for a list no build writes, read as no error (`error_or_none`)
                "items" if items.is_some() => return Err(A::Error::duplicate_field("items")),
                "items" => items = Some(map.next_value()?),
                // not-a-refusal: as above
                "more" if more.is_some() => return Err(A::Error::duplicate_field("more")),
                "more" => more = Some(map.next_value()?),
                _ => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
        }
        // not-a-refusal: as above
        Ok((items.ok_or_else(|| A::Error::missing_field("items"))?, more.unwrap_or_default()))
    }
}
