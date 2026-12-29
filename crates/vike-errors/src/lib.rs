//! The error kit (`docs/decisions/0319-an-error-travels-as-its-catalog-id-and-typed-params-the-screen-renders-its-words.md`):
//! what every crate that refuses links, so an error can travel as a NUMBER and typed params and be put into words only
//! on a screen.
//!
//! - `error_enum!` (`crates/vike-errors/src/error_enum.rs`): a refusal enum, its id enum and their members from
//!   one table. Each crate's catalog (its `refusals.rs`) stays in that crate.
//! - [`ErrorId`]: the number one catalog id travels as; [`catalog_word`] words a number this process knows
//!   (`crates/vike-errors/src/catalog.rs`: the table a process that links `vike-errors-table` teaches, and the ids it
//!   wrote itself).
//! - [`ParamValue`]: the typed value of one param: primitives, the identities a refusal names (a venue by its code, an
//!   instrument, an account, a mount, an order), an enum value by its code, a carried error and a list of those; a
//!   text, an identity's name, a carried error and a list are [`TextId`], [`NestedError`] and [`ListId`] handles into
//!   bounded dedup tables, so it is `Copy`.
//! - [`Vocabulary`]: the words of a venue's or an enum's codes, taught to the process by the crate that owns the type
//!   (`crates/vike-errors/src/vocabulary.rs`), so a code is worded only where it is rendered.
//! - [`ErrorCode`]: one error as it travels, its id and its params; [`error_or_none`] is every wire's one reader.
//! - [`KeptError`]: an `ErrorCode` with its words kept by value, in the same serde shape, for a row that is collected
//!   or held before it is written (`crates/vike-errors/src/kept.rs`).
//! - [`render_template`]: the one renderer of a template with its params.
//! - [`List`] and [`TrimmedFloat`]: field types for a list of typed items (the `List` kind) and for a figure without
//!   its trailing zeros (a `Float`) (`crates/vike-errors/src/field_types.rs`).
//! - [`ErrorEnum`]: the gate, a refusal's code only when that code alone renders back to its text, which is how a
//!   producer sets an `error` beside a text.
//! - The refusal frame's kit (decision 0319's amendment of 2026-12-27): [`Producer`] (a code's `from`) and
//!   [`HubKey`], [`CodeView`], the render and served-catalog hooks ([`teach_words`], [`teach_served`]),
//!   [`Foreign`] and its typed sources, [`StrategyPanic`], [`DecodeFailure`] and [`decode_refusal`], [`code_serde`]
//!   and the [`display`] scope.
//!
//! The directory that maps every id of the workspace to its template and param names is the GENERATED crate
//! `vike-errors-table`, linked by the screens alone, so a new error rebuilds the screens and not every crate below.
//!
//! **serde and std only, no `vike-*` crate.** It sits below `vike-model`, which refuses too, so a param value names
//! no domain type: a venue is its code and an enum value its [`EnumCode`], worded by a [`Vocabulary`] the owning crate
//! teaches; an instrument, an account, a mount and an order are their names, of their own kinds; a venue's own message
//! is text. `vike-model` implements [`AsParam`] for its types, so `error_enum!` picks a field's kind from its TYPE; the
//! instrument symbol, whose crate links nothing, is told by its type's name ([`param_of::ByDisplay`]).
//! `vike-hub-protocol` links it through a `FLOOR_EDGES` row
//! (`crates/vike-ops/tests/architecture/layer_gate/vike_free.rs`), which holds it to linking no `vike-*` crate. The
//! macro's EXPANSION names `vike_utility` (`word_enum!`, `vike_utility::errors`, `vike_utility::fnv`), which every
//! caller links.

use core::fmt::Write as _;

use serde::{Deserialize, Serialize};

mod carried;
mod catalog;
pub mod code_serde;
mod decode;
pub mod display;
mod error_enum;
mod field_types;
pub mod foreign;
mod foreign_sources;
mod interned;
mod kept;
mod param_wire;
mod producer;
mod render_specs;
mod strategy_panic;
mod vocabulary;

pub use carried::CarriedReason;
pub use catalog::{
    LEARNED_CAP, catalog_word, learn_catalog_word, served_catalog, taught_words, teach_catalog,
    teach_served, teach_words,
};
pub use decode::{DECODE_FAILURE_VOCABULARY, DECODE_FAILURES, DecodeFailure, decode_refusal};
pub use field_types::{
    Foreign, LIST_MORE, List, ListForeign, ListItem, MAX_LIST_ITEMS, TrimmedFloat,
};
pub use foreign_sources::{
    ChildSource, ForeignLibrary, ForeignPath, LibraryIo, OursInIo, PathRewrite, RequestSource,
    SettingSource, StderrTail, StrategyText, VenueSource,
};
pub use producer::{HubKey, PRODUCER_VOCABULARY, PRODUCERS, Producer};
pub use strategy_panic::{PanicCaught, StrategyPanic};

/// Marks this process a DISPLAY EDGE (the CLI's `--json`, vike-mcp, vike-telegram, the door): from then on a code
/// written through [`code_serde`] outside a [`display`] scope is a slip ([`display::MISSED`]). Called once at the
/// process's start (vike-telegram's bin does, its every code written through `code_serde`).
pub fn display_edge() {
    display::arm();
}
pub use interned::{
    ERROR_SLOTS, EVICTED_ERROR, LIST_SLOTS, ListId, NestedError, TEXT_SLOTS, TextId, table_sizes,
};
pub use kept::{KeptError, KeptParam};
pub use vocabulary::{EnumCode, VENUE_VOCABULARY, Vocabulary, word_of};

/// The number one catalog id travels as: the FNV-1a 64 of its dotted word (`vike_utility::fnv::fnv1a64`, the
/// workspace's one frozen FNV), so it never changes while the word does not, and needs no registry. This crate
/// links nothing, so the hash is taken where the word is known: `error_enum!`'s `error_code()` and the generator
/// of `vike-errors-table`, which keeps two ids of one hash out of the table. On a serde wire it is a bare number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ErrorId(pub u64);

/// The typed value of one param of an error: what a producer sends in place of the words. Primitives, the identities
/// a refusal names, an enum value by its code, a carried error and a list; never a domain type, since this crate sits
/// below the domain vocabulary. On a serde wire each is a one-key object named by its kind (`{"int": -5}`,
/// `{"venue": 1}`, `{"enum": [3, 1]}`, `{"error": {..}}`). Equality is BITWISE on a float, so the type is `Eq` and a
/// value equals itself after any round trip.
///
/// `Copy`, with no drop glue: a text, an identity's name, a carried code and a list are handles into this process's
/// bounded dedup tables (`crates/vike-errors/src/interned.rs`), and serde writes what they hold, so the bytes are the
/// values'. A venue and an enum value are their numbers, worded by a [`Vocabulary`] only where they are rendered.
///
/// ⚠ A new kind is a READER step (`crates/vike-errors/CLAUDE.md`): the journal's codec, the strategy boundary's lent
/// rows and every serde reader each learn it.
// Its serde: the one-key object named by its kind in a readable form (this derive, kept as the inherent
// `ParamValue::serialize`), `[code, value]` in a binary one (`crates/vike-errors/src/param_wire.rs`).
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(rename = "ParamValue"))]
#[serde(remote = "Self", rename_all = "lowercase")]
pub enum ParamValue {
    /// A signed integer.
    Int(i64),
    /// An unsigned integer.
    Uint(u64),
    /// A finite float, written as Rust writes an `f64`. Build it with [`ParamValue::float`]: a value that is not
    /// finite travels as `Text`, since JSON writes NaN as `null`, which no reader reads back as a float.
    Float(f64),
    /// A venue, by its code (`vike_model::Venue::code`), worded by the venue vocabulary ([`VENUE_VOCABULARY`]) that
    /// `vike-model` teaches. `vike_model::Venue`'s `AsParam` builds it.
    Venue(u8),
    /// Foreign text: a venue's own message, a path, a person's name or label, or a field whose type has no kind (its
    /// `Display`). Written as it is. Build it with [`ParamValue::text`].
    #[doc(hidden)]
    Text(TextId),
    /// A carried refusal (a field that is itself a refusal enum): its own id and params, so nothing of it is lost.
    /// Build it with [`ParamValue::error`].
    #[serde(serialize_with = "NestedError::write_wire")]
    Error(NestedError),
    /// A list of items of the kinds above, never a list (a [`List`] field): at most [`MAX_LIST_ITEMS`], and a `more`
    /// mark when its producer left more out. On a serde wire `{"list": {"items": [..], "more": true}}`, `more` left out
    /// while false. A build before this kind reads an error holding one as no error ([`error_or_none`]). Build it
    /// with [`ParamValue::list`].
    List(ListId),
    /// An instrument, by its symbol's name (`vike_marketdata::Symbol`, told by its type's name: that crate links no
    /// `vike-*` crate). The journal writes it as a symbol id. Build it with [`ParamValue::symbol`].
    #[doc(hidden)]
    Symbol(TextId),
    /// An account, by its routing word (`vike_model::AccountRef::word`: `binance`, `bybit#DEMO`). The journal writes it
    /// as the account's venue code and label id. Build it with [`ParamValue::account`].
    #[doc(hidden)]
    Account(TextId),
    /// A mount, by its name (`vike_model::MountId`). The journal writes it as a mount id. Build it with
    /// [`ParamValue::mount`].
    #[doc(hidden)]
    Mount(TextId),
    /// An order, by its client id (`vike_model::OrderClientId`). The journal writes it as our order id's numbers. Build
    /// it with [`ParamValue::order`].
    #[doc(hidden)]
    Order(TextId),
    /// A value of a closed enum, by its [`EnumCode`], worded by its vocabulary ([`Vocabulary`]) that the enum's crate
    /// teaches. An enum's `AsParam` builds it.
    Enum(EnumCode),
}

impl ParamValue {
    /// `value` as a param: a `Float` when it is finite, else `Text` of its `Display` (`NaN`, `inf`).
    #[must_use]
    pub fn float(value: f64) -> Self {
        if value.is_finite() {
            ParamValue::Float(value)
        } else {
            ParamValue::text(&value.to_string())
        }
    }

    /// `Text` of `text`.
    #[doc(hidden)]
    #[must_use]
    pub fn text(text: &str) -> Self {
        ParamValue::Text(TextId::new(text))
    }

    /// `Symbol` of an instrument's name.
    #[doc(hidden)]
    #[must_use]
    pub fn symbol(name: &str) -> Self {
        ParamValue::Symbol(TextId::new(name))
    }

    /// `Account` of an account's routing word.
    #[doc(hidden)]
    #[must_use]
    pub fn account(word: &str) -> Self {
        ParamValue::Account(TextId::new(word))
    }

    /// `Mount` of a mount's name.
    #[doc(hidden)]
    #[must_use]
    pub fn mount(name: &str) -> Self {
        ParamValue::Mount(TextId::new(name))
    }

    /// `Order` of an order's client id.
    #[doc(hidden)]
    #[must_use]
    pub fn order(id: &str) -> Self {
        ParamValue::Order(TextId::new(id))
    }

    /// The words of a param that names something: a `Text`'s text, an identity's name, a venue's and an enum value's
    /// word (its vocabulary's, `None` while this process was never taught it); `None` for a number, a carried error, a
    /// list, and a text its table dropped. What a reader that finds a name among an error's params reads.
    #[must_use]
    pub fn named(&self) -> Option<String> {
        match self {
            ParamValue::Text(text)
            | ParamValue::Symbol(text)
            | ParamValue::Account(text)
            | ParamValue::Mount(text)
            | ParamValue::Order(text) => text.get().map(|text| text.to_string()),
            ParamValue::Venue(code) => word_of(VENUE_VOCABULARY, u16::from(*code)),
            ParamValue::Enum(EnumCode(ty, code)) => word_of(*ty, *code),
            _ => None,
        }
    }

    /// `Error` of a carried code.
    #[must_use]
    pub fn error(code: ErrorCode) -> Self {
        ParamValue::Error(NestedError::new(code))
    }

    /// `List` of `items` and its `more` mark, or `None` past [`MAX_LIST_ITEMS`] or with a list among the items (one
    /// level only): what every reader of a list builds it through.
    #[must_use]
    pub fn list(items: &[ParamValue], more: bool) -> Option<Self> {
        ListId::new(items, more).map(ParamValue::List)
    }

    /// A list's items and its `more` mark, as every encoding writes them ([`ListId::written`]); `None` for every
    /// other kind.
    #[must_use]
    pub fn list_items(&self) -> Option<(Vec<ParamValue>, bool)> {
        match self {
            ParamValue::List(list) => {
                let (items, more) = list.written();
                Some((items.to_vec(), more))
            }
            _ => None,
        }
    }
}

/// A handle compares as its value: a table holds each value once, so two live handles are equal exactly when their
/// values are.
impl PartialEq for ParamValue {
    fn eq(&self, other: &Self) -> bool {
        use ParamValue::{Account, Enum, Error, Float, Int, List, Mount, Order, Symbol, Text};
        use ParamValue::{Uint, Venue};
        match (self, other) {
            (Int(a), Int(b)) => a == b,
            (Uint(a), Uint(b)) => a == b,
            (Float(a), Float(b)) => a.to_bits() == b.to_bits(),
            (Venue(a), Venue(b)) => a == b,
            (Text(a), Text(b))
            | (Symbol(a), Symbol(b))
            | (Account(a), Account(b))
            | (Mount(a), Mount(b))
            | (Order(a), Order(b)) => a == b,
            (Error(a), Error(b)) => a == b,
            (List(a), List(b)) => a == b,
            (Enum(a), Enum(b)) => a == b,
            _ => false,
        }
    }
}
impl Eq for ParamValue {}

impl core::hash::Hash for ParamValue {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
        match self {
            ParamValue::Int(n) => n.hash(state),
            ParamValue::Uint(n) => n.hash(state),
            ParamValue::Float(n) => n.to_bits().hash(state),
            ParamValue::Venue(code) => code.hash(state),
            ParamValue::Text(text)
            | ParamValue::Symbol(text)
            | ParamValue::Account(text)
            | ParamValue::Mount(text)
            | ParamValue::Order(text) => text.hash(state),
            ParamValue::Error(code) => code.hash(state),
            ParamValue::List(list) => list.hash(state),
            ParamValue::Enum(code) => code.hash(state),
        }
    }
}

/// The deepest an error may carry another ([`ErrorCode::depth`]): a reader reads a deeper one as no error at all.
pub const MAX_ERROR_DEPTH: usize = 8;

/// The most params an error carries: the widest `error_enum!` variant's field count (8, e.g.
/// `tradehub.symbol.contract_kind`). [`ErrorCode::of`] fails the BUILD of a declaration with more. A wider sentence
/// nests a sub-note (`crates/vike-errors/src/error_enum.rs`'s "A sentence of more than MAX_PARAMS holes nests a
/// sub-note").
///
/// **Why it stays 8.**
/// - The params are an INLINE array of 16-byte slots, so an [`ErrorCode`] is 144 bytes (`lib_tests`'
///   `an_error_code_is_its_inline_slots` pins both sizes). Every slot more adds 16 bytes to each copy of one held by
///   value, such as the core's drain refusal, which is on its per-order drain path.
/// - A build reads no error with more params than its own bound. The journal's codec refuses the record
///   (`vike_journal`'s `ErrorCode` codec), and a serde wire reads no error ([`error_or_none`]). So raising the bound
///   is a step for every reader, not a free edit.
pub const MAX_PARAMS: usize = 8;

/// An unused param slot of an [`ErrorCode`]: never read, never written.
const NO_PARAM: ParamValue = ParamValue::Uint(0);

/// One error as it travels (decision 0319): its catalog id's number and its params, the declaring variant's fields
/// in declared order. A producer builds it with `error_enum!`'s `error_code()`; a screen puts it into words through
/// `vike-errors-table`. On a serde wire `{"id": <u64>, "params": [..]}`, `params` left out while empty.
///
/// `Copy`, with no drop glue: its params are an inline array of [`MAX_PARAMS`] slots and a length.
// No serde of its own: a field that holds one is written and read through `crate::code_serde`, the display scope's
// one door. Its schema is still its wire shape's (`schemars` reads `into`/`try_from` from its own attribute).
#[derive(Clone, Copy)]
#[cfg_attr(
    feature = "ws-schema",
    derive(schemars::JsonSchema),
    schemars(into = "WireErrorCode", try_from = "WireErrorCode")
)]
pub struct ErrorCode {
    /// The id's number.
    pub id: ErrorId,
    params: [ParamValue; MAX_PARAMS],
    len: u8,
    /// The producer whose catalog words it ([`ErrorCode::producer`]): `None` until a relay stamps it.
    from: Option<Producer>,
}

/// [`ErrorCode`]'s serde shape, the one it had as a `Vec`, and its producer: `{"id", "params", "from"}`, `from` left
/// out while `None` and `params` while empty with no `from`, so a code no relay stamped writes the bytes it always
/// did (and a positional reader still finds `params` second). Its writer is by hand for that one rule
/// ([`write_code_fields`]); the page's schema never shows `from` (no display edge writes it).
#[derive(Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[serde(rename = "ErrorCode")]
struct WireErrorCode {
    id: ErrorId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    params: Vec<ParamValue>,
    #[serde(default, deserialize_with = "producer::read_from")]
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    from: Option<Producer>,
}

/// The one writer of a code's fields ([`WireErrorCode`]'s rule), for `ErrorCode` and [`KeptError`] alike.
pub(crate) fn write_code_fields<S: serde::Serializer, P: Serialize>(
    serializer: S,
    id: ErrorId,
    params: &[P],
    from: Option<Producer>,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct as _;
    let with_params = !params.is_empty() || from.is_some();
    let from = producer::write_from(from);
    let fields = 1 + usize::from(with_params) + usize::from(from.is_some());
    let mut out = serializer.serialize_struct("ErrorCode", fields)?;
    out.serialize_field("id", &id)?;
    if with_params {
        out.serialize_field("params", params)?;
    } else {
        out.skip_field("params")?;
    }
    match from {
        Some(code) => out.serialize_field("from", &code)?,
        None => out.skip_field("from")?,
    }
    out.end()
}

// What keeps a move of an event that carries one a plain copy (the core's dispatch measured the drop glue of the
// `Vec` it replaced).
const _: () = assert!(!core::mem::needs_drop::<ErrorCode>(), "an ErrorCode has no drop glue");

// The sizes the core's events are pinned at (a code rides `OrderRejected` and the read model's rows): a grown one is
// a step of the F0's, never a silent one (the 1a report: `KeptError` 32 -> 40 with its `from`).
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<ParamValue>() == 16, "a ParamValue is 16 bytes");
    assert!(size_of::<ErrorCode>() == 144, "an ErrorCode is 144 bytes");
    assert!(size_of::<KeptError>() == 40, "a KeptError is 40 bytes");
    assert!(size_of::<NestedError>() == 8, "a NestedError is an 8-byte handle");
};

impl TryFrom<WireErrorCode> for ErrorCode {
    type Error = &'static str;
    fn try_from(wire: WireErrorCode) -> Result<Self, Self::Error> {
        let code = ErrorCode::new(wire.id, &wire.params)
            // not-a-refusal: serde's own message for a code no build writes; every wire reads it through
            // `error_or_none`, which turns it into no error, so no person reads these words
            .ok_or("an error with more params than MAX_PARAMS")?;
        Ok(ErrorCode { from: wire.from, ..code })
    }
}

impl core::fmt::Debug for ErrorCode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut out = f.debug_struct("ErrorCode");
        out.field("id", &self.id).field("params", &self.params());
        if let Some(from) = self.from {
            out.field("from", &from);
        }
        out.finish()
    }
}

impl PartialEq for ErrorCode {
    fn eq(&self, other: &Self) -> bool {
        // `len` and `from` as one pair, so the producer adds no compare of its own to the interner's lookup
        // (`interned::NestedError::new`, once per refusal; F0 2026-12-27)
        self.id == other.id
            && (self.len, self.from) == (other.len, other.from)
            && self.params() == other.params()
    }
}
impl Eq for ErrorCode {}

impl core::hash::Hash for ErrorCode {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        // The id, the params' count and the producer in ONE write, a SipHash write being mostly its call: the interner
        // hashes every refusal it is handed (`interned::NestedError::new`; F0 2026-12-27: `from` as a write of its
        // own cost it 80 instructions a refusal).
        let from = self.from.map_or(0, |hub| u128::from(hub.code()) + 1);
        state.write_u128(u128::from(self.id.0) | (u128::from(self.len) | from << 8) << 64);
        core::hash::Hash::hash_slice(self.params(), state);
    }
}

impl ErrorCode {
    /// No error stated: id 0, which no catalog holds, so a screen shows it as an unknown id. What a reader of a record
    /// that carries none hands on where a type needs one (`vike_model::OrderEventKind`'s refusals, SPEC_NO_TEXT §2.1).
    pub const UNSTATED: ErrorCode = ErrorCode::of(ErrorId(0), []);

    /// `id` and `params`, or `None` past [`MAX_PARAMS`] (a reader's input). Hidden: a code is built by its catalog
    /// (`error_enum!`'s `error_code()`) and by a codec.
    #[doc(hidden)]
    #[must_use]
    pub fn new(id: ErrorId, params: &[ParamValue]) -> Option<Self> {
        let len = params.len();
        if len > MAX_PARAMS {
            return None;
        }
        let mut slots = [NO_PARAM; MAX_PARAMS];
        slots[..len].copy_from_slice(params);
        Some(ErrorCode { id, params: slots, len: u8::try_from(len).ok()?, from: None })
    }

    /// A declaration's code (`error_enum!`'s `error_code()`): `K` past [`MAX_PARAMS`] fails the build. Hidden, as
    /// [`ErrorCode::new`] is.
    #[doc(hidden)]
    #[must_use]
    pub const fn of<const K: usize>(id: ErrorId, params: [ParamValue; K]) -> Self {
        const { assert!(K <= MAX_PARAMS, "an error_enum! variant has more fields than MAX_PARAMS") };
        let mut slots = [NO_PARAM; MAX_PARAMS];
        let mut at = 0;
        while at < K {
            slots[at] = params[at];
            at += 1;
        }
        ErrorCode { id, params: slots, len: K as u8, from: None }
    }

    /// The producer whose catalog words it: `None` while it has not left the hub that built it.
    #[must_use]
    pub const fn producer(&self) -> Option<Producer> {
        self.from
    }

    /// It with its producer set to `hub`, unless one is already set: the first relay's stamp is the code's own.
    #[must_use]
    pub const fn stamped(mut self, hub: Producer) -> Self {
        if self.from.is_none() {
            self.from = Some(hub);
        }
        self
    }

    /// The params, in the declaring variant's field order.
    #[must_use]
    pub fn params(&self) -> &[ParamValue] {
        &self.params[..usize::from(self.len)]
    }

    /// How deep its carried errors go: 1 for an error that carries none. A list counts no level of its own: its
    /// sub-note items sit one level below it, as a carried error does.
    #[must_use]
    pub fn depth(&self) -> usize {
        1 + self.params().iter().map(carried_depth).max().unwrap_or(0)
    }

    /// One read of its wire form ([`WireErrorCode`]), through [`ErrorCode::new`]'s checks.
    pub(crate) fn read_wire<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        ErrorCode::try_from(WireErrorCode::deserialize(reader)?).map_err(serde::de::Error::custom)
    }
}

mod sealed {
    /// What keeps [`super::CodeView`] to the kit's two code forms.
    pub trait Sealed {}
    impl Sealed for super::ErrorCode {}
    impl Sealed for super::KeptError {}
}

/// Either form of one code, as a render takes it (`vike_errors_table::words_of`): an [`ErrorCode`] as it is, with no
/// conversion, or a [`KeptError`]. Sealed: those two alone. Its wire form is written and read here alone, by
/// [`code_serde`]: neither form has a serde of its own.
pub trait CodeView: sealed::Sealed {
    /// The code: its id, its params and its producer.
    fn code(&self) -> ErrorCode;

    /// Its wire form, `{"id", "params", "from"}` ([`WireErrorCode`]'s rule), with no display scope asked.
    #[doc(hidden)]
    fn write_wire<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;

    /// One read of its wire form, through [`ErrorCode::new`]'s checks.
    #[doc(hidden)]
    fn read_wire<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error>
    where
        Self: Sized;
}

impl CodeView for ErrorCode {
    #[inline]
    fn code(&self) -> ErrorCode {
        *self
    }

    fn write_wire<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        write_code_fields(serializer, self.id, self.params(), self.from)
    }

    fn read_wire<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        ErrorCode::read_wire(reader)
    }
}

impl CodeView for KeptError {
    fn code(&self) -> ErrorCode {
        KeptError::code(self)
    }

    fn write_wire<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        KeptError::write_wire(self, serializer)
    }

    fn read_wire<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        ErrorCode::read_wire(reader).map(KeptError::from)
    }
}

/// How deep the errors `param` carries go ([`ErrorCode::depth`]): a carried error's own depth, a list's deepest
/// item's, 0 for any other kind.
fn carried_depth(param: &ParamValue) -> usize {
    match param {
        ParamValue::Error(inner) => inner.get().map_or(0, |code| code.depth()),
        ParamValue::List(list) => {
            list.get().map_or(0, |(items, _)| items.iter().map(carried_depth).max().unwrap_or(0))
        }
        _ => 0,
    }
}

/// Every serde `error` field's ONE reader (`#[serde(default, deserialize_with = "vike_errors::error_or_none")]`): an
/// error this build reads, and `None` for anything else (a kind a newer build added, a nesting past
/// [`MAX_ERROR_DEPTH`], a `null` float), so a frame is never lost to its error: the reader then shows the text the
/// record carries beside it. The rule of `vike_model::events`' `cause_or_none`.
///
/// # Errors
/// Only the deserializer's own, for bytes that are no value at all.
pub fn error_or_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: From<ErrorCode>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OnTheWire {
        Known(#[serde(deserialize_with = "ErrorCode::read_wire")] ErrorCode),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(match Option::<OnTheWire>::deserialize(deserializer)? {
        Some(OnTheWire::Known(code)) if code.depth() <= MAX_ERROR_DEPTH => Some(T::from(code)),
        _ => None,
    })
}

/// A field type that travels as one of [`ParamValue`]'s kinds, read by `error_enum!`'s `error_code()`. A field of
/// any other type travels as `Text` of its `Display`, or, with no `Display`, of its `Debug`.
///
/// shortcut: a `Debug`-only field (`Option<f64>`, a slice, a `Duration`) is `Text` of its `Debug`, which a `{x:?}`
/// hole then quotes, so its rendering differs from the refusal's own text; give it a kind or a `Display` before its
/// producer sets an `error` a screen renders.
pub trait AsParam {
    /// This value as a param.
    fn as_param(&self) -> ParamValue;
}

macro_rules! as_param {
    ($kind:ident: $($t:ty),*) => {$(
        impl AsParam for $t {
            fn as_param(&self) -> ParamValue {
                ParamValue::$kind((*self).into())
            }
        }
    )*};
}
as_param!(Int: i64, i32, i16, i8);
as_param!(Uint: u64, u32, u16, u8);

impl AsParam for isize {
    fn as_param(&self) -> ParamValue {
        i64::try_from(*self).map_or_else(|_| ParamValue::text(&self.to_string()), ParamValue::Int)
    }
}
impl AsParam for usize {
    fn as_param(&self) -> ParamValue {
        u64::try_from(*self).map_or_else(|_| ParamValue::text(&self.to_string()), ParamValue::Uint)
    }
}
impl AsParam for f64 {
    fn as_param(&self) -> ParamValue {
        ParamValue::float(*self)
    }
}
impl AsParam for f32 {
    fn as_param(&self) -> ParamValue {
        ParamValue::float(f64::from(*self))
    }
}
impl AsParam for str {
    fn as_param(&self) -> ParamValue {
        ParamValue::text(self)
    }
}
impl AsParam for String {
    fn as_param(&self) -> ParamValue {
        ParamValue::text(self.as_str())
    }
}
impl<T: AsParam + ?Sized> AsParam for &T {
    fn as_param(&self) -> ParamValue {
        (**self).as_param()
    }
}
impl<T: AsParam + ?Sized> AsParam for Box<T> {
    fn as_param(&self) -> ParamValue {
        (**self).as_param()
    }
}

/// A refusal enum (`error_enum!` implements it): **the gate** of decision 0319's step 3, its [`ErrorCode`] only when
/// that code ALONE renders back to its text, byte for byte. `error_enum!`'s doc, "The gate: an error renders back to
/// its text", is the rule.
pub trait ErrorEnum: core::fmt::Display {
    /// `error_enum!`'s `checked_error()`.
    fn checked_error(&self) -> Option<ErrorCode>;
}

impl<T: ErrorEnum + ?Sized> ErrorEnum for &T {
    fn checked_error(&self) -> Option<ErrorCode> {
        (**self).checked_error()
    }
}

impl<T: ErrorEnum + ?Sized> ErrorEnum for Box<T> {
    fn checked_error(&self) -> Option<ErrorCode> {
        (**self).checked_error()
    }
}

/// `error_enum!`'s `error_code()` reads each field through these: [`AsParam`] when the field's type has a kind,
/// else its `Display`, else its `Debug` (method resolution on `&&&ParamOf(field)` takes the first that applies, the
/// "autoref" order); its `checked_error()` reads a carried refusal's words, and a [`List`]'s sub-notes' words under
/// the list's key, through [`param_of::ByRefusal`], every other field through [`param_of::NotRefusal`]
/// (`&&ParamOf(field)`). Not an API.
///
/// ⚠ ONE slot a field, `Option<(ErrorCode, String)>`, is what the macro's expansion names, so a list's words travel
/// in it as one bundle ([`List`]'s `notes_words`) rather than as a slot per sub-note: the expansion is the same in
/// every catalog of the workspace, and a slot type that held several (a `Vec` a field) grew every refusal enum's
/// `checked_error()` and moved the codegen of the crates that declare them (F0 2026-12-13: the core row's
/// `vike_tactics::lots::book_fill` +2 instructions a fill, `Engine::early_denial` +1 an order).
#[doc(hidden)]
pub mod param_of {
    use super::{AsParam, ErrorCode, ErrorEnum, List, ParamValue};

    /// A field that is a refusal enum: its code and its words, when that code renders back to them. A [`List`]
    /// field: its sub-notes' words under its key, when it holds any.
    pub trait ByRefusal {
        fn carried_words(&self) -> Option<(ErrorCode, String)>;
    }
    impl<T: ErrorEnum + ?Sized> ByRefusal for &ParamOf<'_, T> {
        fn carried_words(&self) -> Option<(ErrorCode, String)> {
            Some((self.0.checked_error()?, self.0.to_string()))
        }
    }
    impl ByRefusal for &ParamOf<'_, List> {
        fn carried_words(&self) -> Option<(ErrorCode, String)> {
            self.0.notes_words()
        }
    }

    /// Any other field: it carries no refusal.
    pub trait NotRefusal {
        fn carried_words(&self) -> Option<(ErrorCode, String)>;
    }
    impl<T: ?Sized> NotRefusal for ParamOf<'_, T> {
        fn carried_words(&self) -> Option<(ErrorCode, String)> {
            None
        }
    }

    /// One field, borrowed.
    pub struct ParamOf<'a, T: ?Sized>(pub &'a T);

    /// A field whose type has a kind.
    pub trait ByKind {
        fn param(&self) -> ParamValue;
    }
    impl<T: AsParam + ?Sized> ByKind for &&ParamOf<'_, T> {
        fn param(&self) -> ParamValue {
            self.0.as_param()
        }
    }

    /// A field with a `Display`: its text, or, for the instrument symbol, its name as a `Symbol` param.
    pub trait ByDisplay {
        fn param(&self) -> ParamValue;
    }
    impl<T: core::fmt::Display + ?Sized> ByDisplay for &ParamOf<'_, T> {
        fn param(&self) -> ParamValue {
            let text = self.0.to_string();
            if core::any::type_name::<T>() == SYMBOL_TYPE {
                ParamValue::symbol(&text)
            } else {
                ParamValue::text(&text)
            }
        }
    }

    /// `core::any::type_name` of `vike_marketdata::Symbol`, the one foreign type whose kind is told by its name: that
    /// crate links no `vike-*` crate (its own `CLAUDE.md`) and the orphan rule keeps `vike-model` from implementing
    /// [`AsParam`] for it. `crates/vike-model/src/param_vocabularies_tests.rs` pins that a symbol field travels as a
    /// `Symbol` param, so a move of that type is a red test, never a silent `Text`.
    pub const SYMBOL_TYPE: &str = "vike_marketdata::symbol::Symbol";

    /// A field with only a `Debug` (`AsParam`'s shortcut).
    pub trait ByDebug {
        fn param(&self) -> ParamValue;
    }
    impl<T: core::fmt::Debug + ?Sized> ByDebug for ParamOf<'_, T> {
        fn param(&self) -> ParamValue {
            ParamValue::text(&format!("{:?}", self.0))
        }
    }

    /// A field TYPE, probed for whether it travels as a `Float` (`error_enum!`'s `float_positions`): `IsFloat` on
    /// the probe itself for `f64`, `f32` and [`crate::TrimmedFloat`], `NotFloat` one autoref away for any other.
    pub struct FloatProbe<T: ?Sized>(core::marker::PhantomData<T>);
    impl<T: ?Sized> FloatProbe<T> {
        #[must_use]
        #[inline]
        pub const fn new() -> Self {
            FloatProbe(core::marker::PhantomData)
        }
    }
    impl<T: ?Sized> Default for FloatProbe<T> {
        fn default() -> Self {
            FloatProbe::new()
        }
    }
    /// A float field type.
    pub trait IsFloat {
        #[inline]
        fn is_float(&self) -> bool {
            true
        }
    }
    impl IsFloat for FloatProbe<f64> {}
    impl IsFloat for FloatProbe<f32> {}
    impl IsFloat for FloatProbe<crate::TrimmedFloat> {}
    /// Any other field type.
    pub trait NotFloat {
        #[inline]
        fn is_float(&self) -> bool {
            false
        }
    }
    impl<T: ?Sized> NotFloat for &FloatProbe<T> {}
}

/// `template` with every `{name}` or `{name:spec}` hole filled from `values`, the value of a name at that name's
/// position in `names`; `{{` and `}}` are a brace. The specs written are the ones the workspace's templates use:
/// - none: a text as it is, a number as Rust's `Display` writes it, a carried error in its words;
/// - `?`: Rust's `Debug`, so a text is quoted;
/// - `x`: an integer in hex;
/// - `0N`: zero-padded to width N;
/// - `.N`: a float to N places. A `Text` there is written as it is, since a float that is not finite travels as the
///   text Rust writes for it under any places: `NaN`, `inf`, `-inf`;
/// - `+` and `+.N`: Rust's sign, always written (`+0`, `-0`, `+inf`, and `NaN` with none), on an integer, or on a
///   float alone or before its places;
/// - `#.N`: a float to at most N places, with its trailing zeros and then a bare point dropped ([`TrimmedFloat`]'s).
///
/// Under a float's spec, a `Text` of a figure that is not finite is written as Rust writes that float there. A list
/// ([`List`]'s) writes each item under the hole's own spec, `, ` between them, then `, `[`LIST_MORE`] when its
/// producer left more out, and an empty list writes nothing; a spec one of its items cannot take fails the whole hole.
/// `None` when a hole names no param or one with no value, a spec is another or is not one for its value (a venue
/// under `?`: its field's own `Debug` is unknown here), or a brace is unpaired: the caller shows the text it holds
/// instead.
#[must_use]
pub fn render_template(template: &str, names: &[&str], values: &[ParamValue]) -> Option<String> {
    render_template_with(template, names, values, &|_| None)
}

/// [`render_template`], a carried error's hole (no spec) filled with `carried`'s words for its code (the table's,
/// which this crate does not hold).
#[must_use]
pub fn render_template_with(
    template: &str,
    names: &[&str],
    values: &[ParamValue],
    carried: &dyn Fn(ErrorCode) -> Option<String>,
) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("{{").or_else(|| tail.strip_prefix("}}")) {
            out.push_str(&tail[..1]);
            rest = after;
            continue;
        }
        if tail.starts_with('}') {
            return None;
        }
        let close = tail.find('}')?;
        let hole = &tail[1..close];
        let (name, spec) = hole.split_once(':').unwrap_or((hole, ""));
        let value = values.get(names.iter().position(|known| *known == name)?)?;
        write_value(&mut out, value, spec, carried)?;
        rest = &tail[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// A list's items under one spec: `render_template`'s list hole, and [`List`]'s `Display`, so the two write the same
/// bytes. Each item through [`write_value`], `, ` between them, then `, `[`LIST_MORE`] when `more`. `None` when an
/// item does not write, or is itself a list (no reader admits one).
pub(crate) fn write_items(
    out: &mut String,
    items: &[ParamValue],
    more: bool,
    spec: &str,
    carried: &dyn Fn(ErrorCode) -> Option<String>,
) -> Option<()> {
    for (at, item) in items.iter().enumerate() {
        if at > 0 {
            out.push_str(", ");
        }
        if matches!(item, ParamValue::List(_)) {
            return None;
        }
        write_value(out, item, spec, carried)?;
    }
    if more {
        if !items.is_empty() {
            out.push_str(", ");
        }
        out.push_str(LIST_MORE);
    }
    Some(())
}

/// One value under one spec (`render_template`'s list), or `None` for a pair it does not write. A carried error is
/// written as text of its words, a list as its items ([`write_items`]).
fn write_value(
    out: &mut String,
    value: &ParamValue,
    spec: &str,
    carried: &dyn Fn(ErrorCode) -> Option<String>,
) -> Option<()> {
    use ParamValue::{Account, Enum, Error, Float, Int, List, Mount, Order, Symbol, Text};
    use ParamValue::{Uint, Venue};
    if let List(list) = value {
        // A list the table dropped is one it cannot write (`crates/vike-errors/src/interned.rs`'s shortcut).
        let (items, more) = list.get()?;
        // its sub-notes' words as its field handed them (`List`'s `notes_words`), else each one's own
        let notes = field_types::handed_notes(*value, &items, carried);
        let words = |code| field_types::note_words(&notes, code).or_else(|| carried(code));
        return write_items(out, &items, more, spec, &words);
    }
    if render_specs::SPECS.contains(&spec) {
        return render_specs::write(out, value, spec);
    }
    if let Some(rest) = spec.strip_prefix('+') {
        return write_signed(out, value, rest);
    }
    let width = spec.strip_prefix('0').and_then(|w| w.parse::<usize>().ok());
    let places = spec.strip_prefix('.').and_then(|p| p.parse::<usize>().ok());
    let trimmed = spec.strip_prefix("#.").and_then(|p| p.parse::<usize>().ok());
    // A text or a code the table dropped is one it cannot write (`crates/vike-errors/src/interned.rs`'s shortcut), and
    // so is a code of a vocabulary this process was never taught (`crates/vike-errors/src/vocabulary.rs`).
    let text: Option<std::sync::Arc<str>> = match value {
        Text(text) | Symbol(text) | Account(text) | Mount(text) | Order(text) => Some(text.get()?),
        Venue(code) if spec.is_empty() => Some(word_of(VENUE_VOCABULARY, u16::from(*code))?.into()),
        Enum(EnumCode(ty, code)) if spec.is_empty() => Some(word_of(*ty, *code)?.into()),
        Error(code) if matches!(spec, "" | "?") => Some(carried(code.get()?)?.into()),
        _ => None,
    };
    // an identity's `Debug` is its name quoted, as a `String`'s; a venue's and an enum's are their variant names, which
    // no vocabulary holds, so they take no `?`
    let quotes = matches!(value, Text(_) | Symbol(_) | Account(_) | Mount(_) | Order(_) | Error(_));
    let written = match (value, spec, width, places, trimmed) {
        (_, "", ..) if text.is_some() => write!(out, "{}", text?),
        (_, "?", ..) if quotes => write!(out, "{:?}", text?),
        (Int(n), "" | "?", ..) => write!(out, "{n}"),
        (Uint(n), "" | "?", ..) => write!(out, "{n}"),
        (Float(n), "", ..) => write!(out, "{n}"),
        (Float(n), "?", ..) => write!(out, "{n:?}"),
        (Int(n), "x", ..) => write!(out, "{n:x}"),
        (Uint(n), "x", ..) => write!(out, "{n:x}"),
        (Int(n), _, Some(w), ..) => write!(out, "{n:0w$}"),
        (Uint(n), _, Some(w), ..) => write!(out, "{n:0w$}"),
        (Float(n), _, Some(w), ..) => write!(out, "{n:0w$}"),
        (Float(n), _, _, Some(p), _) => write!(out, "{n:.p$}"),
        // `ParamValue::float`'s text of a figure that is not finite, which Rust writes the same under `.N`.
        (Text(_), _, _, Some(_), _) => write!(out, "{}", text?),
        (Float(_) | Text(_), _, _, _, Some(p)) => {
            field_types::write_trimmed(out, figure(value)?, p)
        }
        _ => return None,
    };
    written.ok()
}

/// One value under `+` and the spec after it (`rest`): Rust's sign, always written, on an integer alone or on a float
/// alone or before `.N` (`render_template`'s list).
fn write_signed(out: &mut String, value: &ParamValue, rest: &str) -> Option<()> {
    let places = rest.strip_prefix('.').and_then(|p| p.parse::<usize>().ok());
    let written = match (value, rest, places) {
        (ParamValue::Int(n), "", _) => write!(out, "{n:+}"),
        (ParamValue::Uint(n), "", _) => write!(out, "{n:+}"),
        (_, "", _) => write!(out, "{:+}", figure(value)?),
        (_, _, Some(p)) => write!(out, "{:+.p$}", figure(value)?),
        _ => return None,
    };
    written.ok()
}

/// The float a float's spec writes: a `Float`'s, or the one that `ParamValue::float`'s text of a figure that is not
/// finite names (`NaN`, `inf`, `-inf`). `None` for any other value, a text that names a finite figure included: a
/// finite float never travels as text.
fn figure(value: &ParamValue) -> Option<f64> {
    match value {
        ParamValue::Float(n) => Some(*n),
        ParamValue::Text(text) => text.get()?.parse::<f64>().ok().filter(|n| !n.is_finite()),
        _ => None,
    }
}

#[path = "lib_tests.rs"]
#[cfg(test)]
mod lib_tests;
