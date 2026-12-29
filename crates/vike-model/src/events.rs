//! Immutable order/fill/position events. Exact port of `exec/events.py`.
//!
//! Every type is a plain value struct (Clone, no interior refs) so events are copy-safe across
//! the channel boundary — the Rust twin of Python's frozen-dataclass rule. The `Event` enum is
//! the tagged union the core loop consumes; fixtures serialize it with a `"type"` tag.
//!
//! ## A venue is typed, a symbol is interned (and what MUST NOT be either)
//!
//! `venue` is a [`Venue`]: a closed set, one byte, compared without reading text, and serialized as its word (the
//! bytes the interned text wrote, so a journal, a ring and a fixture read and write what they always did). A word that
//! is no venue of this build refuses the record, naming it.
//!
//! `symbol` is interned ([`Symbol`], the one interned type for an instrument name): 8-byte `Copy`, equal by pointer
//! first, serde writes the text. Its process table **never frees** an interned string, so interning is only sound for
//! fields whose set of *distinct values over a process lifetime* is BOUNDED. That holds here:
//! - symbol: bounded by *distinct instruments subscribed per session*. Crypto is a handful.
//!   Polymarket's `symbol` is the 77-char `token_id`, but it is minted **per market, reused on
//!   every tick/fill of that market** — so the interned set = distinct markets subscribed
//!   (hundreds–low-thousands per session ⇒ single-digit MB), NOT trade count.
//!
//! This is exactly why `trade_id` is NOT interned: it is minted **per fill**, unbounded, so a
//! `Symbol` there would leak without bound (another engine shipped and then reverted precisely this bug —
//! its `TradeId` moved off its interned type to a stack string). High-cardinality / per-event id fields
//! use `CompactString`; only bounded, repeated label fields use `Symbol`. Do not intern secrets
//! (they can't be zeroized) or free text. See [`prewarm_interner`] for the one-time init cost.
//!
//! [`TradeId`] preserves that property: a venue's id is held as a [`CompactString`], and the id a paper book
//! mints is held as its order's key and its count, a value like any other. Neither is interned, and there is
//! no global table.
//!
//! ## An order is named by its key
//!
//! Every event's `order_client_id` is an [`OrderIdKey`] (decision 0317, plan D's N5″-5): numbers under the table of
//! the process that holds the event, copied, never text. Its text is rendered where it leaves (a venue's request, a
//! person's line) and its serde is that text through the table a scope names
//! ([`crate::orders::client_id::with_order_table`]), so a journal, a snapshot and a frame keep their bytes.

use std::cmp::Ordering;
use std::fmt;

use arrayvec::ArrayString;
use compact_str::CompactString;
use serde::{Deserialize, Serialize};
use vike_marketdata::Symbol;

use crate::accounts::account_keys::AccountRef;
use crate::orders::client_id::{
    ORDER_CLIENT_ID_INLINE_LEN, OrderIdKey, OrderSessionsRead, OrderSessionsRender,
};
use crate::{OrderClientId, Venue};

/// A venue execution id that **cannot be empty**.
///
/// ## Why this is a type and not a validated `CompactString`
///
/// `trade_id` is the dedup key for the whole money lane. `Engine::on_event` guards
/// `Account::apply_fill` with it, and `vike_execution::recon::diff` decides whether a venue-reported
/// fill is already known by looking it up in `seen_trade_ids`. Both guards used to read
/// `if !fill.trade_id.is_empty()` — so an EMPTY id did not merely dedup badly, it **skipped dedup
/// entirely** and the fill was applied unconditionally. Measured consequence on a live daemon:
/// re-applied fills double-booked commission and realized PnL. On the recon side an empty id is
/// worse still: it can never match `seen_trade_ids`, so it manufactures a `MissingFill`
/// divergence, and `MissingFill` is one of the two kinds `hybrid` policy AUTO-APPLIES.
///
/// Empty ids were produced, not hypothetical: five venue mappers reached the field through
/// `unwrap_or_default()`, which on a string is `""`.
///
/// The cure is the ONE omission that turns every such site into a compile error: this type
/// deliberately implements **no [`Default`]**. `unwrap_or_default()` therefore cannot name it, and
/// the sites are found by the compiler instead of by grep — including sites a future adapter author
/// has not written yet. Other engines reach the same property the same way (a trade-id constructor that rejects
/// `""`, and a non-`Option` trade id on both the fill event and the fill report).
///
/// ## Constructing one
///
/// | you have | use | on empty |
/// |---|---|---|
/// | venue wire data | [`TradeId::new`] | `Err(`[`TradeIdError`]`)` — caller decides |
/// | a source literal | `"t1".into()` | panics (a source bug, not venue data) |
/// | a synthesized id | [`TradeId::prefixed`] | unreachable — non-empty by construction |
/// | a paper book's fill | [`TradeId::paper`] | unreachable — non-empty by construction |
///
/// There is deliberately **no** `From<String>`, no `From<&str>` for a non-`'static` lifetime and no
/// panicking `new`. That split is load-bearing rather than stylistic: venue JSON borrows from the
/// parsed document and is never `&'static`, so `From<&'static str>` accepts test/source literals
/// while every wire value is forced through the fallible [`TradeId::new`]. A venue mapper on the
/// ingest path must therefore handle the malformed-frame case explicitly, and CANNOT reach a
/// panicking constructor — a malformed frame must never kill a live daemon (the same rule the
/// hostile-venue finiteness guard follows: refuse the event, keep the process).
///
/// ## A paper book's id is numbers, its text written only where text is needed
///
/// The id a paper book mints for a fill, `paper-<order client id>-<n>`, is held as the order's KEY ([`OrderIdKey`],
/// decision 0317) and the book's count `n`: minting it copies them, and a history core, which reads no trade id (its
/// own book's fills skip both ledgers, and a strategy's fill row carries none), never writes its text. The text is
/// written where bytes are, through the table the key belongs to: [`TradeId::text_in`] (a ledger's key, a reconcile
/// set, a comparison with venue text) and, through the table a scope names
/// ([`crate::orders::client_id::with_order_table`]), serde (a journal, a snapshot, a frame), [`TradeId::text`] and
/// [`fmt::Display`] (a log, a report), byte for byte the text the format macros wrote
/// (`crates/vike-model/tests/trade_id_cannot_be_empty.rs`'s `paper_is_the_format_macros_byte_for_byte`). A paper id
/// with no table in scope serializes to an error and displays its key's numbers, never a guessed text. A trade lease
/// writes no text for it at all: its key crosses as every key there, the sender's numbers, beside its count (the
/// `Serialize` impl).
///
/// **One text has ONE form under a table.** A text of the paper shape (`paper-`, a name, `-`, the canonical decimal
/// digits of a `u64`) read while a table is in scope (a journal's or a snapshot's serde, a test's) is held as numbers
/// in it, any other as text; with no table in scope it is held as text. Within one table two ids are equal exactly when
/// their texts are, and [`Hash`] agrees with that equality: a journal's `"paper-…-7"` read back in its table equals the
/// book's [`TradeId::paper`] it was written from. [`Ord`] is the texts' order, a paper id's read through the table in
/// scope (with none, the process's order stands in for it). There is no `Deref` to `str` and no `Borrow<str>`: a table
/// keyed by text is asked by [`TradeId::text_in`].
#[derive(Clone, PartialEq, Eq)]
pub struct TradeId(Repr);

#[derive(Clone, PartialEq, Eq)]
enum Repr {
    /// `paper-<order>-<n>`: the order's key and the book's count.
    Paper { order: OrderIdKey, n: u64 },
    /// Every other id, as its text.
    Text(CompactString),
}

/// By the numbers of a paper id (its key's session row and number, its count) and the text of a text id: equal ids
/// hash alike, under one table, as [`PartialEq`] compares them (the key has no `Hash` of its own: nothing in the core
/// hashes an order by it).
impl std::hash::Hash for TradeId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match &self.0 {
            Repr::Paper { order, n } => {
                state.write_u8(0);
                state.write_u32(order.session());
                state.write_u64(order.number());
                state.write_u64(*n);
            }
            Repr::Text(text) => {
                state.write_u8(1);
                text.hash(state);
            }
        }
    }
}

/// The prefix of a paper book's id.
const PAPER_PREFIX: &str = "paper-";

/// The longest paper id's text written on the stack: the prefix, an inline name, `-` and a `u64`'s 20 digits (a
/// longer name's is written on the heap).
const PAPER_TEXT_LEN: usize = PAPER_PREFIX.len() + ORDER_CLIENT_ID_INLINE_LEN + 1 + 20;

/// A `trade_id` was empty. Carried as an error rather than panicking because the producer is a
/// venue frame on the live ingest path — see [`TradeId`]'s constructor table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeIdError;

impl std::fmt::Display for TradeIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("trade_id is empty (it is the fill dedup key and cannot be)")
    }
}

impl std::error::Error for TradeIdError {}

impl TradeId {
    /// The wire constructor: refuses an empty id. Use this for anything read off a venue frame.
    ///
    /// The caller decides what an empty id means for THAT venue — drop the event, synthesize a
    /// deterministic id, or propagate. There is no default answer because there is no answer that
    /// is right for every venue.
    pub fn new(value: impl AsRef<str>) -> Result<Self, TradeIdError> {
        let s = value.as_ref();
        if s.is_empty() {
            return Err(TradeIdError);
        }
        Ok(Self::paper_in_scope(s).unwrap_or_else(|| Self(Repr::Text(CompactString::new(s)))))
    }

    /// A synthesized id built from a NON-EMPTY static prefix — infallible **by construction**,
    /// because a non-empty prefix cannot yield an empty result however `rest` renders.
    ///
    /// This is the sanctioned shape for every id vike mints itself from text (`EXT-ORD-…`, `NETRA-…`; a paper book's
    /// is [`Self::paper`]), and it exists so those sites need neither an `unwrap` nor a `Result` they would
    /// only ever discard. ⚠ A synthesized id must be a function of fields that are STABLE across a
    /// replay — never a wall-clock timestamp or an in-process counter, both of which differ on the
    /// second run and so defeat the dedup the id exists to feed.
    ///
    /// # Panics
    /// If `prefix` is empty. `prefix` is `&'static str`, so that is a source-level bug reachable by
    /// any test touching the call site, never a venue-data condition.
    pub fn prefixed(prefix: &'static str, rest: impl std::fmt::Display) -> Self {
        assert!(!prefix.is_empty(), "TradeId::prefixed needs a non-empty static prefix");
        // Formatted straight into the id (inline up to 24 bytes): no `String` built and copied. The text is the
        // same `Display` output byte for byte (`crates/vike-model/tests/trade_id_cannot_be_empty.rs`'s
        // `prefixed_text_is_the_format_macros_byte_for_byte`); a text of the paper shape takes that form.
        let text = compact_str::format_compact!("{prefix}{rest}");
        Self::paper_in_scope(&text).unwrap_or(Self(Repr::Text(text)))
    }

    /// **The id of a paper book's fill `n` of the order `order`**: the text `paper-<order>-<n>`, held as the two values
    /// (a copy of the key, no allocation, no text written).
    #[inline]
    pub fn paper(order: OrderIdKey, n: u64) -> Self {
        Self(Repr::Paper { order, n })
    }

    /// The paper form of `text` read in `sessions` when it has the paper shape (the type's doc): `paper-`, a name, `-`,
    /// and digits that are exactly a `u64`'s decimal (no sign, no leading zero), so writing it back gives `text` byte
    /// for byte. The name is everything up to the LAST `-`: digits hold none.
    pub fn paper_of_text(text: &str, sessions: &dyn OrderSessionsRead) -> Option<Self> {
        let (name, n) = Self::paper_text_parts(text)?;
        Some(Self(Repr::Paper { order: sessions.parse(name), n }))
    }

    /// The paper shape of `text` read with no table ([`Self::paper_of_text`] before its parse): its order's TEXT and
    /// its count, `None` when it has not the shape. What a writer with no read face writes a paper id held as text by
    /// (`vike_journal`'s codec: the bytes its key would write, since a key writes the bytes its text does).
    pub fn paper_text_parts(text: &str) -> Option<(&str, u64)> {
        let (name, digits) = text.strip_prefix(PAPER_PREFIX)?.rsplit_once('-')?;
        let canonical = !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && (digits.len() == 1 || !digits.starts_with('0'));
        if !canonical {
            return None;
        }
        let n = digits.parse::<u64>().ok()?; // only an overflow past `u64::MAX` refuses here
        Some((name, n))
    }

    /// [`Self::paper_of_text`] in the table in scope, `None` outside every scope (the text is then held as text).
    fn paper_in_scope(text: &str) -> Option<Self> {
        if !text.starts_with(PAPER_PREFIX) {
            return None;
        }
        crate::orders::client_id::in_read_scope(|t| Self::paper_of_text(text, t?))
    }

    /// The id's text, a paper id's order rendered by `sessions`, the table its key belongs to: borrowed from a text id,
    /// written on the stack for a paper id whose name is inline. Never empty.
    #[inline]
    pub fn text_in<S: OrderSessionsRender + ?Sized>(&self, sessions: &S) -> TradeIdText<'_> {
        match &self.0 {
            Repr::Text(text) => TradeIdText(TextRepr::Borrowed(text.as_str())),
            Repr::Paper { order, n } => paper_text(&sessions.render(*order), *n),
        }
    }

    /// [`Self::text_in`] through the table in scope ([`crate::orders::client_id::with_order_table`]). A paper id with
    /// no table in scope writes its key's numbers (never a text of ours), which a debug build refuses: hand the table
    /// to [`Self::text_in`] there.
    #[inline]
    pub fn text(&self) -> TradeIdText<'_> {
        match &self.0 {
            Repr::Text(text) => TradeIdText(TextRepr::Borrowed(text.as_str())),
            Repr::Paper { order, n } => crate::orders::client_id::in_scope(|t| match t {
                Some(t) => paper_text(&t.render(*order), *n),
                None => {
                    debug_assert!(
                        false,
                        "a paper trade id's text asked with no order table in scope"
                    );
                    TradeIdText(TextRepr::Owned(paper_numbers(*order, *n)))
                }
            }),
        }
    }

    /// A paper id's two values, `(order, n)`, or `None` for an id held as its text. A typed journal (format 39,
    /// decision 0316) writes a paper id as these and builds it back with [`TradeId::paper`]: the same id, by the
    /// "one text has ONE form" rule above.
    #[inline]
    pub fn paper_parts(&self) -> Option<(OrderIdKey, u64)> {
        match &self.0 {
            Repr::Paper { order, n } => Some((*order, *n)),
            Repr::Text(_) => None,
        }
    }

    /// True when this id's text starts with `prefix` (one of the synthetic namespaces vike mints). Useful for
    /// reporting; never for correctness. A paper id's is its prefix's.
    pub fn starts_with(&self, prefix: &str) -> bool {
        match &self.0 {
            Repr::Text(text) => text.starts_with(prefix),
            Repr::Paper { .. } => PAPER_PREFIX.starts_with(prefix),
        }
    }
}

/// A paper id with no table to render its order: `paper-#<session row>.<number><suffix>-<n>`, for a log line only.
fn paper_numbers(order: OrderIdKey, n: u64) -> CompactString {
    let suffix = order.suffix().write();
    compact_str::format_compact!(
        "{PAPER_PREFIX}#{}.{}{}-{n}",
        order.session(),
        order.number(),
        suffix.as_str()
    )
}

/// `paper-<order>-<n>`: on the stack when the name is inline, on the heap past it.
fn paper_text(order: &OrderClientId, n: u64) -> TradeIdText<'static> {
    if order.len() <= ORDER_CLIENT_ID_INLINE_LEN {
        TradeIdText(TextRepr::Written(paper_text_inline(order, n)))
    } else {
        TradeIdText(TextRepr::Owned(compact_str::format_compact!("{PAPER_PREFIX}{order}-{n}")))
    }
}

/// `paper-<order>-<n>` of an inline name, written without the formatter: the digits from the last, then one append
/// each.
fn paper_text_inline(order: &OrderClientId, n: u64) -> ArrayString<PAPER_TEXT_LEN> {
    // u64::MAX has 20 decimal digits, written from the last
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut left = n;
    loop {
        at -= 1;
        digits[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    // the digits are `b'0'..=b'9'` by construction, so always UTF-8 (no panic site: the empty default is never taken)
    let digits = std::str::from_utf8(&digits[at..]);
    debug_assert!(digits.is_ok(), "decimal digits are ASCII");
    let mut text = ArrayString::new();
    // a paper id's name is inline, so its text fits by construction (`PAPER_TEXT_LEN`): no push can refuse
    for part in [PAPER_PREFIX, order.as_str(), "-", digits.unwrap_or_default()] {
        let pushed = text.try_push_str(part);
        debug_assert!(pushed.is_ok(), "a paper id's text fits PAPER_TEXT_LEN");
    }
    text
}

/// A [`TradeId`]'s text ([`TradeId::text`]): derefs to `str`, borrowed from a text id or written for a paper id.
pub struct TradeIdText<'a>(TextRepr<'a>);

enum TextRepr<'a> {
    Borrowed(&'a str),
    Written(ArrayString<PAPER_TEXT_LEN>),
    /// A paper id whose name is longer than an inline one, or whose key had no table to render it.
    Owned(CompactString),
}

impl TradeIdText<'_> {
    /// The text as a `str`.
    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            TextRepr::Borrowed(text) => text,
            TextRepr::Written(text) => text.as_str(),
            TextRepr::Owned(text) => text.as_str(),
        }
    }
}

impl std::ops::Deref for TradeIdText<'_> {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for TradeIdText<'_> {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<str> for TradeIdText<'_> {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for TradeIdText<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl fmt::Display for TradeIdText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for TradeIdText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl TradeId {
    /// The text through the table in scope, `None` for a paper id with no table in scope: what serde, `Display` and
    /// a comparison with text read, so none of them guesses a paper id's text.
    fn text_in_scope(&self) -> Option<TradeIdText<'_>> {
        match &self.0 {
            Repr::Text(text) => Some(TradeIdText(TextRepr::Borrowed(text.as_str()))),
            Repr::Paper { order, n } => {
                crate::orders::client_id::in_scope(|t| Some(paper_text(&t?.render(*order), *n)))
            }
        }
    }
}

impl fmt::Display for TradeId {
    /// The text; a paper id with no table in scope, its key's numbers (a log line's, never a contract).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.text_in_scope(), &self.0) {
            (Some(text), _) => f.write_str(&text),
            (None, Repr::Paper { order, n }) => f.write_str(&paper_numbers(*order, *n)),
            (None, Repr::Text(text)) => f.write_str(text),
        }
    }
}

impl fmt::Debug for TradeId {
    /// `TradeId("<text>")`, as the derive over the text printed ([`fmt::Display`]'s text).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TradeId").field(&self.to_string()).finish()
    }
}

impl PartialEq<str> for TradeId {
    /// A paper id equals a text only through the table in scope; with none it equals no text.
    fn eq(&self, other: &str) -> bool {
        self.text_in_scope().is_some_and(|text| *text == *other)
    }
}

impl PartialEq<&str> for TradeId {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}

impl PartialEq<String> for TradeId {
    fn eq(&self, other: &String) -> bool {
        *self == **other
    }
}

impl PartialOrd for TradeId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TradeId {
    /// The texts' order, as the text field ordered: a paper id's text through the table in scope. With none, a paper
    /// id's text cannot be read, so the process's order stands in (between paper ids their keys', then their counts';
    /// a paper id before a text one). Nothing written depends on an id's place.
    fn cmp(&self, other: &Self) -> Ordering {
        if let (Repr::Text(a), Repr::Text(b)) = (&self.0, &other.0) {
            return a.as_str().cmp(b.as_str());
        }
        if let (Some(a), Some(b)) = (self.text_in_scope(), other.text_in_scope()) {
            return a.as_str().cmp(b.as_str());
        }
        match (&self.0, &other.0) {
            (Repr::Paper { order: a, n: m }, Repr::Paper { order: b, n }) => (a, m).cmp(&(b, n)),
            (Repr::Paper { .. }, _) => Ordering::Less,
            (_, Repr::Paper { .. }) => Ordering::Greater,
            (Repr::Text(a), Repr::Text(b)) => a.as_str().cmp(b.as_str()),
        }
    }
}

/// Source literals only — see [`TradeId`]'s constructor table for why this is `&'static str` and
/// not `&str`.
///
/// # Panics
/// If the literal is empty. Unreachable from venue data: a borrowed JSON string is never
/// `&'static`, so this impl does not apply to it and [`TradeId::new`] is the only way in.
impl From<&'static str> for TradeId {
    fn from(s: &'static str) -> Self {
        assert!(!s.is_empty(), "an empty trade_id literal is a source bug — see TradeId");
        Self::paper_in_scope(s).unwrap_or_else(|| Self(Repr::Text(CompactString::const_new(s))))
    }
}

/// The text, byte for byte the string the field was: a journal, a snapshot and a frame read and write what they did.
/// A paper id renders its order through the table in scope, an error outside one (its key's own rule). In a trade
/// lease's scope ([`crate::orders::client_id::with_order_lease`]) a paper id is `[key, n]` instead: its key as every key
/// there, its sender's numbers, and its count (decision 0317's N5″ amendment), never its text.
impl Serialize for TradeId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Repr::Paper { order, n } = &self.0
            && crate::orders::client_id::in_lease()
        {
            return (order, n).serialize(serializer);
        }
        let Some(text) = self.text_in_scope() else {
            // not-a-refusal: a program serialized a paper trade id with no table in scope (a bug), no person's input
            return Err(serde::ser::Error::custom(
                "a paper trade id serialized outside its order table's scope",
            ));
        };
        serializer.serialize_str(&text)
    }
}

/// Refuses an empty id on the way IN, so neither a hostile venue nor a legacy journal row can
/// smuggle back the value the type exists to forbid.
///
/// ⚠ A pre-existing journal row whose `trade_id` is `""` therefore fails to deserialize
/// rather than loading as an un-dedupable fill. That is the intended direction — such a row is
/// exactly the garbage this change eliminates — and nothing degrades per row: in a command journal
/// `crates/vike-journal/src/writer/offline.rs`'s `Journal::read_all` halts at the first
/// frame that does not parse (`JournalCorruptCause::ParseFailed`) and returns only the records before it,
/// while a `kind=exec_fill` store row never reaches this impl, because
/// `crates/vike-data/src/exec_log.rs`'s `ExecFillRow` keeps `trade_id` a plain `String`.
impl<'de> Deserialize<'de> for TradeId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if crate::orders::client_id::in_lease() {
            return d.deserialize_any(LeaseTradeId);
        }
        let cow = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        TradeId::new(cow.as_ref()).map_err(serde::de::Error::custom)
    }
}

/// A trade lease's [`TradeId`] (its `Serialize`): a text, or a paper id's `[key, n]`, the key its sender's numbers read
/// through the lease in scope.
struct LeaseTradeId;

impl<'de> serde::de::Visitor<'de> for LeaseTradeId {
    type Value = TradeId;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a trade id's text, or a paper trade id's order key and count")
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<TradeId, E> {
        TradeId::new(text).map_err(E::custom)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<TradeId, A::Error> {
        use serde::de::Error;
        let order: OrderIdKey =
            seq.next_element()?.ok_or_else(|| A::Error::invalid_length(0, &self))?;
        let n: u64 = seq.next_element()?.ok_or_else(|| A::Error::invalid_length(1, &self))?;
        // a third element is a peer's bug, refused rather than left unread
        if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
            return Err(A::Error::invalid_length(3, &self));
        }
        Ok(TradeId::paper(order, n))
    }
}

/// [`PositionLiquidated::trade_id`]'s reader: `""`, what the field wrote for "no id" while it was text, reads `None`;
/// any other value reads as [`TradeId`]'s own `Deserialize` does (which refuses `""`).
fn liquidation_trade_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<TradeId>, D::Error> {
    if crate::orders::client_id::in_lease() {
        return d.deserialize_any(LiquidationTradeId);
    }
    let cow = <std::borrow::Cow<'de, str>>::deserialize(d)?;
    if cow.is_empty() {
        return Ok(None);
    }
    TradeId::new(cow.as_ref()).map(Some).map_err(serde::de::Error::custom)
}

/// [`liquidation_trade_id`] in a trade lease: [`LeaseTradeId`]'s forms, `""` read as `None`.
struct LiquidationTradeId;

impl<'de> serde::de::Visitor<'de> for LiquidationTradeId {
    type Value = Option<TradeId>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a trade id's text (\"\" for none), or a paper trade id's order key and count")
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Option<TradeId>, E> {
        if text.is_empty() {
            return Ok(None);
        }
        TradeId::new(text).map(Some).map_err(E::custom)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<Option<TradeId>, A::Error> {
        <LeaseTradeId as serde::de::Visitor<'de>>::visit_seq(LeaseTradeId, seq).map(Some)
    }
}

/// Build the process-wide [`Symbol`] table NOW, off the hot path.
///
/// The first interning of a non-empty text builds the table (`""` takes none). Under `ustr`, the
/// interner these events carried until 2026-11-20, that first use built an arena: a measured
/// **~3.2 ms one-time cost** (vike-core `runtime_latency`: hop #0 = 3.19 ms, every later hop
/// sub-µs). [`Symbol`]'s table is a lock and an empty map, so little is left to move, and the core
/// still calls this once at startup (in `spawn_core_multi`) so the first *live* fill/quote never
/// pays it. It interns `"USD"`, a code nearly every ledger names, so the entry is one a process
/// keeps anyway. Idempotent.
pub fn prewarm_interner() {
    let _ = Symbol::new("USD");
}

/// Closed-set strong type for `position_side` (a plain integer enum, not a
/// string). Wire form stays `"BOTH"/"LONG"/"SHORT"` via `rename_all`, so fixtures/journal are
/// byte-identical. Code names a VARIANT (`PositionSide::Both`); a word that arrives as DATA goes
/// through [`PositionSide::from_word_or_both`], the one string door. `Display` renders the wire word. On a lease that
/// numbers names it is its code ([`PositionSide::code`], `crate::lease_names`); the derive below is the word form
/// (`remote = "Self"`), which the hand impls call everywhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE", remote = "Self")]
pub enum PositionSide {
    /// One-way / spot (Python `"BOTH"`).
    #[default]
    Both,
    Long,
    Short,
}

impl Serialize for PositionSide {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return s.serialize_u8(self.code());
        }
        PositionSide::serialize(self, s)
    }
}

impl<'de> Deserialize<'de> for PositionSide {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::get_code(
                d,
                PositionSide::from_code,
                "a position side's code",
            );
        }
        PositionSide::deserialize(d)
    }
}

impl std::fmt::Display for PositionSide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PositionSide::Both => "BOTH",
            PositionSide::Long => "LONG",
            PositionSide::Short => "SHORT",
        })
    }
}

impl PositionSide {
    /// Decode a position-side WORD that arrives as data (a fixture, a persisted row, a venue
    /// label). Exact, case-sensitive match: `"LONG"` → `Long`, `"SHORT"` → `Short`, and EVERY other
    /// input — `"BOTH"`, the legacy empty string, an unknown or lower-case word — → `Both`, silently.
    /// The fold to `Both` is the existing behaviour (this body was `From<&str>` until that impl
    /// was removed so a literal could not take the door unnoticed); it is kept, not endorsed: a
    /// caller that must refuse an unknown word decodes with serde, which is strict.
    pub fn from_word_or_both(s: &str) -> PositionSide {
        match s {
            "LONG" => PositionSide::Long,
            "SHORT" => PositionSide::Short,
            _ => PositionSide::Both, // "BOTH" and legacy empty/unknown → net/spot
        }
    }

    /// Its code on a lease that numbers names, and in the trade lease's compact form.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            PositionSide::Both => 0,
            PositionSide::Long => 1,
            PositionSide::Short => 2,
        }
    }

    /// The side whose [`Self::code`] is `code`; `None` for any other.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<PositionSide> {
        match code {
            0 => Some(PositionSide::Both),
            1 => Some(PositionSide::Long),
            2 => Some(PositionSide::Short),
            _ => None,
        }
    }

    /// The side whose upper-case word ([`std::fmt::Display`]) is exactly `word`; `None` for any other text (the strict
    /// twin of [`PositionSide::from_word_or_both`]).
    #[must_use]
    pub fn from_word(word: &str) -> Option<PositionSide> {
        Some(match word {
            "BOTH" => PositionSide::Both,
            "LONG" => PositionSide::Long,
            "SHORT" => PositionSide::Short,
            _ => return None,
        })
    }

    /// The venue-correct SIGNED size of a position of `size` on this side (long positive). A
    /// one-way or paper position carries its direction in the SIGN of `size` (its side is always
    /// `Both`, so a short is a NEGATIVE size: "sign rides in the signed size"); a hedge-mode perp
    /// carries it in the side (`Long`/`Short`) with a magnitude size. So the side is read only as a
    /// hedge-mode override, and otherwise the sign is trusted. (Reading the side alone rendered every
    /// short as a long with inverted P/L, and made Close/Reverse pick the wrong side.)
    #[must_use]
    pub fn signed_size(self, size: f64) -> f64 {
        match self {
            PositionSide::Short => -size.abs(),
            PositionSide::Long => size.abs(),
            PositionSide::Both => size, // one-way: already signed
        }
    }
}

/// Closed-set strong type for `liquidity_side`. Wire form stays lowercase `"maker"`/`"taker"`;
/// the venue-not-surfaced case is the empty string `""` (FX / prediction venues often don't
/// report liquidity), so fixtures/journal stay byte-identical. Manual serde because the empty
/// `Unknown` variant can't be expressed with `rename_all`. `From<&str>`/`Display`/`is_maker`
/// bridge the existing construction (`"maker".into()`) and read (`== "maker"`) sites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LiquiditySide {
    Maker,
    Taker,
    /// Venue did not surface liquidity — serializes as `""`.
    #[default]
    Unknown,
}

impl LiquiditySide {
    /// The side of a fill whose venue says maker or taker as a flag: `Maker` when `maker`, else
    /// `Taker` (never `Unknown`: a venue that sets the flag has surfaced the liquidity).
    #[must_use]
    pub const fn from_maker(maker: bool) -> LiquiditySide {
        if maker { LiquiditySide::Maker } else { LiquiditySide::Taker }
    }

    /// True only for a confirmed maker fill — the `liquidity_side == "maker"` twin.
    pub fn is_maker(self) -> bool {
        matches!(self, LiquiditySide::Maker)
    }
    fn as_wire(self) -> &'static str {
        match self {
            LiquiditySide::Maker => "maker",
            LiquiditySide::Taker => "taker",
            LiquiditySide::Unknown => "",
        }
    }

    /// Its code on a lease that numbers names (`crate::lease_names`), and in the trade lease's compact form.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            LiquiditySide::Maker => 0,
            LiquiditySide::Taker => 1,
            LiquiditySide::Unknown => 2,
        }
    }

    /// The side whose [`Self::code`] is `code`; `None` for any other.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<LiquiditySide> {
        match code {
            0 => Some(LiquiditySide::Maker),
            1 => Some(LiquiditySide::Taker),
            2 => Some(LiquiditySide::Unknown),
            _ => None,
        }
    }

    /// The side whose word ([`std::fmt::Display`]) is exactly `word`, `""` for [`LiquiditySide::Unknown`]; `None` for
    /// any other text (the strict twin of `From<&str>`, which folds it to `Unknown`).
    #[must_use]
    pub fn from_word(word: &str) -> Option<LiquiditySide> {
        Some(match word {
            "maker" => LiquiditySide::Maker,
            "taker" => LiquiditySide::Taker,
            "" => LiquiditySide::Unknown,
            _ => return None,
        })
    }
}

impl std::fmt::Display for LiquiditySide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_wire())
    }
}

impl From<&str> for LiquiditySide {
    fn from(s: &str) -> Self {
        match s {
            "maker" => LiquiditySide::Maker,
            "taker" => LiquiditySide::Taker,
            _ => LiquiditySide::Unknown, // "" and any legacy/unknown label → not surfaced
        }
    }
}

impl From<String> for LiquiditySide {
    fn from(s: String) -> Self {
        LiquiditySide::from(s.as_str())
    }
}

impl Serialize for LiquiditySide {
    /// Its word; on a lease that numbers names, its code ([`LiquiditySide::code`]).
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return s.serialize_u8(self.code());
        }
        s.serialize_str(self.as_wire())
    }
}

impl<'de> Deserialize<'de> for LiquiditySide {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::get_code(
                d,
                LiquiditySide::from_code,
                "a liquidity side's code",
            );
        }
        let cow = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        Ok(LiquiditySide::from(cow.as_ref()))
    }
}

/// One execution (partial or full). `mark_price` for perp funding/liq pricing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FillEvent {
    /// Venue execution id — the dedup key across reconnects. This is vike's `ExecId`; it maps to
    /// FIX `ExecID(17)` but ONLY on Trade (fill) reports. FIX carries an ExecID on EVERY execution
    /// report (ack/cancel/reject/pending too), so no rename is needed here — instead a future FIX
    /// adapter reserves a report-level exec-id on the lifecycle events below (§7.4).
    pub trade_id: TradeId,
    pub order_client_id: OrderIdKey,
    pub venue: Venue,
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: Symbol,
    pub side: i32,
    pub last_qty: f64,
    pub last_price: f64,
    /// SIGNED: > 0 = charge/cost, < 0 = maker rebate/income (Account nets into balance)
    #[serde(default)]
    pub commission: f64,
    /// Commission currency of `commission` (e.g. "BNB", "USDT"), when the venue surfaces it, parsed once
    /// where the venue's answer enters (`crate::Asset`). `None` = not surfaced (single-ccy or unknown
    /// venue) → the per-asset ledger is not attributed and behavior is byte-identical to before
    /// this field existed. It crosses as its word (`crate::asset_stated`), and `skip_serializing_if`
    /// keeps it out of the wire/journal/fixtures when unstated, so r1/r5/r7 parity JSON gains no key.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::asset_stated")]
    pub commission_asset: Option<crate::Asset>,
    /// 'maker' | 'taker' | '' (venue did not surface it)
    #[serde(default)]
    pub liquidity_side: LiquiditySide,
    #[serde(default)]
    pub timestamp: i64,
    #[serde(default)]
    pub mark_price: Option<f64>,
    /// 'BOTH' one-way/spot | 'LONG' | 'SHORT' (hedge perps)
    #[serde(default = "default_both")]
    pub position_side: PositionSide,
}

fn default_both() -> PositionSide {
    PositionSide::Both
}

// --- order lifecycle events ---------------------------------------------------------------
// §7.4 FIX-prep, RESERVE when a FIX adapter lands (NOT now — it would add an unused `Option` to all
// ~51 event-construction sites for zero current value): an optional report-level `exec_id` here
// (FIX ExecID(17) on non-fill reports) + `orig_order_client_id` on OrderRequest (FIX OrigClOrdID(41),
// the cancel/replace modify chain). Crypto favors cancel+new, so neither is exercised yet.

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderSubmitted {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderAccepted {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub venue_order_id: Option<crate::OrderVenueId>,
    #[serde(default)]
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderRejected {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
    /// The TYPED reason, when the refusal is one the node acts on beyond ending the order (see
    /// [`RejectCause`]). `None` is every refusal that says nothing more than its `error`, and every producer written
    /// before the field.
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every event without a cause serializes to
    /// EXACTLY the bytes it always did (journal segments, gateway rings, fixtures), an older reader
    /// ignores the key, and an older record reads back as `None`
    /// (`reject_event_tests::an_uncaused_rejection_is_byte_identical`). A cause word this build does
    /// not know (a newer node's) reads as `None` (`cause_or_none`), never as an undecodable event.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "cause_or_none")]
    pub cause: Option<RejectCause>,
    /// The refusal as it travels (decision 0319): its catalog id's number and typed params, which a screen puts
    /// into words (`vike_errors_table::shown_of`). An event carries no words (SPEC_NO_TEXT §5, the 4c step: its `reason`
    /// and `refusal_id` are gone). `None` from a producer that states none and from every record written before the
    /// field. Serde: skipped while `None`, so every event without one keeps its bytes; an error this build cannot read
    /// is `None` (`vike_errors::error_or_none`), never an undecodable event. A [`vike_errors::NestedError`] handle (8
    /// bytes, `Copy`, its serde bytes the `ErrorCode`'s): `Event` stays within its size pin
    /// (`crates/vike-execution/src/lanes.rs`), allocates nothing for a refusal and has no drop glue for it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::nested::option::serialize"
    )]
    pub error: Option<vike_errors::NestedError>,
}

/// [`OrderRejected::cause`]'s reader: a cause this build knows, and `None` for anything else (a newer
/// build's variant, whatever its shape), so an older reader decodes a newer node's rejection and keeps
/// its `error`. A relay that re-encodes the event then writes no cause, which every reader reads.
fn cause_or_none<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<RejectCause>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum CauseOnTheWire {
        Known(RejectCause),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(match Option::<CauseOnTheWire>::deserialize(deserializer)? {
        Some(CauseOnTheWire::Known(cause)) => Some(cause),
        Some(CauseOnTheWire::Unknown(_)) | None => None,
    })
}

/// WHY a venue refused an order, as a TYPE, for the refusals the node does more than print.
///
/// The `error` of an [`OrderRejected`] says which refusal it is, for a screen, and nothing decides on it. A cause is
/// the producer's statement of a fact the error only describes, set where the producer KNOWS it (the venue's own
/// answer, never a guess from its prose) and read by an exhaustive `match`.
///
/// Only a refusal a reader ACTS on is a variant here; one that is only SHOWN is a catalog id in
/// [`OrderRejected::error`]. A reader decodes a variant it does not know as no cause
/// ([`OrderRejected::cause`]'s reader), so a new variant breaks no decode in a build that has that
/// reader, but a build older than it still fails on one: deploy readers first, and extend this type
/// only together with every consumer that acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
pub enum RejectCause {
    /// A REDUCE-ONLY order was refused because the VENUE holds nothing in the closing direction for
    /// the symbol: there is no open position (or none on this side) for it to reduce. The node's book
    /// believed otherwise when it sent the close, so the book and the venue disagree about a position
    /// ("a phantom"). The engine records the claim (`vike_execution`'s `NothingToReduce`) and the core holds
    /// it for an operator (`vike_core`'s `hold_nothing_to_reduce`); nothing is folded.
    NothingToReduce,
    /// A POST-ONLY order ([`crate::TimeInForce::PostOnly`]) was refused because it would have TAKEN
    /// liquidity when it arrived: its price met or crossed the other side of the book. Nothing
    /// executed and nothing rests; the operator or the strategy re-prices and sends again. The
    /// node does not act on it beyond ending the order (the cause exists so a strategy or an
    /// operator surface can tell this refusal from a rejected price or size without reading the
    /// venue's words). Set by the bridge that KNOWS it: from the venue's own answer (Binance
    /// `-5022`, Hyperliquid's "Post only order would have immediately matched", Deribit's
    /// post-only rejection), or by the paper book / simulator that judged the crossing itself.
    PostOnlyWouldCross,
}

// A trade lease carries it as its place (`crate::lease_codes`), every other wire as its word.
crate::lease_coded_enum!(RejectCause);

/// WHY an order ENDED in a cancel, as a TYPE: a fact the producer KNOWS, decided on by an exhaustive `match` (decision
/// 0301's rule), never read off a venue's words. Every [`OrderCanceled`] states one (the owner's Q5: no empty reason).
///
/// **One code table, [`CancelCause::code`], serves every surface**: the journal's position, the execution stream's
/// stored column and the strategy ABI. A code is append-only and never reused, and a code is the WHOLE value on every
/// surface (a later cause takes a code, never a payload), so a reader that does not know one reads
/// [`CancelCause::Unstated`] and loses nothing else. Serde writes the snake_case word ([`CancelCause::word`]) and reads
/// a word it does not know, whatever its shape, as `Unstated`.
///
/// A cause holds no data: a venue's words no bridge maps are [`CancelCause::VenueUnknown`], the words said once at WARN
/// by the bridge and carried by no record (the owner's Q2: no text to any client), so the cause is one byte and never
/// sets the size of an event that carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelCause {
    /// Code 0: only how a reader reads a code or word it does not know (a newer build's), or a record from before the
    /// field. **No producer writes it** (the owner's Q7; `crates/vike-ops/tests/hygiene/cancel_cause_gate.rs`): a
    /// reader asks [`CancelCause::is_unstated`].
    Unstated,
    /// The cancel the account's user asked for: a strategy, the operator, or a cancel by hand at the venue that the
    /// venue marks as the user's.
    User,
    /// The venue's REST answer to OUR cancel; its stream has not spoken yet (`vike_bridge_core`'s `exec_actor`).
    Acked,
    /// The venue ended it and said nothing more.
    Venue,
    /// A one-cancels-other sibling filled or fired, or, with `oco_cancel_sibling_on_dead_exit`, a protective exit of
    /// its group died unfilled.
    Oco,
    /// A one-updates-other sibling reduced it to nothing.
    Ouo,
    /// Its parent (OTO) ended first.
    ParentEnded,
    /// Its lifetime ran out, and the venue reported that as a cancel: its time in force's end, or what an immediate
    /// order (IOC, FOK) could not fill on arrival.
    Expired,
    /// A post-only order that would have taken liquidity.
    PostOnly,
    /// A reduce-only order that would no longer reduce.
    ReduceOnly,
    /// The venue's margin check, or a liquidation.
    Margin,
    /// Self-trade prevention.
    SelfTrade,
    /// The venue's cancel-on-disconnect, or its dead-man's switch (a cancel-all-after timer not renewed).
    Disconnect,
    /// The venue's market-maker protection.
    MarketMakerProtection,
    /// The instrument settled or was delisted.
    Settled,
    /// Reconcile found it closed during a reconnect gap.
    ClosedDuringGap,
    /// Reconcile reaped it.
    Reconciled,
    /// It was absent at the venue at a restart.
    GoneAtRestart,
    /// No journal held this paper order.
    PaperLostAtRestart,
    /// It was canceled before its release.
    ReleaseRefused,
    /// The simulator's volume cap ended it.
    VolumeCap,
    /// The backtest ended while it rested.
    SimulationEnded,
    /// The venue refused it after accepting it: the event's `error` says which.
    Refused,
    /// The node ended it by a guard of its own: the event's `error` says which.
    Node,
    /// The venue named a cause this build does not map (each bridge maps its own, and says at WARN a word it could
    /// not: `vike_bridge_core::event_map::unmapped_cancel_cause`). The venue's words are in that line alone.
    VenueUnknown,
    /// The market or the instrument was not trading (halted, suspended, closed or offline), and the venue ended it for
    /// that.
    MarketHalted,
    /// The venue's own people ended it: a cancel by its admin or risk desk, or its lock of the account.
    VenueAdmin,
    /// The core's rebalance law cancelled it (a wave-0 opening order, a flat leg's reduce-only exit, its own working
    /// child when it ended): the cause the law's cancel is sent for (decision 0339), by which the place that answers
    /// the cancel names the order's end. A paper book answers it itself; a venue's plain answer
    /// ([`CancelCause::is_plain_cancel_answer`]) takes it at the gatewayhub's lease; an order the core holds itself is
    /// ended by the core with it.
    Rebalance,
}

/// Every cause, at the index of its code: [`CancelCause::of_code`]'s table
/// (`reject_event_tests::every_cancel_cause_keeps_its_code_and_word` holds each at its code).
const CANCEL_CAUSE_BY_CODE: [CancelCause; 28] = [
    CancelCause::Unstated,
    CancelCause::User,
    CancelCause::Acked,
    CancelCause::Venue,
    CancelCause::Oco,
    CancelCause::Ouo,
    CancelCause::ParentEnded,
    CancelCause::Expired,
    CancelCause::PostOnly,
    CancelCause::ReduceOnly,
    CancelCause::Margin,
    CancelCause::SelfTrade,
    CancelCause::Disconnect,
    CancelCause::MarketMakerProtection,
    CancelCause::Settled,
    CancelCause::ClosedDuringGap,
    CancelCause::Reconciled,
    CancelCause::GoneAtRestart,
    CancelCause::PaperLostAtRestart,
    CancelCause::ReleaseRefused,
    CancelCause::VolumeCap,
    CancelCause::SimulationEnded,
    CancelCause::Refused,
    CancelCause::Node,
    CancelCause::VenueUnknown,
    CancelCause::MarketHalted,
    CancelCause::VenueAdmin,
    CancelCause::Rebalance,
];

impl CancelCause {
    /// The cause's code, the ONE table every surface writes.
    #[must_use]
    pub const fn code(&self) -> u8 {
        match self {
            CancelCause::Unstated => 0,
            CancelCause::User => 1,
            CancelCause::Acked => 2,
            CancelCause::Venue => 3,
            CancelCause::Oco => 4,
            CancelCause::Ouo => 5,
            CancelCause::ParentEnded => 6,
            CancelCause::Expired => 7,
            CancelCause::PostOnly => 8,
            CancelCause::ReduceOnly => 9,
            CancelCause::Margin => 10,
            CancelCause::SelfTrade => 11,
            CancelCause::Disconnect => 12,
            CancelCause::MarketMakerProtection => 13,
            CancelCause::Settled => 14,
            CancelCause::ClosedDuringGap => 15,
            CancelCause::Reconciled => 16,
            CancelCause::GoneAtRestart => 17,
            CancelCause::PaperLostAtRestart => 18,
            CancelCause::ReleaseRefused => 19,
            CancelCause::VolumeCap => 20,
            CancelCause::SimulationEnded => 21,
            CancelCause::Refused => 22,
            CancelCause::Node => 23,
            CancelCause::VenueUnknown => 24,
            CancelCause::MarketHalted => 25,
            CancelCause::VenueAdmin => 26,
            CancelCause::Rebalance => 27,
        }
    }

    /// The cause's serde word (snake_case), for the wires. [`CancelCause::VenueUnknown`]'s is `venue_words`, the word
    /// code 24 was first written under (it held the words then), so no record's bytes moved when the words left it.
    #[must_use]
    pub const fn word(&self) -> &'static str {
        match self {
            CancelCause::Unstated => "unstated",
            CancelCause::User => "user",
            CancelCause::Acked => "acked",
            CancelCause::Venue => "venue",
            CancelCause::Oco => "oco",
            CancelCause::Ouo => "ouo",
            CancelCause::ParentEnded => "parent_ended",
            CancelCause::Expired => "expired",
            CancelCause::PostOnly => "post_only",
            CancelCause::ReduceOnly => "reduce_only",
            CancelCause::Margin => "margin",
            CancelCause::SelfTrade => "self_trade",
            CancelCause::Disconnect => "disconnect",
            CancelCause::MarketMakerProtection => "market_maker_protection",
            CancelCause::Settled => "settled",
            CancelCause::ClosedDuringGap => "closed_during_gap",
            CancelCause::Reconciled => "reconciled",
            CancelCause::GoneAtRestart => "gone_at_restart",
            CancelCause::PaperLostAtRestart => "paper_lost_at_restart",
            CancelCause::ReleaseRefused => "release_refused",
            CancelCause::VolumeCap => "volume_cap",
            CancelCause::SimulationEnded => "simulation_ended",
            CancelCause::Refused => "refused",
            CancelCause::Node => "node",
            CancelCause::VenueUnknown => "venue_words",
            CancelCause::MarketHalted => "market_halted",
            CancelCause::VenueAdmin => "venue_admin",
            CancelCause::Rebalance => "rebalance",
        }
    }

    /// The cause `code` names; [`CancelCause::Unstated`] for 0 and for a code this build does not know.
    #[must_use]
    pub fn of_code(code: u64) -> Self {
        usize::try_from(code)
            .ok()
            .and_then(|i| CANCEL_CAUSE_BY_CODE.get(i))
            .copied()
            .unwrap_or(CancelCause::Unstated)
    }

    /// The cause `word` names (its serde word); [`CancelCause::Unstated`] for a word this build does not know. A read
    /// at the wire's edge, never on the core thread.
    #[must_use]
    pub fn of_word(word: &str) -> Self {
        CANCEL_CAUSE_BY_CODE
            .iter()
            .find(|cause| cause.word() == word)
            .copied()
            .unwrap_or(CancelCause::Unstated)
    }

    /// Whether this is [`CancelCause::Unstated`]: what a reader asks, since no producer names it.
    #[must_use]
    pub const fn is_unstated(&self) -> bool {
        matches!(self, CancelCause::Unstated)
    }

    /// Whether this is a place's PLAIN answer to a cancel: the user's ([`CancelCause::User`]), a venue's REST answer to
    /// ours ([`CancelCause::Acked`]) or a venue's end that names nothing more ([`CancelCause::Venue`]). Only such an
    /// answer gives way to the cause the core sent the cancel for ([`CancelCause::Oco`], [`CancelCause::Ouo`],
    /// [`CancelCause::Rebalance`]), which the gatewayhub's lease writes over it (decision 0339,
    /// `crates/vike-gatewayhub-client/src/trade/shared.rs`'s `stamp_cancel_cause`); a real reason the venue named in
    /// the race stays.
    #[must_use]
    pub const fn is_plain_cancel_answer(&self) -> bool {
        match self {
            CancelCause::User | CancelCause::Acked | CancelCause::Venue => true,
            CancelCause::Unstated
            | CancelCause::Oco
            | CancelCause::Ouo
            | CancelCause::ParentEnded
            | CancelCause::Expired
            | CancelCause::PostOnly
            | CancelCause::ReduceOnly
            | CancelCause::Margin
            | CancelCause::SelfTrade
            | CancelCause::Disconnect
            | CancelCause::MarketMakerProtection
            | CancelCause::Settled
            | CancelCause::ClosedDuringGap
            | CancelCause::Reconciled
            | CancelCause::GoneAtRestart
            | CancelCause::PaperLostAtRestart
            | CancelCause::ReleaseRefused
            | CancelCause::VolumeCap
            | CancelCause::SimulationEnded
            | CancelCause::Refused
            | CancelCause::Node
            | CancelCause::VenueUnknown
            | CancelCause::MarketHalted
            | CancelCause::VenueAdmin
            | CancelCause::Rebalance => false,
        }
    }
}

impl Serialize for CancelCause {
    /// Its word; on a trade lease, its code ([`CancelCause::code`], `crate::lease_codes`).
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return serializer.serialize_u8(self.code());
        }
        serializer.serialize_str(self.word())
    }
}

/// A word this build knows, and [`CancelCause::Unstated`] for anything else (a newer build's word, whatever its shape),
/// the [`cause_or_none`] rule; on a trade lease a code, read as [`CancelCause::of_code`] reads one.
impl<'de> Deserialize<'de> for CancelCause {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return u64::deserialize(deserializer).map(CancelCause::of_code);
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum CauseOnTheWire {
            Word(String),
            Other(serde::de::IgnoredAny),
        }
        Ok(match CauseOnTheWire::deserialize(deserializer)? {
            CauseOnTheWire::Word(word) => CancelCause::of_word(&word),
            CauseOnTheWire::Other(_) => CancelCause::Unstated,
        })
    }
}

/// The value an absent `cause` key reads as: a record from before the field.
fn cancel_cause_unstated() -> CancelCause {
    CancelCause::Unstated
}

/// Rust-native cancel-reject (no Python twin). A cancel request the venue/transport refused or could not deliver. NON-TERMINAL: the order
/// remains live and cancelable; this is an advisory so the failed intent is never swallowed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderCancelRejected {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
    /// The refusal as it travels, as [`OrderRejected::error`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::nested::option::serialize"
    )]
    pub error: Option<vike_errors::NestedError>,
}

/// Rust-native modify-reject (no Python twin). A modify request the venue/transport refused or could not deliver. NON-TERMINAL: the order
/// keeps its existing terms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderModifyRejected {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
    /// **Our own pre-venue gate refused the modify, as a TYPE** (decision 0305): `Some` exactly when the
    /// engine's gate (`vike_execution`'s `gate_modify`) or the drain refused it, which a strategy hears as
    /// `crate::OrderEventKind::ModifyDenied`; `None` for every other refusal (the venue's, its capability
    /// row, the HALT file, a path not sent), heard as `ModifyRejected`. A word this build does not know
    /// reads as `None`; written only when `Some`, so an event without one is byte-identical to before.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "denial_or_none")]
    pub denial: Option<crate::RefusalOrderDenial>,
    /// The refusal as it travels, as [`OrderRejected::error`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::nested::option::serialize"
    )]
    pub error: Option<vike_errors::NestedError>,
}

/// RiskGate veto (pre-venue) — an event, never a modal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderDenied {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
    /// **The denial as a TYPE** (decision 0305), what a strategy decides on
    /// (`crate::OrderEventKind::Denied`'s `denial`); `error` is the refusal a screen shows. Every
    /// producer of this build states one; `None` is a record written before the field, or a word this
    /// build does not know. Written only when `Some`.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "denial_or_none")]
    pub denial: Option<crate::RefusalOrderDenial>,
    /// The refusal as it travels, as [`OrderRejected::error`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::nested::option::serialize"
    )]
    pub error: Option<vike_errors::NestedError>,
}

/// [`OrderDenied::denial`]'s and [`OrderModifyRejected::denial`]'s reader: a denial this build knows, and
/// `None` for any other value, the [`cause_or_none`] rule.
fn denial_or_none<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::RefusalOrderDenial>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum DenialOnTheWire {
        Known(crate::RefusalOrderDenial),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(match Option::<DenialOnTheWire>::deserialize(deserializer)? {
        Some(DenialOnTheWire::Known(denial)) => Some(denial),
        Some(DenialOnTheWire::Unknown(_)) | None => None,
    })
}

/// A venue-side conditional (stop) fired — distinct from the subsequent fill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderTriggered {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderPartiallyFilled {
    pub order_client_id: OrderIdKey,
    pub fill: FillEvent,
    #[serde(default)]
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderFilled {
    pub order_client_id: OrderIdKey,
    pub fill: FillEvent,
    #[serde(default)]
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderCanceled {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
    /// The refusal as it travels, as [`OrderRejected::error`]: set exactly for a [`CancelCause::Refused`] or
    /// [`CancelCause::Node`] cancel, which it says which of (SPEC_NO_TEXT §1.1); `None` for every other cancel, whose
    /// cause is the whole story (a post-only cross is [`CancelCause::PostOnly`]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::nested::option::serialize"
    )]
    pub error: Option<vike_errors::NestedError>,
    /// WHY it ended, as a type ([`CancelCause`]); code decides on this. Every producer states one;
    /// [`CancelCause::Unstated`] is a record from before the field or a cause this build cannot read. A cancel carries
    /// no words (SPEC_NO_TEXT §5, the 4c step: its `reason`, `refusal_id` and `post_only_would_cross` are gone).
    ///
    /// Serde: its word, skipped while `Unstated` (so a record from before the field keeps its bytes and reads back
    /// `Unstated`, and an older reader ignores the key: `reject_event_tests::a_cancel_cause_reads_both_ways`).
    #[serde(default = "cancel_cause_unstated", skip_serializing_if = "CancelCause::is_unstated")]
    pub cause: CancelCause,
    /// The order's FINAL filled quantity as the venue's own cancel answer states it (binance's `executedQty` on its
    /// REST answer and on the read-back of a lost one, `z` on its stream, aster's alike), `None` where the answer states
    /// none (or, from those bridges, nothing filled: a zero says nothing the folded fills do not). The one count that
    /// holds a fill the venue reports AFTER this cancel: the order table takes no fill once the order is terminal, so a
    /// cancel-first modify's replacement is sized from it (`Engine::final_filled`). Serde: absent while `None`, so a
    /// cancel that states none writes the bytes it did and an older reader ignores the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filled_qty: Option<f64>,
}

impl OrderCanceled {
    /// Whether this cancel is the bridge's ANSWER to our own cancel ([`CancelCause::Acked`]), not the venue's word on
    /// the order: what the gatewayhub's once-memory and its client's mirror decide on. Its cause alone, never its time
    /// or its words: both hubs deploy together, so no older gatewayhub's ring sends the ack's shape from before the
    /// cause (the owner's Q1 of 2026-12-12, SPEC_NO_TEXT §1.4).
    #[must_use]
    pub fn is_acked(&self) -> bool {
        matches!(self.cause, CancelCause::Acked)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderExpired {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub timestamp: i64,
}

/// Venue force-close of an order (perp liquidation) — FSM counterpart of PositionLiquidated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderLiquidated {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub liquidation_price: f64,
    #[serde(default)]
    pub timestamp: i64,
}

/// A resting order's quantity and/or price changed in place (venues call it modify or amend).
///
/// RUST-NATIVE extension — **no Python twin**. The oracle (`exec/events.py`) deliberately omits the
/// FIX cancel/replace chain (see the §7.4 note above: "Crypto favors cancel+new"); this is the HFT
/// track's true in-place modify. In the FSM it is a NON-TERMINAL self-transition: the order stays
/// `ACCEPTED`/`TRIGGERED`/`PARTIALLY_FILLED` with updated resting terms, so the "exactly one terminal
/// event per order" invariant is preserved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderModified {
    pub order_client_id: OrderIdKey,
    #[serde(default)]
    pub venue_order_id: Option<crate::OrderVenueId>,
    /// New TOTAL order quantity; `None` leaves quantity unchanged.
    #[serde(default)]
    pub new_qty: Option<f64>,
    /// New limit/trigger price; `None` leaves price unchanged.
    #[serde(default)]
    pub new_price: Option<f64>,
    /// New TRIGGER price, beside `new_price` (a stop-limit's or a take-profit's limit): where the two
    /// land on each kind is [`crate::modified_prices`]. `None` leaves the trigger where `new_price`
    /// alone puts it, which is every event written before the field: skipped when `None`, so those
    /// bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_trigger_price: Option<f64>,
    #[serde(default)]
    pub timestamp: i64,
}

/// **An account rule of `[risk]` cut a strategy's order before it left** (`crate::AccountRules`: the open-risk ceiling,
/// the drawdown size cut): the order went out with `sent` of the `asked` quantity, and its journaled request already
/// carries `sent`. The strategy hears the cut by its own hook (`crate::Strategy::on_order_resized`), never as an order
/// event ([`crate::OrderEvent::from_event`] maps it to none); it is no lifecycle step, so no order FSM and no account
/// folds it. RUST-NATIVE, no Python twin.
///
/// ⚠ A build older than this variant cannot read a frame that carries it: the first one in a journal or on a wire is a
/// rollback door the journal's version byte does not show. The core writes none to either today.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderResized {
    pub order_client_id: OrderIdKey,
    /// The quantity the strategy asked for.
    pub asked: f64,
    /// The quantity the order went out with.
    pub sent: f64,
    #[serde(default)]
    pub timestamp: i64,
}

// --- position / account (derived from fills) -----------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PositionOpened {
    pub venue: Venue,
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: Symbol,
    /// 'BOTH' (one-way/spot) | 'LONG' | 'SHORT' (hedge perps)
    pub position_side: PositionSide,
    pub qty: f64,
    pub average_price: f64,
    #[serde(default)]
    pub timestamp: i64,
    #[serde(default)]
    pub mark_price: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PositionChanged {
    pub venue: Venue,
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: Symbol,
    pub position_side: PositionSide,
    pub qty: f64,
    pub average_price: f64,
    #[serde(default)]
    pub realized_pnl: f64,
    #[serde(default)]
    pub timestamp: i64,
    #[serde(default)]
    pub mark_price: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PositionClosed {
    pub venue: Venue,
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: Symbol,
    pub position_side: PositionSide,
    #[serde(default)]
    pub realized_pnl: f64,
    #[serde(default)]
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountState {
    pub venue: Venue,
    /// (asset, qty) pairs — immutable. The asset is typed ([`crate::Asset`]), written as its word: the bytes the
    /// text wrote; a word no `Asset` holds refuses the record, naming it, and a bridge's mapper drops such a row
    /// where the venue's text enters, as it drops an empty one.
    #[serde(default)]
    pub balances: Vec<(crate::Asset, f64)>,
    #[serde(default)]
    pub timestamp: i64,
    /// **WHICH ACCOUNT of [`Self::venue`] this balance snapshot belongs to** — the
    /// `vike_execution::Engine::route_key` of the engine that must fold it, or `None` for the
    /// venue's sole/default account.
    ///
    /// ## Why this field exists at all
    ///
    /// Every other venue-tagged payload carries a ORDER-CLIENT-ID or a SYMBOL, and `vike_core`'s
    /// `route_event` disambiguates two accounts of one exchange with those — the order client id exactly (it
    /// resolves through the submit-time `order_client_id_venue` map, so it needs nothing on the wire), the
    /// symbol only while one engine of the venue claims it. An account-wide balance snapshot has
    /// NEITHER, so it had nothing to disambiguate on and folded into the venue's DEFAULT engine: a
    /// second account's balances landed in the first account's book, while its fills and positions
    /// routed correctly.
    ///
    /// ⚠ The symbol used to be described here as exact, because two active accounts of one venue
    /// could not be armed on one symbol. That refusal is GONE — two accounts on one instrument is
    /// an ordinary spread (`vike_config::venue_accounts`) — which does not weaken this field's
    /// case; it strengthens it, since this payload was never covered by the symbol either way.
    ///
    /// ## Who fills it — NOT the bridge
    ///
    /// A venue adapter knows nothing about accounts: it holds one credential set and emits the
    /// canonical venue id, so every bridge in this tree writes `None` here and none of them has to
    /// learn what an account label is. The MOUNT stamps it, in `vike_tradehub_core::account_event_sender`,
    /// because that is the one place a venue's account IDENTITY exists — and it stamps NOTHING for
    /// the default account (`vike_execution::EventSender::routed` skips a key equal to the payload's own
    /// venue), which is what keeps a single-account box byte-identical on the wire.
    ///
    /// ## Wire compatibility
    ///
    /// An older frame — every journal segment and every parity fixture on disk — reads back as
    /// `None`, meaning THE venue's sole account. ⚠ That property comes from the field being an
    /// `Option` (serde's missing-field handling answers `visit_none` for one), NOT from the
    /// `#[serde(default)]` below: a mutation test removing that attribute left every
    /// backward-read test GREEN. It is kept for the reason the sibling fields carry it — it says
    /// out loud that absence is legal — and the property is gated instead by this file's own
    /// `account_state_route_key_tests::pre_field_bytes_read_back_as_the_sole_account`, which a
    /// `default` naming a NON-`None` value does redden.
    ///
    /// `skip_serializing_if` is the load-bearing half: an unstamped snapshot serializes to EXACTLY
    /// the bytes it always did — no `route_key` key is emitted at all — so a default-account box's
    /// journal segments and every parity fixture are byte-for-byte unchanged.
    ///
    /// ## Typed, written as its word
    ///
    /// The key is the typed account key ([`AccountRef`], `Copy`, compared without reading text), and
    /// its serde is the routing key's WORD (`binance#ALT`), the bytes the interned text wrote: a journal
    /// record written before the type reads back the same key, and a word that is no key
    /// ([`AccountRef::from_word`]) refuses the record, naming it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_key: Option<AccountRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FundingEvent {
    pub venue: Venue,
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: Symbol,
    pub position_side: PositionSide,
    pub funding_rate: f64,
    pub amount: f64,
    #[serde(default)]
    pub mark_price: Option<f64>,
    #[serde(default)]
    pub timestamp: i64,
    /// **WHICH ACCOUNT of [`Self::venue`] paid or received this funding** — the
    /// `vike_execution::Engine::route_key` of the engine that must fold it, or `None` for the
    /// venue's sole/default account. Stamped by the MOUNT, exactly like
    /// [`AccountState::route_key`]; see that field for who fills it, why no bridge has to learn
    /// what an account label is, and why `skip_serializing_if` keeps a default-account box's bytes
    /// unchanged.
    ///
    /// ⚠ **This payload has NO other routing handle, and that was missed once.** A funding payment
    /// names a symbol but no order-client-id, so `vike_core`'s `route_event` could only fall back
    /// to the symbol — and the symbol stopped being an account key the moment two accounts of one
    /// venue were allowed onto one instrument (`vike_config::venue_accounts`: two accounts on one
    /// instrument is an ordinary SPREAD, which is the whole point of the mount `account` field).
    /// With both engines claiming `BTCUSDT`, `engine_index_for_venue_symbol` answers `None` and the
    /// venue lookup below it resolves the venue's DEFAULT engine — so a labelled account's funding
    /// debit landed on the default account's `balance`, and neither book was right afterwards. It
    /// is the same defect [`AccountState::route_key`] was added for, on the payload nobody checked
    /// because it happens to carry a symbol. Typed and written as its word, as that field is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_key: Option<AccountRef>,
    /// The currency [`Self::amount`] is stated in, when the venue states one (decision 0183, item 9).
    /// `None` = not stated, which is every producer today: an engine that holds a symbol quoted in a
    /// currency other than its own then books nothing for a funding on that symbol (it could be the
    /// account's, the quote's or a third one's, 150x apart) and counts it; one that holds no such
    /// symbol books `amount` as stated, as it always did. `skip_serializing_if` keeps an unstated
    /// currency out of the journal and the wire, so no existing byte moves; a stated one crosses as
    /// its word (`crate::asset_stated`).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::asset_stated")]
    pub currency: Option<crate::Asset>,
}

/// A LATER correction of the commission of one execution the account already folded: the venue reports a
/// commission AFTER the fill (the fill went out with an unknown commission, `commission: 0.0` and no commission
/// currency, because the report never came inside the bridge's wait) or REVISES one it reported (IB
/// sends a corrected commission for the same `execId`). `Account::apply_fill` is idempotent per
/// `trade_id`, so a second `Fill` with another commission is a duplicate and moves nothing: this is the
/// one way a commission reaches the ledger after its fill.
///
/// **Keyed by [`Self::trade_id`] and booked once.** [`Self::extra_commission`] is how much MORE (signed:
/// a rebate is negative) the execution's commission is than its fill carried, IN TOTAL since the fill, not
/// since the last correction. The engine remembers what it has booked under the trade id
/// (`Account::apply_commission_correction`) and books the DIFFERENCE: the same event again books nothing, a
/// later one with another total books the change, and one whose predecessor was lost still lands the
/// right total. It folds into `balance`, `commissions_paid`, `commissions_by_asset` and the mount's ledger exactly
/// as the commission of a fill does (the same inverse-contract and foreign-currency conversion).
///
/// **Names its order like a [`FillEvent`]**: the [`Self::order_client_id`] routes it to the engine the
/// fill reached (the core routes on [`Event::order_client_id`]), so no route key is stamped on it. A trade id the account
/// never folded books nothing (the fill was dropped, or belongs to another account).
///
/// ⚠ **Wire**: a NEW `Event` tag (`CommissionCorrectionEvent`), additive: a journal or ring that never carried one
/// reads and writes the bytes it always did. A build older than the event cannot read a record that
/// carries one (an unknown tag is refused the way every unknown tag is: the journal frame does not
/// parse and the boot restore sets the directory aside), so a rollback past the first adjustment needs
/// the journal moved aside, like the other additive steps (`crates/vike-journal/CLAUDE.md`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommissionCorrectionEvent {
    /// The `trade_id` of the FILL this restates (the venue's execution id): the dedup key of the
    /// fill ledger and of this event's own ledger. Never empty.
    pub trade_id: TradeId,
    /// The order of that fill (its key): the routing handle, exactly as [`FillEvent::order_client_id`].
    pub order_client_id: OrderIdKey,
    pub venue: Venue,
    /// The symbol the fill was folded under: the contract value and the currency conversion of the
    /// commission read it.
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: Symbol,
    /// The fill's price: the commission of an INVERSE contract is in the settle coin and enters the
    /// ledger at it, as a fill's does.
    pub last_price: f64,
    /// How much MORE the execution's commission is than its fill carried, in total (signed, in
    /// [`Self::commission_asset`]); see the type's doc. A fill booked with an unknown commission carried
    /// `0.0`, so for it this is the whole real commission.
    pub extra_commission: f64,
    /// The currency of [`Self::extra_commission`], as [`FillEvent::commission_asset`]. `None` = not
    /// surfaced: the amount reaches the scalar commission total and no per-asset tally.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::asset_stated")]
    pub commission_asset: Option<crate::Asset>,
    #[serde(default)]
    pub timestamp: i64,
}

impl CommissionCorrectionEvent {
    /// The adjustment as the zero-quantity [`FillEvent`] the ledger's commission conversions read: every
    /// conversion of a commission into the account's currency (`Account::commission_in_quote` and the
    /// foreign-quoted path) takes a fill, so the adjustment is handed to them as one that moved no
    /// position. COLD (an adjustment is rare).
    pub fn as_commission_only_fill(&self) -> FillEvent {
        FillEvent {
            trade_id: self.trade_id.clone(),
            order_client_id: self.order_client_id,
            venue: self.venue,
            symbol: self.symbol,
            side: 0,
            last_qty: 0.0,
            last_price: self.last_price,
            commission: self.extra_commission,
            commission_asset: self.commission_asset,
            liquidity_side: LiquiditySide::Unknown,
            timestamp: self.timestamp,
            mark_price: None,
            position_side: PositionSide::Both,
        }
    }
}

/// **THE fold of commission corrections into the fills they restate** (decision 0238), called by both doors that read an
/// account's fills: `crates/vike-journal/src/fills.rs`'s `fills_from_journal` and
/// `crates/vike-data/src/exec_log.rs`'s `ExecFillRow::fill_events`. By the fill's execution, `(venue, symbol,
/// trade_id)`, the identity both doors read a fill once by, the LAST one noted of an execution winning (each states
/// the execution's total over its fill). Never by the trade id alone: binance numbers its trades per symbol, so one id
/// names a fill on each of two symbols and a correction of one used to land on both. The tearsheet reads a fill's
/// `commission`; a fill booked with its commission unknown, or one the venue later revised, would otherwise carry a commission the
/// account no longer holds. COLD: a report's read, never the live fold, which books a correction through its own
/// ledger (`Account::apply_commission_correction`).
/// The trade id is compared as itself (a paper id by its key, under the one table both doors read the journal in), so
/// the fold needs no table.
#[derive(Debug, Default)]
pub struct CommissionCorrections(
    std::collections::HashMap<(Venue, Symbol, TradeId), CommissionCorrectionEvent>,
);

impl CommissionCorrections {
    pub fn note(&mut self, a: &CommissionCorrectionEvent) {
        self.0.insert((a.venue, a.symbol, a.trade_id.clone()), a.clone());
    }

    /// Add each correction to the fill it restates; a fill that stated no commission currency takes the correction's. A
    /// correction whose fill is not in `fills` moves nothing.
    pub fn fold_into(&self, fills: &mut [FillEvent]) {
        if self.0.is_empty() {
            return;
        }
        for f in fills {
            if let Some(a) = self.0.get(&(f.venue, f.symbol, f.trade_id.clone())) {
                f.commission += a.extra_commission;
                if f.commission_asset.is_none() {
                    f.commission_asset = a.commission_asset;
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PositionLiquidated {
    pub venue: Venue,
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: Symbol,
    pub position_side: PositionSide,
    pub qty: f64,
    pub liquidation_price: f64,
    #[serde(default)]
    pub fee: f64,
    #[serde(default)]
    pub timestamp: i64,
    /// venue exec/trade id — the per-frame liquidation dedup key; `None` when the venue gives none (the
    /// frame then folds every time). Left out of the JSON while `None`; a peer's `""` (what the text field
    /// wrote for none) reads `None` ([`liquidation_trade_id`]), so both builds read each other.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "liquidation_trade_id"
    )]
    pub trade_id: Option<TradeId>,
    /// **WHICH ACCOUNT of [`Self::venue`] was liquidated** — the
    /// `vike_execution::Engine::route_key` of the engine that must fold it, or `None` for the
    /// venue's sole/default account. Stamped by the MOUNT, exactly like
    /// [`AccountState::route_key`] and [`FundingEvent::route_key`].
    ///
    /// ⚠ It carries a symbol and NO order-client-id, so it is the second payload the symbol
    /// stopped disambiguating when two accounts of one venue were allowed onto one instrument —
    /// see [`FundingEvent::route_key`] for the argument in full. This is the more damaging of the
    /// two: `Account::apply_liquidation` CLOSES the position at the venue's liquidation price and
    /// books the realized PnL, so an unstamped frame flattened the DEFAULT account's book on the
    /// strength of a labelled account's liquidation while the account that was actually liquidated
    /// went on reporting its position open.
    ///
    /// ⚠ [`Self::trade_id`] is a DEDUP key and is not a substitute: `Engine::seen_liquidation_ids`
    /// is per-engine, so two engines of one exchange would each accept the same frame once. The
    /// routing decision has to happen before the dedup, which is why it rides here. Typed and written
    /// as its word, as [`AccountState::route_key`] is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_key: Option<AccountRef>,
    /// The currency [`Self::fee`] is stated in, when the venue states one: [`FundingEvent::currency`]'s
    /// twin for the forced-close fee, with the same `None` meaning and the same wire behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::asset_stated")]
    pub fee_currency: Option<crate::Asset>,
}

/// One row of [`Event::TABLE`]: a variant of [`Event`], its payload type and its wire tag, all as
/// the names the `events!` invocation below spells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventRow {
    /// The Rust variant name (`Fill`).
    pub variant: &'static str,
    /// The payload struct (`FillEvent`).
    pub payload: &'static str,
    /// The serde `"type"` tag the variant travels under (`"FillEvent"`): the variant name unless
    /// the declaration gives a `= "tag"` rename.
    pub wire_tag: &'static str,
}

/// Declare the [`Event`] vocabulary ONCE: the enum, each variant's serde rename and
/// [`Event::TABLE`] (what `vike-docs`' `rosters.json` publishes) are all expanded from the one
/// variant list below, so the table and the wire tags cannot disagree and a new variant joins
/// both or neither. The precedent is `asset_classes!` in `crate::instrument::asset_class`.
///
/// A row is `Variant(Payload);` (wire tag = the variant name) or `Variant(Payload) = "Tag";` (a
/// `#[serde(rename = "Tag")]`, and that tag in the table). The wire tag is a `tt`, not a
/// `literal` fragment, so serde's attribute parser sees the string token itself.
macro_rules! events {
    (@tag $variant:ident) => { stringify!($variant) };
    (@tag $variant:ident $tag:tt) => { $tag };
    ($(
        $(#[$meta:meta])*
        $variant:ident($payload:ident) $(= $tag:tt)?;
    )+) => {
        /// The tagged union the core loop consumes (and fixtures replay).
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "type")]
        pub enum Event {
            $(
                $(#[$meta])*
                $(#[serde(rename = $tag)])?
                $variant($payload),
            )+
        }

        impl Event {
            /// Every variant with its payload type and wire tag, in declaration order. Complete
            /// and exact BY CONSTRUCTION: the enum is declared nowhere but the `events!`
            /// invocation this expands from, so a variant cannot exist and be absent here, and
            /// the serde rename the wire carries is the very token the table prints
            /// (`event_table_tests` pins the 20 tags and checks them against serde's own list).
            pub const TABLE: &'static [EventRow] = &[
                $(EventRow {
                    variant: stringify!($variant),
                    payload: stringify!($payload),
                    wire_tag: events!(@tag $variant $($tag)?),
                },)+
            ];

            /// This event's wire tag — its [`Self::TABLE`] row's `wire_tag`, the `type` serde writes:
            /// the name the order FSM's refusals and the r5 parity fixtures give an event.
            pub fn wire_tag(&self) -> &'static str {
                match self {
                    $(Event::$variant(_) => events!(@tag $variant $($tag)?),)+
                }
            }

            /// Which event it is, without its payload ([`EventKind`]).
            pub fn kind(&self) -> EventKind {
                match self {
                    $(Event::$variant(_) => EventKind::$variant,)+
                }
            }

            /// **The event as a numbering lease writes it** ([`lease_coded`]): `[its kind's number, its payload]`,
            /// the number its [`EventKind`]'s place in [`Self::TABLE`] (the journal's event codes).
            fn serialize_coded<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeTuple as _;
                let mut pair = s.serialize_tuple(2)?;
                match self {
                    $(Event::$variant(payload) => {
                        pair.serialize_element(&(EventKind::$variant as u8))?;
                        pair.serialize_element(payload)?;
                    })+
                }
                pair.end()
            }

            /// [`Self::serialize_coded`]'s inverse: a kind's number this build does not know is refused.
            fn deserialize_coded<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Event, D::Error> {
                struct Coded;
                impl<'de> serde::de::Visitor<'de> for Coded {
                    type Value = Event;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("an event's kind number and its payload")
                    }
                    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Event, A::Error> {
                        const KINDS: &[EventKind] = &[$(EventKind::$variant,)+];
                        let code: u8 = seq
                            .next_element()?
                            .ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
                        let kind = KINDS.get(usize::from(code)).ok_or_else(|| {
                            serde::de::Error::invalid_value(
                                serde::de::Unexpected::Unsigned(u64::from(code)),
                                &"an event kind this build knows",
                            )
                        })?;
                        Ok(match kind {
                            $(EventKind::$variant => Event::$variant(
                                seq.next_element()?
                                    .ok_or_else(|| serde::de::Error::invalid_length(1, &self))?,
                            ),)+
                        })
                    }
                }
                d.deserialize_tuple(2, Coded)
            }
        }

        /// Which [`Event`] one is, without its payload: one byte a reader compares, serialized as the event's wire tag
        /// (what the core's typed twin of a recent-events line carries, `vike_execution::RecentNoteView`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum EventKind {
            $(
                $(#[serde(rename = $tag)])?
                $variant,
            )+
        }

        impl EventKind {
            /// Its event's wire tag ([`Event::wire_tag`]): the word its serde writes and a line names it by.
            pub fn wire_tag(self) -> &'static str {
                match self {
                    $(EventKind::$variant => events!(@tag $variant $($tag)?),)+
                }
            }

            /// The kind whose [`Self::wire_tag`] is `word` EXACTLY; `None` for a word no kind of this build writes (a
            /// newer peer's): the reading of `crate::Named<EventKind>`.
            pub fn from_wire_tag(word: &str) -> Option<EventKind> {
                match word {
                    $(events!(@tag $variant $($tag)?) => Some(EventKind::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

events! {
    /// Bare execution-report lane (the Account fold). The wire tag stays `"FillEvent"` —
    /// fixtures and the exec_db journal pin it — only the Rust variant drops the suffix.
    Fill(FillEvent) = "FillEvent";
    OrderSubmitted(OrderSubmitted);
    OrderAccepted(OrderAccepted);
    OrderRejected(OrderRejected);
    OrderDenied(OrderDenied);
    OrderTriggered(OrderTriggered);
    OrderPartiallyFilled(OrderPartiallyFilled);
    OrderFilled(OrderFilled);
    OrderCanceled(OrderCanceled);
    OrderExpired(OrderExpired);
    OrderLiquidated(OrderLiquidated);
    /// Rust-native modify (no Python twin) — see [`OrderModified`].
    OrderModified(OrderModified);
    PositionOpened(PositionOpened);
    PositionChanged(PositionChanged);
    PositionClosed(PositionClosed);
    AccountState(AccountState);
    /// Wire tag stays `"FundingEvent"` (same rule as `Fill`).
    Funding(FundingEvent) = "FundingEvent";
    PositionLiquidated(PositionLiquidated);
    /// Rust-native cancel-reject (no Python twin): a venue/transport failure of a cancel request. NON-TERMINAL —
    /// the order stays live (see `OrderRecord::apply`). Emitted where a failed cancel would
    /// otherwise be swallowed.
    OrderCancelRejected(OrderCancelRejected);
    /// Rust-native modify-reject (no Python twin): a venue/transport failure of a modify request. NON-TERMINAL —
    /// the order keeps its terms.
    OrderModifyRejected(OrderModifyRejected);
    /// A later correction of one folded fill's commission, keyed by its `trade_id` and booked once: see
    /// [`CommissionCorrectionEvent`]. Appended LAST on purpose: the table's order is the declaration order.
    /// Wire tag keeps the payload's name (same rule as `Fill` and `Funding`: only the Rust variant drops the suffix).
    CommissionCorrection(CommissionCorrectionEvent) = "CommissionCorrectionEvent";
    /// An account rule of `[risk]` cut a strategy's order before it left (see [`OrderResized`]): no lifecycle step, no
    /// fold. Appended LAST, as every new row is.
    OrderResized(OrderResized);
}

/// **serde of an [`Event`] field that a numbering lease carries** (`#[serde(with = "vike_model::events::lease_coded")]`,
/// the trade lease's `TradeDown::Event`; `crate::lease_names`): on such a lease `[its kind's number, its payload]`, so
/// no tag crosses as text; everywhere else the event's own serde, its `"type"` word beside its fields.
pub mod lease_coded {
    use super::Event;

    /// The coded pair on a numbering lease, the tagged event elsewhere.
    pub fn serialize<S: serde::Serializer>(event: &Event, s: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return event.serialize_coded(s);
        }
        serde::Serialize::serialize(event, s)
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Event, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return Event::deserialize_coded(d);
        }
        serde::Deserialize::deserialize(d)
    }
}

impl Event {
    /// The order client id this event ENDS, if it ends one: the ONE answer to "which event ends an
    /// order", the event's twin of [`crate::OrderStatus::is_terminal`]. **Exhaustive, no `_` arm**, so
    /// the next variant is a compile error here and not a silent "no" in every reader.
    ///
    /// `OrderPartiallyFilled` is not here (the order still rests), and neither is `OrderLiquidated`: its
    /// status is a live perp force-close that `is_terminal` leaves out, so a reader that also closes
    /// its books on one reads [`Self::closed_order`].
    pub fn ended_order(&self) -> Option<&OrderIdKey> {
        match self {
            Event::OrderFilled(e) => Some(&e.order_client_id),
            Event::OrderCanceled(e) => Some(&e.order_client_id),
            Event::OrderRejected(e) => Some(&e.order_client_id),
            Event::OrderExpired(e) => Some(&e.order_client_id),
            Event::OrderDenied(e) => Some(&e.order_client_id),
            Event::Fill(_)
            | Event::OrderSubmitted(_)
            | Event::OrderAccepted(_)
            | Event::OrderTriggered(_)
            | Event::OrderPartiallyFilled(_)
            | Event::OrderLiquidated(_)
            | Event::OrderModified(_)
            | Event::OrderCancelRejected(_)
            | Event::OrderModifyRejected(_)
            | Event::PositionOpened(_)
            | Event::PositionChanged(_)
            | Event::PositionClosed(_)
            | Event::AccountState(_)
            | Event::Funding(_)
            | Event::PositionLiquidated(_)
            | Event::CommissionCorrection(_)
            | Event::OrderResized(_) => None,
        }
    }

    /// The order client id this event CLOSES: exactly `OrderFilled`, `OrderCanceled`, `OrderRejected`,
    /// `OrderExpired`, `OrderDenied` (the five [`Self::ended_order`] answers, the node's own pre-venue
    /// veto among them) and `OrderLiquidated` (an order forced closed has nothing left to resolve).
    /// Every other event closes nothing. For a reader whose books close on a liquidation too.
    /// **Exhaustive, no `_` arm**, as [`Self::ended_order`] is. On the core's per-message path: a
    /// plain match, no allocation, no formatting, no logging.
    #[inline]
    #[must_use]
    pub fn closed_order(&self) -> Option<&OrderIdKey> {
        match self {
            Event::OrderFilled(e) => Some(&e.order_client_id),
            Event::OrderCanceled(e) => Some(&e.order_client_id),
            Event::OrderRejected(e) => Some(&e.order_client_id),
            Event::OrderExpired(e) => Some(&e.order_client_id),
            Event::OrderDenied(e) => Some(&e.order_client_id),
            Event::OrderLiquidated(e) => Some(&e.order_client_id),
            Event::Fill(_)
            | Event::OrderSubmitted(_)
            | Event::OrderAccepted(_)
            | Event::OrderTriggered(_)
            | Event::OrderPartiallyFilled(_)
            | Event::OrderModified(_)
            | Event::OrderCancelRejected(_)
            | Event::OrderModifyRejected(_)
            | Event::PositionOpened(_)
            | Event::PositionChanged(_)
            | Event::PositionClosed(_)
            | Event::AccountState(_)
            | Event::Funding(_)
            | Event::PositionLiquidated(_)
            | Event::CommissionCorrection(_)
            | Event::OrderResized(_) => None,
        }
    }

    /// The order client id this event NAMES, if it names one: every order lifecycle event, a bare
    /// [`Event::Fill`] and a [`Event::CommissionCorrection`] (a commission correction reaches the order its fill
    /// reached). `None` for the position, account and funding events, which name no order.
    /// **Exhaustive, no `_` arm**, so a new order-naming variant is a compile error here and never a
    /// silent `None` in a router or a bridge. On the core's per-message path: a plain match, no
    /// allocation, no formatting, no logging.
    #[inline]
    #[must_use]
    pub fn order_client_id(&self) -> Option<&OrderIdKey> {
        match self {
            Event::Fill(e) => Some(&e.order_client_id),
            Event::CommissionCorrection(e) => Some(&e.order_client_id),
            Event::OrderSubmitted(e) => Some(&e.order_client_id),
            Event::OrderAccepted(e) => Some(&e.order_client_id),
            Event::OrderRejected(e) => Some(&e.order_client_id),
            Event::OrderDenied(e) => Some(&e.order_client_id),
            Event::OrderTriggered(e) => Some(&e.order_client_id),
            Event::OrderPartiallyFilled(e) => Some(&e.order_client_id),
            Event::OrderFilled(e) => Some(&e.order_client_id),
            Event::OrderCanceled(e) => Some(&e.order_client_id),
            Event::OrderExpired(e) => Some(&e.order_client_id),
            Event::OrderLiquidated(e) => Some(&e.order_client_id),
            Event::OrderModified(e) => Some(&e.order_client_id),
            Event::OrderCancelRejected(e) => Some(&e.order_client_id),
            Event::OrderModifyRejected(e) => Some(&e.order_client_id),
            Event::OrderResized(e) => Some(&e.order_client_id),
            Event::PositionOpened(_)
            | Event::PositionChanged(_)
            | Event::PositionClosed(_)
            | Event::AccountState(_)
            | Event::Funding(_)
            | Event::PositionLiquidated(_) => None,
        }
    }

    /// [`Self::order_client_id`], mutable: a mapper that renames the order an event names (a venue's
    /// own order id read back to ours) rewrites it in place. The same variants, the same exhaustive
    /// match, and the same per-message rule: no allocation, no formatting, no logging.
    #[inline]
    pub fn order_client_id_mut(&mut self) -> Option<&mut OrderIdKey> {
        match self {
            Event::Fill(e) => Some(&mut e.order_client_id),
            Event::CommissionCorrection(e) => Some(&mut e.order_client_id),
            Event::OrderSubmitted(e) => Some(&mut e.order_client_id),
            Event::OrderAccepted(e) => Some(&mut e.order_client_id),
            Event::OrderRejected(e) => Some(&mut e.order_client_id),
            Event::OrderDenied(e) => Some(&mut e.order_client_id),
            Event::OrderTriggered(e) => Some(&mut e.order_client_id),
            Event::OrderPartiallyFilled(e) => Some(&mut e.order_client_id),
            Event::OrderFilled(e) => Some(&mut e.order_client_id),
            Event::OrderCanceled(e) => Some(&mut e.order_client_id),
            Event::OrderExpired(e) => Some(&mut e.order_client_id),
            Event::OrderLiquidated(e) => Some(&mut e.order_client_id),
            Event::OrderModified(e) => Some(&mut e.order_client_id),
            Event::OrderCancelRejected(e) => Some(&mut e.order_client_id),
            Event::OrderModifyRejected(e) => Some(&mut e.order_client_id),
            Event::OrderResized(e) => Some(&mut e.order_client_id),
            Event::PositionOpened(_)
            | Event::PositionChanged(_)
            | Event::PositionClosed(_)
            | Event::AccountState(_)
            | Event::Funding(_)
            | Event::PositionLiquidated(_) => None,
        }
    }

    /// The fill this event carries: a bare [`Event::Fill`], or the fill of an
    /// [`Event::OrderPartiallyFilled`] or an [`Event::OrderFilled`]. `None` for every other event,
    /// [`Event::CommissionCorrection`] included (a later correction of a fill's commission, not a fill).
    #[must_use]
    pub fn fill(&self) -> Option<&FillEvent> {
        match self {
            Event::Fill(f) => Some(f),
            Event::OrderPartiallyFilled(e) => Some(&e.fill),
            Event::OrderFilled(e) => Some(&e.fill),
            // every other event: carries no fill
            _ => None,
        }
    }

    /// [`Event::fill`], mutable: a mapper patches the fill it built in place (its commission, its order id).
    pub fn fill_mut(&mut self) -> Option<&mut FillEvent> {
        match self {
            Event::Fill(f) => Some(f),
            Event::OrderPartiallyFilled(e) => Some(&mut e.fill),
            Event::OrderFilled(e) => Some(&mut e.fill),
            // every other event: carries no fill
            _ => None,
        }
    }
}

#[path = "event_table_tests.rs"]
#[cfg(test)]
mod event_table_tests;

#[path = "reject_event_tests.rs"]
#[cfg(test)]
mod reject_event_tests;

#[path = "order_client_id_tests.rs"]
#[cfg(test)]
mod order_client_id_tests;

/// The WIRE half of [`AccountState::route_key`] — the field a second venue account needs and a
/// single-account box must not be able to tell exists.
///
/// Three properties, and the first is the one the whole design rests on: an UNSTAMPED snapshot
/// serializes to the exact bytes it serialized to before the field was added. Everything a
/// default-account box writes — its journal segments, its fixtures, its captures — is therefore
/// byte-for-byte unchanged, which is why the mount can stamp unconditionally instead of branching.
#[path = "account_state_route_key_tests.rs"]
#[cfg(test)]
mod account_state_route_key_tests;

/// The wire-compatibility twin of [`account_state_route_key_tests`], for the OTHER two order-client-id-less
/// venue-tagged payloads. They were left unstamped on the argument that they carry a symbol and the
/// symbol is an exact account key; it stopped being one when two accounts of a venue were allowed
/// onto one instrument, so they carry the same field now — and the same byte-identity obligation,
/// since both appear in journal segments and in captured fixtures.
#[path = "funding_and_liquidation_route_key_tests.rs"]
#[cfg(test)]
mod funding_and_liquidation_route_key_tests;

#[path = "position_side_tests.rs"]
#[cfg(test)]
mod position_side_tests;
