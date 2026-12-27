//! **[`OrderIdKey`]: an order client id as the KEY an order lives under inside, two machine words** (decision 0317 as
//! amended 2026-12-02, the owner's "why again hash or string, not number??"). The text is rendered from the key only
//! where it leaves (a venue's wire, the journal, what a person reads) and parsed into one exactly once where it comes in.
//!
//! Every id our generator mints is a fixed text around ONE number ([`super::OrderClientIdGenerator`]):
//! - v1, `<session><n>`: the session (8 lower-case hex characters, after an instance origin's `<tag>V` when there is
//!   one) and the sequence `n` in canonical decimal;
//! - v2 (decision 0270), `[<tag>W]<src><strat>[<acct>]<U><intent>[<role>][R<n>]`: the labels around `U`, the session's
//!   base plus the sequence in lower-case base36 of a fixed width;
//! - a core's ARM id, `<session>a<n>` (a v1 or v2 session, its `a`, the arm sequence in canonical decimal; the owner's
//!   «A да» of 2026-12-02);
//! - a core's REFUSAL id, `<session>r<n>` (the same under its `r`, the refusal sequence; the owner's «yes» of
//!   2026-12-24, decision 0317's amendment of that day).
//!
//! So such an id is three parts ([`OrderIdKeyParts`]): the PREFIX before the number, the number in its FORM (`0`
//! canonical decimal, `1..=12` lower-case base36 zero-padded to that width) and the SUFFIX after it: the layout journal
//! format 39 writes (decision 0316). **ONE split and ONE render** of a text, [`OrderIdKeyParts::split`] and
//! [`OrderIdKeyParts::render`]: a text splits only when its parts render back to the SAME bytes. The split does not
//! render to check that: each shape it takes is one the render inverts by construction (a v2 `U` is exactly its
//! width's lower-case base36 digits, a v1 number its canonical decimal), so a debug build checks it and release builds
//! do not pay for it (measured: the render and compare were 40% of a split's instructions).
//!
//! **The key holds numbers only** ([`OrderIdKey`], 16 bytes, `Copy`): the number of its SESSION ROW, a row of the
//! process's [`OrderSessions`] table (the prefix and the number's form, written once, of any length: an arm of a v2
//! session is ours), the number, and the suffix as three small numbers ([`super::OrderIdSuffix`]). Every other id (a
//! venue's, an operator's own, a legacy one) is FOREIGN: it gets a number of the table's foreign row once, where it
//! comes in, and its text stays in the table. The one parse ([`OrderSessions::parse`]) and the one render
//! ([`OrderSessions::render`]) go through the table, so a key is one-to-one with its text under one table: two keys
//! are equal exactly when their texts are, and a foreign key is never equal to one of ours. The EMPTY id is foreign
//! number 0 in every table ([`OrderIdKey::EMPTY`], reserved by [`OrderSessions::new`]), so it is one fixed key. A
//! session row's number is the PROCESS's: it is never written (the journal writes the parts, a snapshot the text) and
//! nothing outside the process may sort or hash by it. The one exception is the trade lease, which sends the sender's
//! numbers after declaring their rows and the reader translates them into its own table before anything reads them
//! (the N5″ amendment): its frames are written and read inside [`with_order_lease`].
//!
//! **A key's serde is its TEXT, through the table a scope names** ([`with_order_table`]): what a snapshot, a JSON
//! journal or a test writes is the bytes the text wrote. Outside a scope it is an error, never a number, so a key
//! cannot reach a disk by accident; the empty id alone is `""` in every table, so it needs none. A log line renders it only when it is printed ([`OrderSessions::display`]).
//! Inside a LEASE scope ([`with_order_lease`]) it is its sender's numbers instead, `[session, number, intent, role,
//! generation]`, and the scope's hook ([`OrderKeyLease`]) says what they mean on that connection: a connection's
//! writer and reader state implement it ([`super::OrderKeysOut`], [`super::OrderKeysIn`]), and this crate knows
//! nothing of the lease's framing (`vike_gatewayhub_client`'s `proto::order_keys`).
//!
//! **No `Hash`**: inside the core an order is found by a number (an array index), never by hashing its key (the
//! owner, 2026-12-02); a table keyed by the key does not compile. The table hashes TEXT, at the boundary, to give a
//! prefix or a foreign id its number once.
//!
//! `crates/vike-model/tests/order_client_id_property_tests.rs`'s `a_key_is_its_text` holds it over any text.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use super::format::{MAX_GENERATION, OrderIdSuffix, decode_v2_session, read_base36, reads_v1};
use super::origin::{
    MAX_ORIGIN_LEN, ORIGIN_MARK, ORIGIN_MARK_V2, SESSION_HEX_LEN, origin_of_order_client_id,
};
use super::{
    FULL_U_WIDTH, OrderClientId, OrderClientIdAccountCode, OrderClientIdIntent,
    OrderClientIdReading, OrderClientIdSource, OrderClientIdStrategyCode, U_WIDTHS,
    parse_order_client_id, write_base36, write_decimal,
};
use crate::lease_names::{LeaseName, LeaseState};

/// An id split around its number (the module doc), borrowed from its text or from a session row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderIdKeyParts<'a> {
    pub prefix: &'a str,
    /// 0: canonical decimal; `1..=12`: lower-case base36 of that width.
    pub form: u8,
    pub value: u64,
    pub suffix: &'a str,
}

impl<'a> OrderIdKeyParts<'a> {
    /// THE split: `id`'s parts when it has our generator's shape, which render back to it (the module doc), `None`
    /// otherwise (a foreign id).
    pub fn split(id: &'a str) -> Option<OrderIdKeyParts<'a>> {
        let parts = Self::shape(id)?;
        debug_assert_eq!(
            parts.render().as_ref().map(OrderClientId::as_str),
            Some(id),
            "a shape the split takes renders back to its text"
        );
        Some(parts)
    }

    fn shape(id: &'a str) -> Option<OrderIdKeyParts<'a>> {
        if let Some(OrderClientIdReading::V2(p)) = parse_order_client_id(id) {
            // `stem` is the id through `U`, `unique` is `U`
            let end = p.stem.len();
            let start = end.checked_sub(p.unique.len())?;
            let form =
                u8::try_from(p.unique.len()).ok().filter(|w| (1..=FULL_U_WIDTH).contains(w))?;
            return Some(OrderIdKeyParts {
                prefix: id.get(..start)?,
                form,
                value: read_base36(p.unique.as_bytes(), false)?,
                suffix: id.get(end..)?,
            });
        }
        Self::v1(id).or_else(|| Self::arm(id)).or_else(|| Self::refusal(id))
    }

    /// A v1 id, `<session><n>`: the session is the prefix.
    fn v1(id: &'a str) -> Option<OrderIdKeyParts<'a>> {
        let tag = origin_of_order_client_id(id).map_or(0, |origin| origin.len() + 1);
        let (prefix, digits) = id.split_at_checked(tag + SESSION_HEX_LEN)?;
        let session = prefix.get(tag..)?;
        (is_hex(session) && is_canonical_decimal(digits)).then_some(())?;
        Some(OrderIdKeyParts { prefix, form: 0, value: digits.parse().ok()?, suffix: "" })
    }

    /// A core's ARM id, `<session>a<n>` (`vike_core`'s `mint_arm_id`, the owner's «A да» of 2026-12-02): the session and
    /// its `a` are the prefix, `n` in canonical decimal the number. The number holds no `a`, so the last one ends the
    /// session. Its prefix is 9 to 18 bytes: a session row of [`OrderSessions`] like any other.
    fn arm(id: &'a str) -> Option<OrderIdKeyParts<'a>> {
        Self::marked(id, 'a')
    }

    /// A core's REFUSAL id, `<session>r<n>` (`vike_core`'s `mint_refusal_id`, the owner's «yes» of 2026-12-24): the
    /// arm id's shape under its own letter, so no text is both (the later of the two letters is followed by digits
    /// alone).
    fn refusal(id: &'a str) -> Option<OrderIdKeyParts<'a>> {
        Self::marked(id, 'r')
    }

    /// An id a core mints beside its orders, `<session><mark><n>`: [`Self::arm`]'s and [`Self::refusal`]'s one reading.
    fn marked(id: &'a str, mark: char) -> Option<OrderIdKeyParts<'a>> {
        let at = id.rfind(mark)?;
        let (session, digits) = (id.get(..at)?, id.get(at + 1..)?);
        (is_session(session) && is_canonical_decimal(digits)).then_some(())?;
        Some(OrderIdKeyParts {
            prefix: id.get(..=at)?,
            form: 0,
            value: digits.parse().ok()?,
            suffix: "",
        })
    }

    /// THE render: the id the parts spell, `prefix`, the number in its form, `suffix`. `None` for a form past base36's
    /// widest, or a value its width cannot hold.
    pub fn render(&self) -> Option<OrderClientId> {
        self.with_pieces(|[prefix, digits, suffix]| {
            let mut id = OrderClientId::new(std::str::from_utf8(prefix).ok()?);
            id.push_str(std::str::from_utf8(digits).ok()?);
            id.push_str(std::str::from_utf8(suffix).ok()?);
            Some(id)
        })
        .flatten()
    }

    /// `f` of the id's bytes in its three pieces, `prefix`, the number in its form and `suffix`, with no text built:
    /// THE writing of the number ([`Self::render`] joins the pieces, [`OrderSessions::shape_of`] judges them). `None`
    /// for a form past base36's widest, or a value its width cannot hold.
    fn with_pieces<R>(&self, f: impl FnOnce([&[u8]; 3]) -> R) -> Option<R> {
        let (mut decimal, mut base36) = ([0u8; 20], [0u8; 12]);
        let digits: &[u8] = match self.form {
            0 => write_decimal(self.value, &mut decimal),
            width @ 1..=FULL_U_WIDTH => {
                if self.value >= 36u64.pow(u32::from(width)) {
                    return None;
                }
                write_base36(self.value, usize::from(width), &mut base36)
            }
            _ => return None,
        };
        Some(f([self.prefix.as_bytes(), digits, self.suffix.as_bytes()]))
    }
}

/// Lower-case hex, a v1 session's alphabet.
fn is_hex(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A number in canonical decimal: digits, no leading zero but `0` itself (so the render gives the same text back).
fn is_canonical_decimal(digits: &str) -> bool {
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits.len() == 1 || !digits.starts_with('0'))
}

/// A session a generator mints (`super::OrderClientIdGenerator`): v1, `[<tag>V]` and 8 lower-case hex; v2, `[<tag>]W`
/// and 12 base36 (`super::format::decode_v2_session`).
pub(super) fn is_session(session: &str) -> bool {
    if decode_v2_session(session).is_some() {
        return true;
    }
    let tag = origin_of_order_client_id(session).map_or(0, |origin| origin.len() + 1);
    session.len() == tag + SESSION_HEX_LEN
        && (tag == 0 || session.as_bytes()[tag - 1] == ORIGIN_MARK as u8)
        && is_hex(&session[tag..])
}

/// **One order client id session as NUMBERS, decoded once from its text** ([`Self::of`]): v1 (`[<tag>V]<8 hex>`) or v2
/// (`[<tag>]W<base>`), its instance tag packed in a `u32` (0 untagged), a v1 session's hex and a v2 session's base. What
/// the generator mints a v2 id from, and what the ownership checks compare a key's session row with, numbers against
/// numbers ([`OrderSessions::minted_by`], [`OrderSessions::in_space`]). Never written: a session's text is what a
/// `Snapshot`, vike.db and the journal hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderIdSpace {
    /// A v2 session's base; 0 on a v1 one.
    base: u64,
    /// The instance tag, its bytes packed (`pack_tag`); 0 untagged.
    tag: u32,
    /// A v1 session's 8 hex; 0 on a v2 one.
    hex: u32,
    /// A v2 session's `<tag>W` length, 0 untagged; 0 on a v1 one.
    tag_len: u8,
    v2: bool,
}

// the generator's field (`Option<OrderIdSpace>`) is the size of the `Option<(u64, usize)>` it replaced
const _: () = assert!(std::mem::size_of::<Option<OrderIdSpace>>() == 24);

impl OrderIdSpace {
    /// The space of the session `session`; `None` for a text not of the generator's shape (a test's `sess1234`), whose
    /// ids only the text checks read (`super::order_client_id_minted_by`, `super::order_client_id_in_session_space`).
    pub fn of(session: &str) -> Option<OrderIdSpace> {
        if let Some((base, tag_len)) = decode_v2_session(session) {
            let tag = pack_tag(&session.as_bytes()[..tag_len.saturating_sub(1)]);
            let tag_len = u8::try_from(tag_len).ok()?;
            return Some(OrderIdSpace { base, tag, hex: 0, tag_len, v2: true });
        }
        if !is_session(session) {
            return None;
        }
        let tag = origin_of_order_client_id(session).unwrap_or_default();
        let hex = u32::from_str_radix(&session[session.len() - SESSION_HEX_LEN..], 16).ok()?;
        Some(OrderIdSpace { base: 0, tag: pack_tag(tag.as_bytes()), hex, tag_len: 0, v2: false })
    }

    /// Whether it is a v2 session's.
    pub fn is_v2(self) -> bool {
        self.v2
    }

    /// **The session's text, rendered from its numbers**: the text [`Self::of`] decoded it from, as each form is
    /// canonical (a tag of lower-case letters and digits, a v2 base's 12 lower-case base36 digits, a v1 session's 8
    /// lower-case hex).
    fn write_session(self, out: &mut String) {
        let packed = self.tag.to_be_bytes();
        let tag = &packed[..packed.iter().position(|&b| b == 0).unwrap_or(packed.len())];
        out.extend(tag.iter().map(|&b| char::from(b)));
        if self.v2 {
            out.push(ORIGIN_MARK_V2);
            let mut digits = [0u8; 12];
            out.extend(write_base36(self.base, 12, &mut digits).iter().map(|&b| char::from(b)));
        } else {
            if !tag.is_empty() {
                out.push(ORIGIN_MARK);
            }
            out.push_str(&format!("{:08x}", self.hex));
        }
    }

    /// A v2 session's `(base, tag prefix length)`, the prefix being `<tag>W`; `None` on a v1 one.
    pub(super) fn v2(self) -> Option<(u64, usize)> {
        self.v2.then_some((self.base, usize::from(self.tag_len)))
    }

    /// The tag rule of `super::order_client_id_minted_by` for a v2 id tagged `tag` (packed, 0 untagged) whose `U` is
    /// `width` wide: the session's tag, or none at a width of 10 or more.
    fn admits_tag(self, tag: u32, width: u8) -> bool {
        if tag == 0 { width >= U_WIDTHS[2] } else { tag == self.tag }
    }
}

/// An instance tag's bytes (at most [`MAX_ORIGIN_LEN`], none of them 0) as one number, one-to-one: 0 is no tag.
fn pack_tag(tag: &[u8]) -> u32 {
    let mut packed = [0u8; MAX_ORIGIN_LEN];
    packed[..tag.len()].copy_from_slice(tag);
    u32::from_be_bytes(packed)
}

#[cfg(debug_assertions)]
thread_local! {
    /// How many texts [`OrderSessions::parse`] parsed on this thread ([`parses_on_this_thread`]).
    static PARSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// **How many texts this thread parsed into keys** (debug builds only; a debug check's own parses are not counted): a
/// test's proof that a path parses nothing on the thread it runs on (decision 0317: the core thread is handed keys).
#[cfg(debug_assertions)]
pub fn parses_on_this_thread() -> u64 {
    PARSES.with(std::cell::Cell::get)
}

/// The session row of every foreign id ([`OrderSessions`]): its number is the id's place among the foreign ids.
pub const FOREIGN_SESSION: u32 = 0;

/// An order client id as a key (the module doc): its session row, its number and its suffix. Equal exactly when the
/// texts are, under one [`OrderSessions`]. `Ord` orders a small sorted list (a binary search), and compares the
/// number, then the session row, then the suffix: so within ONE session row a later mint is greater than every
/// generation of an earlier one, and a later generation of one mint is greater than its earlier ones
/// ([`Self::next_generation`]), which is what "the newest member of a modify chain" reads
/// (`vike_execution::OrderChainMembers`).
///
/// shortcut: across session rows (a v1 chain's members against its v2 fresh mints) `Ord` is the numbers' order, not
/// the mints' time order; carry a mint sequence in the key if a chain spanning two rows must name its newest member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OrderIdKey {
    number: u64,
    session: u32,
    suffix: OrderIdSuffix,
}

const _: () = assert!(std::mem::size_of::<OrderIdKey>() == 16, "a key is two machine words");

/// **No conversion trait makes a key, its parts or its shape from text** (decision 0317): a `FromStr` (and so a
/// `.parse()`), `From` or `TryFrom` of a text (`&str`, `String`, `&String`, `Box<str>`, `Cow<str>`, an
/// `OrderClientId` or a borrowed one) would be a text door no call-site scan can tell from any other
/// `.parse()`/`.into()`, so it is refused here, by type. Each impl below makes `some_item` ambiguous for a type that
/// has that conversion, and the crate stops compiling. Every other way to read an id's text is a named door, counted
/// by `crates/vike-core/src/runtime/tests/text_doors.rs`'s `an_order_ids_text_is_keyed_only_where_it_enters`.
const _: fn() = || {
    trait AmbiguousIfConverted<A> {
        fn some_item() {}
    }
    impl<T: ?Sized> AmbiguousIfConverted<()> for T {}
    macro_rules! refused {
        ($($marker:ident: $conversion:path),* $(,)?) => {$(
            struct $marker;
            impl<T: $conversion> AmbiguousIfConverted<$marker> for T {}
        )*};
    }
    refused!(
        FromText: std::str::FromStr,
        FromBorrowed: From<&'static str>,
        TryFromBorrowed: TryFrom<&'static str>,
        FromString: From<String>,
        TryFromString: TryFrom<String>,
        FromStringRef: From<&'static String>,
        TryFromStringRef: TryFrom<&'static String>,
        FromBoxStr: From<Box<str>>,
        TryFromBoxStr: TryFrom<Box<str>>,
        FromCow: From<std::borrow::Cow<'static, str>>,
        TryFromCow: TryFrom<std::borrow::Cow<'static, str>>,
        FromId: From<OrderClientId>,
        TryFromId: TryFrom<OrderClientId>,
        FromIdRef: From<&'static OrderClientId>,
        TryFromIdRef: TryFrom<&'static OrderClientId>,
    );
    let _ = <OrderIdKey as AmbiguousIfConverted<_>>::some_item;
    let _ = <OrderIdKeyParts<'static> as AmbiguousIfConverted<_>>::some_item;
    let _ = <OrderIdShape as AmbiguousIfConverted<_>>::some_item;
};

impl OrderIdKey {
    /// The empty id's key (an order nobody named yet): foreign number 0, which every [`OrderSessions`] holds for `""`.
    pub const EMPTY: OrderIdKey =
        OrderIdKey { number: 0, session: FOREIGN_SESSION, suffix: OrderIdSuffix::NONE };

    /// Whether it is [`Self::EMPTY`].
    pub fn is_empty(&self) -> bool {
        *self == OrderIdKey::EMPTY
    }

    /// The key of number `number` of session row `session`, with `suffix`: a mint's, or a table's.
    pub(super) fn of(session: u32, number: u64, suffix: OrderIdSuffix) -> OrderIdKey {
        OrderIdKey { number, session, suffix }
    }

    /// Its session row ([`FOREIGN_SESSION`] for a foreign id).
    pub fn session(&self) -> u32 {
        self.session
    }

    /// Its number: the id's number in its session row's form, or a foreign id's place.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The text after its number, as numbers ([`OrderIdSuffix::NONE`] for a v1 id, an arm or a foreign id).
    pub fn suffix(&self) -> OrderIdSuffix {
        self.suffix
    }

    /// Whether it is one of ours (its text has our generator's shape), not a foreign key.
    pub fn is_ours(&self) -> bool {
        self.session != FOREIGN_SESSION
    }

    /// The key a trade lease carried as its SENDER's numbers (decision 0317's N5″ amendment): `None` when the suffix
    /// is not one a mint writes, or a foreign key carries one, so no key renders a text its sender's could not. The
    /// reader translates it ([`lease_read`]) before anything reads it.
    pub fn from_numbers(session: u32, number: u64, suffix: OrderIdSuffix) -> Option<OrderIdKey> {
        let written = if session == FOREIGN_SESSION {
            suffix == OrderIdSuffix::NONE
        } else {
            OrderIdSuffix::read(suffix.write().as_bytes()) == Some(suffix)
        };
        written.then_some(OrderIdKey::of(session, number, suffix))
    }

    /// **The successor of a cancel-then-new modify** (decision 0270): the same session row, number and labels, its
    /// replacement one on (`…` is `…R1` then, `…R<n>` is `…R<n+1>`). `None` for a key that is not a v2 id (a v1 id, an
    /// arm, a foreign one: no intent), or past `max_gen` (the engine shape's cap, `0` on a no-`R` shape, never past
    /// [`MAX_GENERATION`]): the caller then mints a fresh id, and `OrderRecord::replaces` still links the two.
    pub fn next_generation(self, max_gen: u8) -> Option<OrderIdKey> {
        let generation = self.suffix.generation + 1;
        let v2 = self.is_ours() && self.suffix.intent != 0;
        (v2 && generation <= max_gen.min(MAX_GENERATION))
            .then_some(OrderIdKey { suffix: OrderIdSuffix { generation, ..self.suffix }, ..self })
    }

    /// **The first order of its cancel-then-new chain** (decision 0270): the same key at generation 0, which every
    /// [`Self::next_generation`] of it shares. Itself for a key never replaced, a v1 id, an arm or a foreign one. Not
    /// the chain's first order past the cap, whose replacement is a fresh mint.
    pub fn first_generation(self) -> OrderIdKey {
        OrderIdKey { suffix: OrderIdSuffix { generation: 0, ..self.suffix }, ..self }
    }

    /// The same number and suffix in session row `row`: a lease reader's translation of one of ours into its own table.
    pub fn in_row(self, row: u32) -> OrderIdKey {
        debug_assert_ne!(row, FOREIGN_SESSION, "a key of ours stays ours");
        OrderIdKey { session: row, ..self }
    }
}

impl Default for OrderIdKey {
    fn default() -> Self {
        OrderIdKey::EMPTY
    }
}

/// **A trade lease's meaning of a key's numbers** (decision 0317's N5″ amendment, its second format step): inside
/// [`with_order_lease`] a key's serde is its SENDER's numbers, `[session, number, intent, role, generation]`, and this
/// hook says what they mean on one connection. A connection's writer and reader state implement it
/// ([`super::OrderKeysOut`], [`super::OrderKeysIn`]); the lease's framing is `vike_gatewayhub_client`'s
/// `proto::order_keys`. The empty id needs no hook: it is foreign number 0 in every table.
pub trait OrderKeyLease: Send {
    /// `key`, of `sessions`, is about to be written: note what the peer must be told before the frame. `Err` refuses
    /// the frame.
    fn write(&mut self, key: OrderIdKey, sessions: &OrderSessions) -> Result<(), String>;
    /// The peer's `key` as this process's: `Err` for a number the peer never declared.
    fn read(&mut self, key: OrderIdKey) -> Result<OrderIdKey, String>;
}

/// What a key's serde goes through on a thread.
enum Scope {
    /// Its text, through the table ([`with_order_table`]).
    Text(Arc<OrderSessions>),
    /// Its sender's numbers, through the table and the lease's hook ([`with_order_lease`],
    /// [`with_order_lease_naming`]).
    Lease(Arc<OrderSessions>, Hook),
}

/// What a lease scope notes and reads its keys (and, numbering names, its names) through.
enum Hook {
    /// A shared hook, locked per key ([`with_order_lease`]: the observe stream's numbered form). Numbers no name.
    Shared(Arc<Mutex<dyn OrderKeyLease>>),
    /// A trade lease half's whole state, moved in for one frame ([`with_order_lease_naming`]): read with no lock, and
    /// the scope numbers names.
    Owned(LeaseState),
}

impl Scope {
    fn table(&self) -> &Arc<OrderSessions> {
        match self {
            Scope::Text(table) | Scope::Lease(table, _) => table,
        }
    }
}

thread_local! {
    /// The scope a key's serde goes through on this thread ([`with_order_table`], [`with_order_lease`]); `None` outside
    /// every scope.
    static ORDER_TABLE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// `f` with `scope` as this thread's, the one before back after, a panic included, so scopes nest.
fn within<R>(scope: Scope, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Scope>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            ORDER_TABLE.with(|t| *t.borrow_mut() = before);
        }
    }
    let _restore = Restore(ORDER_TABLE.with(|t| t.replace(Some(scope))));
    f()
}

/// **`f` with `sessions` as this thread's order table**: until it returns, a key serializes as its text
/// ([`OrderSessions::render`]) and deserializes from one ([`OrderSessions::parse`]) through `sessions`. The table
/// before is back after, a panic included, so scopes nest.
pub fn with_order_table<R>(sessions: &Arc<OrderSessions>, f: impl FnOnce() -> R) -> R {
    within(Scope::Text(Arc::clone(sessions)), f)
}

/// **`f` as a lease's frame** (the module doc): until it returns, a key serializes as its numbers in `sessions`, noted
/// by `lease` first ([`OrderKeyLease::write`]), and deserializes from its sender's numbers into `sessions` through
/// `lease` ([`OrderKeyLease::read`]); a paper trade id crosses as its key's numbers and its count. Everything else that
/// reads the table in scope (a text of the paper shape read) reads `sessions`. Every name stays its word. The scope
/// before is back after, a panic included.
pub fn with_order_lease<R>(
    sessions: &Arc<OrderSessions>,
    lease: Arc<Mutex<dyn OrderKeyLease>>,
    f: impl FnOnce() -> R,
) -> R {
    within(Scope::Lease(Arc::clone(sessions), Hook::Shared(lease)), f)
}

/// **`f` as a trade lease's frame, which NUMBERS NAMES too** (`crate::lease_names`'s module doc; the lease's halves,
/// `vike_gatewayhub_client`'s `proto::order_keys`): [`with_order_lease`]'s keys, noted and read through `state` (the
/// connection's writer or reader, [`LeaseState`]), and a venue, an order's kind and lifetime, a fill's sides, an event's
/// kind and every enum of our vocabulary as their codes, a symbol, an account, an account label and an asset as the
/// connection's numbers. `state` is moved into the thread's scope for `f` and back after, a panic included, so a key or
/// a name is noted with no lock. `None` there (a state its writer never had) writes the frame unnumbered, under the
/// table alone, which the peer refuses as undecodable.
pub fn with_order_lease_naming<R>(
    sessions: &Arc<OrderSessions>,
    state: &mut Option<LeaseState>,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore<'a> {
        before: Option<Scope>,
        state: &'a mut Option<LeaseState>,
    }
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            let before = self.before.take();
            let left = ORDER_TABLE.with(|t| std::mem::replace(&mut *t.borrow_mut(), before));
            if let Some(Scope::Lease(_, Hook::Owned(state))) = left {
                *self.state = Some(state);
            }
        }
    }
    let Some(owned) = state.take() else {
        return within(Scope::Text(Arc::clone(sessions)), f);
    };
    let scope = Scope::Lease(Arc::clone(sessions), Hook::Owned(owned));
    let _restore = Restore { before: ORDER_TABLE.with(|t| t.replace(Some(scope))), state };
    f()
}

/// **Whether this thread is inside a scope that numbers names** ([`with_order_lease_naming`]): where a venue, an
/// order's kind and lifetime, a fill's sides, an event's kind and every enum of our vocabulary are their codes and a
/// symbol, an account and an asset this connection's numbers (`crate::lease_names`). `false` everywhere else.
#[inline]
pub fn names_numbered() -> bool {
    ORDER_TABLE.with(|t| matches!(t.borrow().as_ref(), Some(Scope::Lease(_, Hook::Owned(_)))))
}

/// **`name` about to be written as its number in a scope that numbers names** ([`names_numbered`]): its number on this
/// connection, noted for the declaration ahead of the frame when new (`crate::lease_names::LeaseNamesOut`). `Err`
/// outside such a scope, in a reader's, or when the name cannot be declared. The serde of a name in that scope calls it
/// (`crate::lease_names`), and so does the lease's binary form (`vike_gatewayhub_client`'s compact frames).
pub fn lease_name_write(name: LeaseName) -> Result<u32, String> {
    ORDER_TABLE.with(|t| match t.borrow_mut().as_mut() {
        Some(Scope::Lease(_, Hook::Owned(LeaseState::Out(out)))) => out.names.number(name),
        // not-a-refusal: a program wrote a name as a number outside a numbering writer (a bug), no person's input
        _ => Err("a name written as a number outside a numbering writer's scope".into()),
    })
}

/// **The name the peer declared as `number`** in a reader's scope that numbers names (`crate::lease_names::LeaseNamesIn`):
/// `Err` for a number it never declared, or outside such a scope.
pub fn lease_name_read(number: u32) -> Result<LeaseName, String> {
    ORDER_TABLE.with(|t| match t.borrow().as_ref() {
        Some(Scope::Lease(_, Hook::Owned(LeaseState::In(read)))) => read.names.name(number),
        // not-a-refusal: a program read a name as a number outside a numbering reader (a bug), no person's input
        _ => Err("a name read as a number outside a numbering reader's scope".into()),
    })
}

/// `f` of the table in scope on this thread ([`with_order_table`], [`with_order_lease`]), `None` outside every scope:
/// what a type that holds a key renders its text through where no table is passed (`crate::events::TradeId`'s serde).
pub(crate) fn in_scope<R>(f: impl FnOnce(Option<&OrderSessions>) -> R) -> R {
    ORDER_TABLE.with(|t| f(t.borrow().as_ref().map(|scope| &**scope.table())))
}

/// The table [`with_order_table`] put in scope on this thread, `None` outside every scope: what a reader that parses
/// keys out of a file (the journal's walk) parses into when its caller holds the table the keys must mean something
/// under.
pub fn order_table_in_scope() -> Option<Arc<OrderSessions>> {
    ORDER_TABLE.with(|t| t.borrow().as_ref().map(|scope| Arc::clone(scope.table())))
}

/// [`OrderKeyLease::write`] of `key` by the lease in scope, `None` outside a lease scope. The empty id is noted by none.
fn lease_note(key: OrderIdKey) -> Option<Result<(), String>> {
    ORDER_TABLE.with(|t| match t.borrow_mut().as_mut()? {
        Scope::Lease(_, _) if key.is_empty() => Some(Ok(())),
        Scope::Lease(table, Hook::Shared(lease)) => {
            Some(lease.lock().unwrap_or_else(PoisonError::into_inner).write(key, table))
        }
        Scope::Lease(table, Hook::Owned(LeaseState::Out(out))) => Some(out.keys.write(key, table)),
        Scope::Lease(table, Hook::Owned(LeaseState::In(read))) => Some(read.keys.write(key, table)),
        Scope::Text(_) => None,
    })
}

/// **`key` about to be written as its numbers by a lease** ([`with_order_lease`]): noted by its hook. `Err` outside a
/// lease scope, or when the hook refuses it. The serde of a key in that scope calls it; so does a lease's own binary
/// form (`vike_gatewayhub_client`'s compact frames), which writes [`OrderIdKey::session`], [`OrderIdKey::number`] and
/// [`OrderIdKey::suffix`] after it.
pub fn lease_write(key: OrderIdKey) -> Result<(), String> {
    match lease_note(key) {
        Some(noted) => noted,
        // not-a-refusal: a program wrote a lease's key outside a lease's scope (a bug), no person's input
        None => Err("an order key written as numbers outside a lease's scope".into()),
    }
}

/// **The key a lease read as its sender's numbers** ([`with_order_lease`]): its hook's translation into the table in
/// scope. `Err` for a suffix no mint writes ([`OrderIdKey::from_numbers`]), a number the peer never declared, or
/// outside a lease scope. Foreign number 0 is the empty id in every table: it needs no declaration.
pub fn lease_read(session: u32, number: u64, suffix: OrderIdSuffix) -> Result<OrderIdKey, String> {
    let Some(key) = OrderIdKey::from_numbers(session, number, suffix) else {
        // not-a-refusal: a peer program wrote a suffix no mint writes (no person's input); its lease ends on it
        return Err("an order key whose suffix no mint writes".to_string());
    };
    ORDER_TABLE.with(|t| match t.borrow_mut().as_mut() {
        Some(Scope::Lease(_, _)) if key.is_empty() => Ok(key),
        Some(Scope::Lease(_, Hook::Shared(lease))) => {
            lease.lock().unwrap_or_else(PoisonError::into_inner).read(key)
        }
        Some(Scope::Lease(_, Hook::Owned(LeaseState::In(read)))) => read.keys.read(key),
        Some(Scope::Lease(_, Hook::Owned(LeaseState::Out(out)))) => out.keys.read(key),
        // not-a-refusal: a program read a lease's key outside a lease's scope (a bug), no person's input
        _ => Err("an order key read as numbers outside a lease's scope".into()),
    })
}

/// Whether a lease scope is this thread's ([`with_order_lease`]): where a paper trade id is its key's numbers and its
/// count (`crate::events::TradeId`'s serde).
pub(crate) fn in_lease() -> bool {
    ORDER_TABLE.with(|t| matches!(t.borrow().as_ref(), Some(Scope::Lease(..))))
}

/// Its TEXT, rendered by the table in scope: the bytes an [`OrderClientId`] writes. An error outside a scope, but for
/// [`OrderIdKey::EMPTY`], which is `""` in every table (a request nobody named yet crosses any pipe). In a lease scope,
/// its numbers ([`lease_write`]).
impl serde::Serialize for OrderIdKey {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if let Some(noted) = lease_note(*self) {
            noted.map_err(serde::ser::Error::custom)?;
            let OrderIdSuffix { intent, role, generation } = self.suffix;
            return (self.session, self.number, intent, role, generation).serialize(s);
        }
        if self.is_empty() {
            return s.serialize_str("");
        }
        let text =
            ORDER_TABLE.with(|t| t.borrow().as_ref().map(|scope| scope.table().render(*self)));
        let Some(text) = text else {
            // not-a-refusal: a program serialized a key with no table in scope (a bug), no person's input
            return Err(serde::ser::Error::custom(
                "an order key serialized outside its table's scope",
            ));
        };
        text.serialize(s)
    }
}

/// A text, parsed by the table in scope. An error outside a scope, but for `""` ([`OrderIdKey::EMPTY`]). In a lease
/// scope, its sender's numbers ([`lease_read`]).
impl<'de> serde::Deserialize<'de> for OrderIdKey {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<OrderIdKey, D::Error> {
        if in_lease() {
            let (session, number, intent, role, generation) =
                <(u32, u64, u8, u8, u8)>::deserialize(d)?;
            return lease_read(session, number, OrderIdSuffix { intent, role, generation })
                .map_err(serde::de::Error::custom);
        }
        let text = OrderClientId::deserialize(d)?;
        if text.is_empty() {
            return Ok(OrderIdKey::EMPTY);
        }
        let key = ORDER_TABLE
            .with(|t| t.borrow().as_ref().map(|scope| scope.table().parse(text.as_str())));
        let Some(key) = key else {
            // not-a-refusal: a program read a key with no table in scope (a bug), no person's input
            return Err(serde::de::Error::custom(
                "an order key deserialized outside its table's scope",
            ));
        };
        Ok(key)
    }
}

/// A key's text for a log line ([`OrderSessions::display`]): rendered through its table only when it is printed, so a
/// line whose level is off renders nothing.
pub struct OrderIdKeyDisplay<'a> {
    sessions: &'a OrderSessions,
    key: OrderIdKey,
}

impl fmt::Display for OrderIdKeyDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.sessions.render(self.key).as_str(), f)
    }
}

/// One session row: the text before the number and the number's form.
#[derive(Debug)]
struct SessionRow {
    prefix: Box<str>,
    form: u8,
    /// A v2 row's labels ([`OrderSessions::row_labels`]), read once where the row is added; `None` for any other.
    labels: Option<OrderIdRowLabels>,
    /// Whose ids the row holds ([`RowOwner`]), read once where the row is added.
    owner: RowOwner,
}

/// **Whose ids a session row holds**, decoded once from its prefix where the row is added: what
/// [`OrderSessions::minted_by`] and [`OrderSessions::in_space`] compare a session's [`OrderIdSpace`] with.
#[derive(Debug, Clone, Copy)]
enum RowOwner {
    /// A v1 session's ids (`[<tag>V]<8 hex>` and a decimal): that session.
    V1(OrderIdSpace),
    /// v2 ids (`[<tag>W]<src><strat>[<acct>]` and `U`): their instance tag packed (0 untagged), and their source.
    V2 { tag: u32, src: OrderClientIdSource },
    /// Neither: the foreign row, an arm row (`<session>a`), a refusal row (`<session>r`), a prefix no mint writes.
    Other,
}

impl RowOwner {
    /// The owner of a row of `prefix` in `form`, whose v2 labels and tag (`labels`) were read already.
    fn of_row(prefix: &str, form: u8, labels: Option<(OrderIdRowLabels, u32)>) -> RowOwner {
        match (labels, OrderIdSpace::of(prefix)) {
            // no wider than base36's widest: a lease may declare any form
            (Some((labels, tag)), _) if form <= FULL_U_WIDTH => {
                RowOwner::V2 { tag, src: labels.src }
            }
            (None, Some(session)) if form == 0 && !session.v2 => RowOwner::V1(session),
            _ => RowOwner::Other,
        }
    }
}

/// **The labels every v2 id of one session row carries** (the prefix states them: `[<tag>W]<src><strat>[<acct>]`):
/// what [`parse_order_client_id`] reads out of such an id, kept on its row so a key's are read without its text
/// ([`OrderSessions::row_labels`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderIdRowLabels {
    pub src: OrderClientIdSource,
    pub strat: OrderClientIdStrategyCode,
    /// `None` in the Binance compact shape, which carries no account.
    pub account: Option<OrderClientIdAccountCode>,
}

impl OrderIdRowLabels {
    /// The labels of a row of `prefix` in `form`, and its instance tag packed (0 untagged): an id of the row read whole,
    /// its `U` zeros and an intent after it (no label lies in either), as `super::OrderClientIdStem::given` reads a stem.
    /// `None` for a row of a canonical decimal (v1, arm, refusal) and for a prefix no v2 id starts with.
    fn of_row(prefix: &str, form: u8) -> Option<(OrderIdRowLabels, u32)> {
        if form == 0 {
            return None;
        }
        let mut id = String::with_capacity(prefix.len() + usize::from(form) + 2);
        id.push_str(prefix);
        id.extend(std::iter::repeat_n('0', usize::from(form)));
        id.push_str(OrderClientIdIntent::OpenLong.code());
        match parse_order_client_id(&id)? {
            OrderClientIdReading::V2(p) => Some((
                OrderIdRowLabels { src: p.src, strat: p.strat, account: p.account },
                pack_tag(p.origin.unwrap_or_default().as_bytes()),
            )),
            OrderClientIdReading::V1 { .. } => None,
        }
    }
}

/// **What [`parse_order_client_id`] reads an id as, without its borrowed text**: a v2 id's labels, or a v1 one (any
/// text of the v1 alphabet reads so). What [`OrderSessions::shape_of`] answers of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderIdShape {
    /// [`OrderClientIdReading::V1`].
    V1,
    /// [`OrderClientIdReading::V2`]: its labels.
    V2(OrderIdRowLabels),
}

impl OrderIdShape {
    /// `text`'s shape: [`parse_order_client_id`] of it. Only a FOREIGN id's text is read so ([`OrderSessions::shape_of`]).
    pub fn of_text(text: &str) -> Option<OrderIdShape> {
        Some(match parse_order_client_id(text)? {
            OrderClientIdReading::V1 { .. } => OrderIdShape::V1,
            OrderClientIdReading::V2(p) => OrderIdShape::V2(OrderIdRowLabels {
                src: p.src,
                strat: p.strat,
                account: p.account,
            }),
        })
    }
}

/// The table's rows and its foreign ids, and their indexes by text.
#[derive(Debug, Default)]
struct Tables {
    /// Row 0 is [`FOREIGN_SESSION`]'s, holding no prefix.
    rows: Vec<SessionRow>,
    /// Each prefix's rows, one per form it was seen in (nearly always one).
    by_prefix: HashMap<Box<str>, Vec<(u8, u32)>>,
    /// A foreign id's text at its number.
    foreign: Vec<OrderClientId>,
    by_foreign: HashMap<OrderClientId, u64>,
}

/// **The session table** (decision 0317 as amended 2026-12-02): every (prefix, form) a key names, and every foreign
/// id, numbered once, in arrival order; rows are only added. One table per process, shared (an `Arc`) by everyone who
/// parses or renders: the core, the gateway reader, the journal's writer and the door. A key read under one table is
/// rendered by it; a key of another table means nothing. [`Self::with_parts`] lends parts under the table's lock: its
/// closure must not ask the table again.
#[derive(Debug)]
pub struct OrderSessions {
    tables: RwLock<Tables>,
}

impl Default for OrderSessions {
    fn default() -> Self {
        OrderSessions::new()
    }
}

impl OrderSessions {
    /// An empty table: the foreign row, and the empty id as foreign number 0 ([`OrderIdKey::EMPTY`]).
    pub fn new() -> OrderSessions {
        let empty = OrderClientId::default();
        let tables = Tables {
            rows: vec![SessionRow {
                prefix: Box::from(""),
                form: 0,
                labels: None,
                owner: RowOwner::Other,
            }],
            foreign: vec![empty.clone()],
            by_foreign: HashMap::from([(empty, OrderIdKey::EMPTY.number)]),
            ..Tables::default()
        };
        OrderSessions { tables: RwLock::new(tables) }
    }

    /// The row of `prefix` in `form`, added once (its labels and owner read off the prefix as it is added).
    pub fn row(&self, prefix: &str, form: u8) -> u32 {
        self.row_read(prefix, form, || {
            let labels = OrderIdRowLabels::of_row(prefix, form);
            (labels.map(|(labels, _)| labels), RowOwner::of_row(prefix, form, labels))
        })
    }

    /// **The row of the arm ids of the session `space`** (`<session>a` in canonical decimal, a core's `mint_arm_id`),
    /// by the session's NUMBERS: its prefix rendered from them ([`OrderIdSpace::write_session`]), never read, and
    /// added once. The row [`Self::parse`] splits an arm id's text into: no session's and no v2 id's
    /// (`RowOwner::Other`, no labels).
    pub fn arm_row(&self, space: OrderIdSpace) -> u32 {
        self.marked_row(space, 'a')
    }

    /// **The row of the refusal ids of the session `space`** (`<session>r` in canonical decimal, a core's
    /// `mint_refusal_id`): [`Self::arm_row`]'s twin under the refusal's letter, the row [`Self::parse`] splits a
    /// refusal id's text into.
    pub fn refusal_row(&self, space: OrderIdSpace) -> u32 {
        self.marked_row(space, 'r')
    }

    /// [`Self::arm_row`]'s and [`Self::refusal_row`]'s one body: the row of `<session><mark>` in canonical decimal.
    fn marked_row(&self, space: OrderIdSpace, mark: char) -> u32 {
        let mut prefix = String::with_capacity(MAX_ORIGIN_LEN + 2 + 12);
        space.write_session(&mut prefix);
        prefix.push(mark);
        self.row_read(&prefix, 0, || (None, RowOwner::Other))
    }

    /// The row of `prefix` in `form`, added once with the labels and owner `read` gives.
    fn row_read(
        &self,
        prefix: &str,
        form: u8,
        read: impl FnOnce() -> (Option<OrderIdRowLabels>, RowOwner),
    ) -> u32 {
        fn find(t: &Tables, prefix: &str, form: u8) -> Option<u32> {
            t.by_prefix.get(prefix)?.iter().find(|(f, _)| *f == form).map(|&(_, row)| row)
        }
        if let Some(row) =
            find(&self.tables.read().unwrap_or_else(PoisonError::into_inner), prefix, form)
        {
            return row;
        }
        let mut t = self.tables.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(row) = find(&t, prefix, form) {
            return row;
        }
        let row = u32::try_from(t.rows.len()).unwrap_or(u32::MAX);
        let (labels, owner) = read();
        t.rows.push(SessionRow { prefix: Box::from(prefix), form, labels, owner });
        t.by_prefix.entry(Box::from(prefix)).or_default().push((form, row));
        row
    }

    /// The number of the foreign id `text`, added once.
    fn foreign(&self, text: &str) -> u64 {
        let id = OrderClientId::new(text);
        let found =
            self.tables.read().unwrap_or_else(PoisonError::into_inner).by_foreign.get(&id).copied();
        if let Some(number) = found {
            return number;
        }
        let mut t = self.tables.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(&number) = t.by_foreign.get(&id) {
            return number;
        }
        let number = t.foreign.len() as u64;
        t.foreign.push(id.clone());
        t.by_foreign.insert(id, number);
        number
    }

    /// **THE parse**: `text`'s key, one of ours when [`OrderIdKeyParts::split`] reads it and its suffix is one a mint
    /// writes ([`OrderIdSuffix::read`]), a foreign one otherwise. A debug build counts it on its thread
    /// ([`parses_on_this_thread`]).
    pub fn parse(&self, text: &str) -> OrderIdKey {
        #[cfg(debug_assertions)]
        PARSES.with(|n| n.set(n.get() + 1));
        self.parse_uncounted(text)
    }

    /// [`Self::parse`], not counted: a debug check's own, and a test's key (`crate::test_support::key`).
    pub(crate) fn parse_uncounted(&self, text: &str) -> OrderIdKey {
        match OrderIdKeyParts::split(text) {
            Some(parts) => self.key_of_parts(parts).unwrap_or_else(|| self.foreign_key(text)),
            None => self.foreign_key(text),
        }
    }

    /// **THE parse without its insert**: `text`'s key when the table already holds what it names (its session row, or
    /// the foreign id), the key [`Self::parse`] would give; `None` when parsing it would ADD a row or a foreign id. What
    /// a door asks of a text that must name an order already there (an operator's cancel, modify or confirm), so a
    /// text nobody minted is refused without growing the process's table for its life.
    pub fn lookup(&self, text: &str) -> Option<OrderIdKey> {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(parts) = OrderIdKeyParts::split(text)
            && let Some(suffix) = OrderIdSuffix::read(parts.suffix.as_bytes())
        {
            let rows = t.by_prefix.get(parts.prefix)?;
            let &(_, row) = rows.iter().find(|(form, _)| *form == parts.form)?;
            return Some(OrderIdKey::of(row, parts.value, suffix));
        }
        let number = *t.by_foreign.get(&OrderClientId::new(text))?;
        Some(OrderIdKey::of(FOREIGN_SESSION, number, OrderIdSuffix::NONE))
    }

    /// The key of `parts` (a journal's, a mint's): `None` when their suffix is not one a mint writes (the text is then
    /// a foreign id).
    pub fn key_of_parts(&self, parts: OrderIdKeyParts<'_>) -> Option<OrderIdKey> {
        let suffix = OrderIdSuffix::read(parts.suffix.as_bytes())?;
        Some(OrderIdKey::of(self.row(parts.prefix, parts.form), parts.value, suffix))
    }

    fn foreign_key(&self, text: &str) -> OrderIdKey {
        OrderIdKey::of(FOREIGN_SESSION, self.foreign(text), OrderIdSuffix::NONE)
    }

    /// **THE render**: the text `key` was parsed from or minted as. Empty for a key this table did not give.
    pub fn render(&self, key: OrderIdKey) -> OrderClientId {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        if !key.is_ours() {
            return usize::try_from(key.number)
                .ok()
                .and_then(|at| t.foreign.get(at))
                .cloned()
                .unwrap_or_default();
        }
        let Some(row) = t.rows.get(key.session as usize) else { return OrderClientId::default() };
        let suffix = key.suffix.write();
        let parts = OrderIdKeyParts {
            prefix: &row.prefix,
            form: row.form,
            value: key.number,
            suffix: suffix.as_str(),
        };
        parts.render().unwrap_or_default()
    }

    /// `key`'s text for a log line: rendered only when it is printed ([`OrderIdKeyDisplay`]).
    pub fn display(&self, key: OrderIdKey) -> OrderIdKeyDisplay<'_> {
        OrderIdKeyDisplay { sessions: self, key }
    }

    /// `f` of `key`'s parts (the journal's writer), `None` for a foreign key.
    pub fn with_parts<R>(
        &self,
        key: OrderIdKey,
        f: impl FnOnce(Option<OrderIdKeyParts<'_>>) -> R,
    ) -> R {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        let row = t.rows.get(key.session as usize).filter(|_| key.is_ours());
        let suffix = key.suffix.write();
        f(row.map(|row| OrderIdKeyParts {
            prefix: &row.prefix,
            form: row.form,
            value: key.number,
            suffix: suffix.as_str(),
        }))
    }

    /// Session row `row`'s prefix and form, `None` for the foreign row or one past the table: what a trade lease's
    /// writer declares before the first key of that row (decision 0317's N5″ amendment).
    pub fn row_of(&self, row: u32) -> Option<(Box<str>, u8)> {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        let at = usize::try_from(row).ok().filter(|&at| at != FOREIGN_SESSION as usize)?;
        t.rows.get(at).map(|r| (r.prefix.clone(), r.form))
    }

    /// **The labels of a v2 key of ours**, its session row's ([`OrderIdRowLabels`]): what [`parse_order_client_id`]
    /// reads out of its text, read with no text. `None` for any other key (a v1 id, an arm, a refusal, a foreign
    /// one), whose text a caller reads instead.
    pub fn row_labels(&self, key: OrderIdKey) -> Option<OrderIdRowLabels> {
        if !key.is_ours() || key.suffix.intent == 0 {
            return None;
        }
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        t.rows.get(key.session as usize)?.labels
    }

    /// **`key`'s shape** ([`OrderIdShape`]): what [`parse_order_client_id`] reads its text as. A key of ours is answered
    /// from its session row and its numbers, no text: a v2 row's labels when it carries an intent, else a v1 reading
    /// when its pieces pass THE v1 rule (`super::format::reads_v1`). A FOREIGN key is its sender's text, the one form it
    /// has, so that text is read.
    pub fn shape_of(&self, key: OrderIdKey) -> Option<OrderIdShape> {
        if !key.is_ours() {
            return OrderIdShape::of_text(self.render(key).as_str());
        }
        let shape = {
            let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
            let row = t.rows.get(key.session as usize)?;
            match row.labels {
                Some(labels) if key.suffix.intent != 0 => Some(OrderIdShape::V2(labels)),
                _ => {
                    let suffix = key.suffix.write();
                    let parts = OrderIdKeyParts {
                        prefix: &row.prefix,
                        form: row.form,
                        value: key.number,
                        suffix: suffix.as_str(),
                    };
                    parts
                        .with_pieces(|pieces| reads_v1(&pieces))
                        .unwrap_or(false)
                        .then_some(OrderIdShape::V1)
                }
            }
        };
        debug_assert_eq!(
            shape,
            OrderIdShape::of_text(self.render(key).as_str()),
            "a key's shape is its text's"
        );
        shape
    }

    /// **Whether session `space` minted `key` before its sequence reached `sequence`**: `super::order_client_id_minted_by`
    /// of the key's text, read with no text (one read of the table for the key's row, then numbers only). A v1 session:
    /// the key sits in that session's row, its number below `sequence`. A v2 one: a v2 row under the session's tag rule,
    /// and `(U - base) mod 36^width < sequence`, which tells two v2 sessions of one tag apart (they share their rows).
    pub fn minted_by(&self, key: OrderIdKey, space: OrderIdSpace, sequence: u64) -> bool {
        match self.owner_of(key) {
            (RowOwner::V1(session), _) => {
                session == space && key.suffix == OrderIdSuffix::NONE && key.number < sequence
            }
            (RowOwner::V2 { tag, .. }, width) => {
                let span = 36u64.pow(u32::from(width));
                space.v2
                    && key.suffix.intent != 0
                    && key.number < span
                    && space.admits_tag(tag, width)
                    && (key.number + span - space.base % span) % span < sequence
            }
            (RowOwner::Other, _) => false,
        }
    }

    /// **Whether `key` is of the id space session `space` mints in, past or future**:
    /// `super::order_client_id_in_session_space` of the key's text, read with no text. A v1 session: the key sits in
    /// that session's row. A v2 one: a v2 row of the core's own sources (`S`, `E`) under the session's tag rule, any `U`.
    pub fn in_space(&self, key: OrderIdKey, space: OrderIdSpace) -> bool {
        match self.owner_of(key) {
            (RowOwner::V1(session), _) => session == space && key.suffix == OrderIdSuffix::NONE,
            (RowOwner::V2 { tag, src }, width) => {
                space.v2
                    && key.suffix.intent != 0
                    && key.number < 36u64.pow(u32::from(width))
                    && matches!(src, OrderClientIdSource::Strategy | OrderClientIdSource::Engine)
                    && space.admits_tag(tag, width)
            }
            (RowOwner::Other, _) => false,
        }
    }

    /// The owner of `key`'s session row and its form; [`RowOwner::Other`] for a foreign key or a row past the table.
    fn owner_of(&self, key: OrderIdKey) -> (RowOwner, u8) {
        if !key.is_ours() {
            return (RowOwner::Other, 0);
        }
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        t.rows.get(key.session as usize).map_or((RowOwner::Other, 0), |row| (row.owner, row.form))
    }

    /// Foreign id `number`'s text, `None` past the ones it numbered: what a trade lease's writer declares.
    pub fn foreign_of(&self, number: u64) -> Option<OrderClientId> {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        usize::try_from(number).ok().and_then(|at| t.foreign.get(at)).cloned()
    }

    /// How many session rows it holds, the foreign row included.
    pub fn rows(&self) -> usize {
        self.tables.read().unwrap_or_else(PoisonError::into_inner).rows.len()
    }

    /// How many foreign ids it numbered, the empty id ([`OrderIdKey::EMPTY`]) included.
    pub fn foreign_ids(&self) -> usize {
        self.tables.read().unwrap_or_else(PoisonError::into_inner).foreign.len()
    }
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;
