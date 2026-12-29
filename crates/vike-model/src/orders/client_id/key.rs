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
//! process's `OrderSessions` table (the prefix and the number's form, written once, of any length: an arm of a v2
//! session is ours), the number, and the suffix as three small numbers ([`super::OrderIdSuffix`]). Every other id (a
//! venue's, an operator's own, a legacy one) is FOREIGN: it gets a number of the table's foreign row once, where it
//! comes in, and its text stays in the table. The one parse (`OrderSessions::parse`) and the one render
//! (`OrderSessions::render`) go through the table, so a key is one-to-one with its text under one table: two keys
//! are equal exactly when their texts are, and a foreign key is never equal to one of ours. The EMPTY id is foreign
//! number 0 in every table ([`OrderIdKey::EMPTY`], reserved by `OrderSessions::new`), so it is one fixed key. A
//! session row's number is the PROCESS's: it is never written (the journal writes the parts, a snapshot the text) and
//! nothing outside the process may sort or hash by it. The one exception is the trade lease, which sends the sender's
//! numbers after declaring their rows and the reader translates them into its own table before anything reads them
//! (the N5″ amendment): its frames are written and read inside [`with_order_lease`].
//!
//! **A key's serde is its TEXT, through the table a scope names** ([`with_order_table`]): what a snapshot, a JSON
//! journal or a test writes is the bytes the text wrote. Outside a scope it is an error, never a number, so a key
//! cannot reach a disk by accident; the empty id alone is `""` in every table, so it needs none. A log line renders it only when it is printed (`OrderSessions::display`).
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
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use super::format::{MAX_GENERATION, OrderIdSuffix, decode_v2_session, read_base36};
use super::origin::{
    MAX_ORIGIN_LEN, ORIGIN_MARK, ORIGIN_MARK_V2, SESSION_HEX_LEN, origin_of_order_client_id,
};
use super::{
    FULL_U_WIDTH, OrderClientId, OrderClientIdAccountCode, OrderClientIdIntent,
    OrderClientIdLegRole, OrderClientIdReading, OrderClientIdSource, OrderClientIdStem,
    OrderClientIdStrategyCode, U_WIDTHS, parse_order_client_id, write_base36, write_decimal,
};
use crate::events::PositionSide;
use crate::lease_names::{LeaseName, LeaseState};
use crate::{OrderVenueId, Venue};
use vike_marketdata::Symbol;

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
    /// session. Its prefix is 9 to 18 bytes: a session row of `OrderSessions` like any other.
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
        // the prefix and the suffix are text already: only the number's bytes are read as text
        self.with_pieces(|[_, digits, _]| {
            let mut id = OrderClientId::new(self.prefix);
            id.push_str(std::str::from_utf8(digits).ok()?);
            id.push_str(self.suffix);
            Some(id)
        })
        .flatten()
    }

    /// `f` of the id's bytes in its three pieces, `prefix`, the number in its form and `suffix`, with no text built:
    /// THE writing of the number ([`Self::render`] joins the pieces, `OrderSessions::shape_of` judges them). `None`
    /// for a form past base36's widest, or a value its width cannot hold.
    pub fn with_pieces<R>(&self, f: impl FnOnce([&[u8]; 3]) -> R) -> Option<R> {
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
/// numbers (`OrderSessions::minted_by`, `OrderSessions::in_space`). Never written: a session's text is what a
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
    pub fn write_session(self, out: &mut String) {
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
    pub fn v2(self) -> Option<(u64, usize)> {
        self.v2.then_some((self.base, usize::from(self.tag_len)))
    }

    /// The tag rule of `super::order_client_id_minted_by` for a v2 id tagged `tag` (packed, 0 untagged) whose `U` is
    /// `width` wide: the session's tag, or none at a width of 10 or more.
    pub fn admits_tag(self, tag: u32, width: u8) -> bool {
        if tag == 0 { width >= U_WIDTHS[2] } else { tag == self.tag }
    }

    /// Its instance tag, packed ([`pack_tag`]); 0 untagged.
    pub fn tag(self) -> u32 {
        self.tag
    }
}

/// An instance tag's bytes (at most [`MAX_ORIGIN_LEN`], none of them 0) as one number, one-to-one: 0 is no tag.
pub fn pack_tag(tag: &[u8]) -> u32 {
    let mut packed = [0u8; MAX_ORIGIN_LEN];
    packed[..tag.len()].copy_from_slice(tag);
    u32::from_be_bytes(packed)
}

/// The session row of every foreign id (`OrderSessions`): its number is the id's place among the foreign ids.
pub const FOREIGN_SESSION: u32 = 0;

/// An order client id as a key (the module doc): its session row, its number and its suffix. Equal exactly when the
/// texts are, under one `OrderSessions`. `Ord` orders a small sorted list (a binary search), and compares the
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
/// has that conversion, and the crate stops compiling. Every other way to read an id's text is a named door of the
/// session table, which no crate of vike-core's closure links (`vike-order-sessions`; decision 0317's amendment of
/// 2026-12-28).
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
    /// The empty id's key (an order nobody named yet): foreign number 0, which every `OrderSessions` holds for `""`.
    pub const EMPTY: OrderIdKey =
        OrderIdKey { number: 0, session: FOREIGN_SESSION, suffix: OrderIdSuffix::NONE };

    /// Whether it is [`Self::EMPTY`].
    pub fn is_empty(&self) -> bool {
        *self == OrderIdKey::EMPTY
    }

    /// The key of number `number` of session row `session`, with `suffix`: a mint's, or a table's.
    pub fn of(session: u32, number: u64, suffix: OrderIdSuffix) -> OrderIdKey {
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

    /// **Whether it is a bracket's stem** ([`OrderSessionsRead::key_of_stem`]): one of ours with no suffix, in a
    /// session row whose number is a v2 id's `U` (a base36 form). Every whole v2 id has an intent; a stem has none.
    ///
    /// How often: once per bracket that names a stem (the core's `lower_bracket`, the door's reuse refusal).
    pub fn is_stem<S: OrderSessionsRender + ?Sized>(&self, sessions: &S) -> bool {
        self.is_ours()
            && self.suffix == OrderIdSuffix::NONE
            && sessions.row_of(self.session).is_some_and(|(_, form)| form != 0)
    }

    /// **The key of a leg of the stem it is** ([`Self::is_stem`]): its row and `U` under the leg's labels, no text
    /// rendered or parsed (`OrderClientIdStem::leg_key`'s key, from a stem's key).
    ///
    /// How often: once per leg of a bracket that names a stem, and per probe of its legs (each role under each intent).
    pub fn stem_leg(
        self,
        (intent, role): (OrderClientIdIntent, OrderClientIdLegRole),
    ) -> OrderIdKey {
        debug_assert_eq!(self.suffix, OrderIdSuffix::NONE, "a stem's key has no suffix");
        OrderIdKey { suffix: OrderIdSuffix::of_labels(intent, Some(role), 0), ..self }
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
    fn write(&mut self, key: OrderIdKey, sessions: &dyn OrderSessionsRender) -> Result<(), String>;
    /// The peer's `key` as this process's: `Err` for a number the peer never declared.
    fn read(&mut self, key: OrderIdKey) -> Result<OrderIdKey, String>;
}

/// What a key's serde goes through on a thread.
enum Scope {
    /// Its text written through the table's render face, and never read ([`with_order_table_render`]).
    Render(Arc<dyn OrderSessionsRender>),
    /// Its text, written and read through the table ([`with_order_table`]).
    Text(Arc<dyn OrderSessionsRead>),
    /// Its sender's numbers, through the table and the lease's hook ([`with_order_lease`],
    /// [`with_order_lease_naming`]).
    Lease(Arc<dyn OrderSessionsRead>, Hook),
    /// Its text read and dropped, the empty key in its place, and never written ([`with_order_keys_skipped`]).
    Skipped,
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
    /// The table a key is rendered by: `None` in a skipping scope, which renders none.
    fn table(&self) -> Option<&dyn OrderSessionsRender> {
        match self {
            Scope::Render(table) => Some(&**table),
            Scope::Text(table) | Scope::Lease(table, _) => Some((**table).as_face()),
            Scope::Skipped => None,
        }
    }

    /// The table a text is read into: `None` in a render scope, which reads none.
    fn reader(&self) -> Option<&Arc<dyn OrderSessionsRead>> {
        match self {
            Scope::Render(_) | Scope::Skipped => None,
            Scope::Text(table) | Scope::Lease(table, _) => Some(table),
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
/// ([`OrderSessionsRender::render`]) and deserializes from one ([`OrderSessionsRead::parse`]) through `sessions`. The
/// table before is back after, a panic included, so scopes nest. A host's: only a reader holds the read face.
pub fn with_order_table<S: OrderSessionsRead + ?Sized, R>(
    sessions: &Arc<S>,
    f: impl FnOnce() -> R,
) -> R {
    within(Scope::Text(Arc::clone(sessions).into_reader()), f)
}

/// **[`with_order_table`] through the table's render face alone** (decision 0317's amendment of 2026-12-28): a key
/// serializes as its text, and a key's text deserializes into nothing (an error), so a writer inside vike-core's
/// closure (the journal's, a snapshot's) needs no read face.
pub fn with_order_table_render<S: OrderSessionsRender + ?Sized, R>(
    sessions: &Arc<S>,
    f: impl FnOnce() -> R,
) -> R {
    within(Scope::Render(Arc::clone(sessions).into_face()), f)
}

/// **`f` reading keys into nothing** (decision 0317's amendment of 2026-12-28): until it returns, a key's text
/// deserializes as [`OrderIdKey::EMPTY`], read and dropped, and a key serializes into nothing (an error). What a walk
/// that keeps no record (the journal's resume scan, its prune and repair scans: sequences and times alone) reads a
/// named frame under, with no table: it accepts every frame a fresh table's read accepts, since a text always parses.
pub fn with_order_keys_skipped<R>(f: impl FnOnce() -> R) -> R {
    within(Scope::Skipped, f)
}

/// **`f` as a lease's frame** (the module doc): until it returns, a key serializes as its numbers in `sessions`, noted
/// by `lease` first ([`OrderKeyLease::write`]), and deserializes from its sender's numbers into `sessions` through
/// `lease` ([`OrderKeyLease::read`]); a paper trade id crosses as its key's numbers and its count. Everything else that
/// reads the table in scope (a text of the paper shape read) reads `sessions`. Every name stays its word. The scope
/// before is back after, a panic included.
pub fn with_order_lease<S: OrderSessionsRead + ?Sized, R>(
    sessions: &Arc<S>,
    lease: Arc<Mutex<dyn OrderKeyLease>>,
    f: impl FnOnce() -> R,
) -> R {
    within(Scope::Lease(Arc::clone(sessions).into_reader(), Hook::Shared(lease)), f)
}

/// **`f` as a trade lease's frame, which NUMBERS NAMES too** (`crate::lease_names`'s module doc; the lease's halves,
/// `vike_gatewayhub_client`'s `proto::order_keys`): [`with_order_lease`]'s keys, noted and read through `state` (the
/// connection's writer or reader, [`LeaseState`]), and a venue, an order's kind and lifetime, a fill's sides, an event's
/// kind and every enum of our vocabulary as their codes, a symbol, an account, an account label and an asset as the
/// connection's numbers. `state` is moved into the thread's scope for `f` and back after, a panic included, so a key or
/// a name is noted with no lock. `None` there (a state its writer never had) writes the frame unnumbered, under the
/// table alone, which the peer refuses as undecodable.
pub fn with_order_lease_naming<S: OrderSessionsRead + ?Sized, R>(
    sessions: &Arc<S>,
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
        return within(Scope::Text(Arc::clone(sessions).into_reader()), f);
    };
    let scope = Scope::Lease(Arc::clone(sessions).into_reader(), Hook::Owned(owned));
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

/// `f` of the table in scope on this thread ([`with_order_table`], [`with_order_table_render`], [`with_order_lease`]),
/// `None` outside every scope: what a type that holds a key renders its text through where no table is passed
/// (`crate::events::TradeId`'s serde).
pub(crate) fn in_scope<R>(f: impl FnOnce(Option<&dyn OrderSessionsRender>) -> R) -> R {
    ORDER_TABLE.with(|t| f(t.borrow().as_ref().and_then(Scope::table)))
}

/// [`in_scope`]'s reading twin: `f` of the table a text in scope is read into, `None` outside every scope and in a
/// render scope ([`with_order_table_render`]): what a type that holds a key reads its text through
/// (`crate::events::TradeId`'s paper form).
pub(crate) fn in_read_scope<R>(f: impl FnOnce(Option<&dyn OrderSessionsRead>) -> R) -> R {
    ORDER_TABLE.with(|t| f(t.borrow().as_ref().and_then(Scope::reader).map(|table| &**table)))
}

/// The table [`with_order_table`] put in scope on this thread, `None` outside every reading scope: what a reader that
/// parses keys out of a file (the journal's walk) parses into when its caller holds the table the keys must mean
/// something under.
pub fn order_table_in_scope() -> Option<Arc<dyn OrderSessionsRead>> {
    ORDER_TABLE.with(|t| t.borrow().as_ref().and_then(Scope::reader).map(Arc::clone))
}

/// [`OrderKeyLease::write`] of `key` by the lease in scope, `None` outside a lease scope. The empty id is noted by none.
fn lease_note(key: OrderIdKey) -> Option<Result<(), String>> {
    ORDER_TABLE.with(|t| match t.borrow_mut().as_mut()? {
        Scope::Lease(_, _) if key.is_empty() => Some(Ok(())),
        Scope::Lease(table, Hook::Shared(lease)) => Some(
            lease.lock().unwrap_or_else(PoisonError::into_inner).write(key, (**table).as_face()),
        ),
        Scope::Lease(table, Hook::Owned(LeaseState::Out(out))) => {
            Some(out.keys.write(key, (**table).as_face()))
        }
        Scope::Lease(table, Hook::Owned(LeaseState::In(read))) => {
            Some(read.keys.write(key, (**table).as_face()))
        }
        Scope::Render(_) | Scope::Text(_) | Scope::Skipped => None,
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
        let text = ORDER_TABLE
            .with(|t| t.borrow().as_ref().and_then(Scope::table).map(|t| t.render(*self)));
        let Some(text) = text else {
            // not-a-refusal: a program serialized a key with no table in scope (a bug), no person's input
            return Err(serde::ser::Error::custom(
                "an order key serialized outside its table's scope",
            ));
        };
        text.serialize(s)
    }
}

/// A text, parsed by the table in scope ([`with_order_table`]). An error outside a reading scope (a render scope reads
/// none, [`with_order_table_render`]), but for `""` ([`OrderIdKey::EMPTY`]). In a lease scope, its sender's numbers
/// ([`lease_read`]).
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
        let key = ORDER_TABLE.with(|t| match t.borrow().as_ref() {
            Some(Scope::Skipped) => Some(OrderIdKey::EMPTY),
            scope => scope.and_then(Scope::reader).map(|table| table.parse(text.as_str())),
        });
        let Some(key) = key else {
            // not-a-refusal: a program read a key with no reading table in scope (a bug), no person's input
            return Err(serde::de::Error::custom(
                "an order key deserialized outside a reading table's scope",
            ));
        };
        Ok(key)
    }
}

/// A key's text for a log line ([`OrderSessionsRender::display`]): rendered through its table only when it is
/// printed, so a line whose level is off renders nothing.
pub struct OrderIdKeyDisplay<'a> {
    sessions: &'a dyn OrderSessionsRender,
    key: OrderIdKey,
}

impl fmt::Display for OrderIdKeyDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.sessions.render(self.key).as_str(), f)
    }
}

/// **The labels every v2 id of one session row carries** (the prefix states them: `[<tag>W]<src><strat>[<acct>]`):
/// what [`super::parse_order_client_id`] reads out of such an id, kept on its row so a key's are read without its text
/// ([`OrderSessionsRender::row_labels`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderIdRowLabels {
    pub src: OrderClientIdSource,
    pub strat: OrderClientIdStrategyCode,
    /// `None` in the Binance compact shape, which carries no account.
    pub account: Option<OrderClientIdAccountCode>,
}

/// **What [`super::parse_order_client_id`] reads an id as, without its borrowed text**: a v2 id's labels, or a v1 one (any
/// text of the v1 alphabet reads so). What [`OrderSessionsRender::shape_of`] answers of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderIdShape {
    /// [`super::OrderClientIdReading::V1`].
    V1,
    /// [`super::OrderClientIdReading::V2`]: its labels.
    V2(OrderIdRowLabels),
}

impl OrderIdShape {
    /// `text`'s shape: [`parse_order_client_id`] of it. Only a FOREIGN id's text is read so
    /// ([`OrderSessionsRender::shape_of`]).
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

/// **A venue order we never sent, by its TYPED parts** (decision 0317, the fence's P6): what a reconcile pass keys the
/// events it synthesizes for such an order by ([`OrderSessionsRender::key_of_external`]). The table renders its text
/// ([`fmt::Display`], `EXT-<venue>-…`, a reserved namespace no id of our generator has the shape of) and numbers it
/// FOREIGN once, so one venue order is one key on every pass under one table; the core builds and parses no text. The
/// venue's own id is its wire text, an edge, kept as the venue wrote it.
#[derive(Debug, Clone, Copy)]
pub enum OrderIdExternal<'a> {
    /// A venue order no id of ours names (a report row with no order client id): `EXT-<venue>-<venue order id>`.
    VenueOrder { venue: Venue, venue_order_id: &'a OrderVenueId },
    /// Leg `leg` of the fills a venue position report synthesizes at `ts`: `EXT-<venue>-POS-<symbol>-<ts>-<leg>`.
    PositionLeg { venue: Venue, symbol: Symbol, ts: i64, leg: usize },
    /// An operator confirm's drop of a local position the venue never reported, at `ts`:
    /// `EXT-<venue>-DROP-<symbol>-<position side>-<ts>`.
    PositionDrop { venue: Venue, symbol: Symbol, position_side: PositionSide, ts: i64 },
}

impl fmt::Display for OrderIdExternal<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            OrderIdExternal::VenueOrder { venue, venue_order_id } => {
                write!(f, "EXT-{}-{venue_order_id}", venue.word())
            }
            OrderIdExternal::PositionLeg { venue, symbol, ts, leg } => {
                write!(f, "EXT-{}-POS-{}-{ts}-{leg}", venue.word(), symbol.as_str())
            }
            OrderIdExternal::PositionDrop { venue, symbol, position_side, ts } => {
                write!(f, "EXT-{}-DROP-{}-{position_side}-{ts}", venue.word(), symbol.as_str())
            }
        }
    }
}

/// **The session table's RENDER face** (decision 0317's amendment of 2026-12-28): what vike-core, vike-execution and
/// vike-journal hold of the process's one table (`vike_order_sessions::OrderSessions`, its only implementation, which
/// no crate of vike-core's normal closure links). Its methods take a KEY, NUMBERS or a venue order's TYPED parts
/// ([`OrderIdExternal`]) and give text, numbers or a verdict: none reads an order id's text into a key (the fence's P9,
/// decision 0317's amendment of 2026-12-29). A holder on a hot path names it as a type parameter
/// (`vike_execution::ExecutionClient::Sessions`), so a call is a direct one; a cold one holds
/// `Arc<dyn OrderSessionsRender>`.
pub trait OrderSessionsRender: Send + Sync + fmt::Debug + 'static {
    /// Itself as the trait object: what a holder of a type parameter lends a cold callee or a display.
    fn as_face(&self) -> &dyn OrderSessionsRender;

    /// [`Self::as_face`] of a shared table: what a cold holder (a snapshot, the journal's writer) keeps.
    fn into_face(self: Arc<Self>) -> Arc<dyn OrderSessionsRender>;

    /// The shared table as itself: what a HOST opens the face a core handed it by, back into the table's own type
    /// (`vike_order_sessions::OrderSessions::of_face`), and what vike-core's assembly takes the table a host lent
    /// (`CoreConfig::order_sessions`) back into its engines' type by. Neither names a read face: vike-core cannot name
    /// the one type that has it. Once per core, and once per host that reads text into the core's table.
    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync>;

    /// **The row of the arm ids of the session `space`** (`<session>a` in canonical decimal, a core's `mint_arm_id`),
    /// by the session's NUMBERS: its prefix rendered from them ([`OrderIdSpace::write_session`]), never read, and
    /// added once. The row a parse splits an arm id's text into: no session's and no v2 id's (no labels).
    fn arm_row(&self, space: OrderIdSpace) -> u32;

    /// **The row of the refusal ids of the session `space`** (`<session>r` in canonical decimal, a core's
    /// `mint_refusal_id`): [`Self::arm_row`]'s twin under the refusal's letter.
    fn refusal_row(&self, space: OrderIdSpace) -> u32;

    /// **The row of a v1 session's own ids** (`<session><n>`, the session `space` rendered from its numbers), added
    /// once: the row a parse splits a v1 id of that session into.
    fn session_row(&self, space: OrderIdSpace) -> u32;

    /// **The row of the v2 ids a plan mints under the session `space`**, from the labels it writes before `U`
    /// (`labels`, `<tag>W` first when the shape keeps it, `tagged`) and `U`'s `width`: the prefix rendered from those,
    /// never read, and added once. The row a parse splits such an id into.
    fn mint_row(
        &self,
        space: OrderIdSpace,
        tagged: bool,
        labels: OrderIdRowLabels,
        width: u8,
    ) -> u32;

    /// **The FOREIGN key of the venue order `id`** ([`OrderIdExternal`]), its text rendered from the parts and numbered
    /// once, so one venue order is one key on every pass under one table: what the events a reconcile pass synthesizes
    /// for an order we never sent carry. No id of our generator has that shape. Its text's key, as a parse of it gives.
    ///
    /// How often: once per event a reconcile pass synthesizes for such an order (cold), and once per operator confirm
    /// that drops a local position.
    fn key_of_external(&self, id: OrderIdExternal<'_>) -> OrderIdKey;

    /// [`Self::key_of_external`] of `id` if the table already numbered it, adding nothing: which order a coid-less venue
    /// row names, for a pass that only asks (a venue order no fill of ours names is added to no table).
    ///
    /// How often: once per coid-less venue fill row of a held missed fill's trade, per delivered reconcile pass (cold).
    fn lookup_external(&self, id: OrderIdExternal<'_>) -> Option<OrderIdKey>;

    /// Whether `key`'s own text ([`Self::render`]) reads back into `key` under this table, not counted as a parse: a
    /// mint's debug check that its key is its text's, beside the caller's `render(key) == id`. No caller's text goes
    /// in.
    fn key_reads_back(&self, key: OrderIdKey) -> bool;

    /// **THE render**: the text `key` was parsed from or minted as. Empty for a key this table did not give.
    fn render(&self, key: OrderIdKey) -> OrderClientId;

    /// `f` of `key`'s parts, `None` for a foreign key, through a trait object: [`Self::with_parts`]'s body, and what a
    /// holder of the trait object calls (the journal's writer).
    fn with_parts_lent(&self, key: OrderIdKey, f: &mut dyn FnMut(Option<OrderIdKeyParts<'_>>));

    /// `f` of `key`'s parts (the journal's writer), `None` for a foreign key.
    fn with_parts<R>(&self, key: OrderIdKey, f: impl FnOnce(Option<OrderIdKeyParts<'_>>) -> R) -> R
    where
        Self: Sized,
    {
        let mut f = Some(f);
        let mut out = None;
        self.with_parts_lent(key, &mut |parts| out = f.take().map(|f| f(parts)));
        out.expect("with_parts_lent calls its closure once")
    }

    /// `key`'s text for a log line: rendered only when it is printed ([`OrderIdKeyDisplay`]).
    fn display(&self, key: OrderIdKey) -> OrderIdKeyDisplay<'_> {
        OrderIdKeyDisplay { sessions: self.as_face(), key }
    }

    /// Session row `row`'s prefix and form, `None` for the foreign row or one past the table: what a trade lease's
    /// writer declares before the first key of that row (decision 0317's N5″ amendment).
    fn row_of(&self, row: u32) -> Option<(Box<str>, u8)>;

    /// **The labels of a v2 key of ours**, its session row's ([`OrderIdRowLabels`]): what [`super::parse_order_client_id`]
    /// reads out of its text, read with no text. `None` for any other key (a v1 id, an arm, a refusal, a foreign one).
    fn row_labels(&self, key: OrderIdKey) -> Option<OrderIdRowLabels>;

    /// **`key`'s instance tag** (`super::origin::origin_of_order_client_id` of its text), `None` for an untagged id:
    /// what reconcile's cross-machine interlock compares with this instance's own tag, asked by key
    /// (`vike_execution::recon::ReconcileDivergence::is_foreign_instance`).
    fn origin_of(&self, key: OrderIdKey) -> Option<String>;

    /// **`key`'s shape** ([`OrderIdShape`]): what [`super::parse_order_client_id`] reads its text as. A key of ours is answered
    /// from its session row and its numbers, no text; a FOREIGN key is its sender's text, the one form it has.
    fn shape_of(&self, key: OrderIdKey) -> Option<OrderIdShape>;

    /// **Whether session `space` minted `key` before its sequence reached `sequence`**:
    /// `super::order_client_id_minted_by` of the key's text, read with no text.
    fn minted_by(&self, key: OrderIdKey, space: OrderIdSpace, sequence: u64) -> bool;

    /// **Whether `key` is of the id space session `space` mints in, past or future**:
    /// `super::order_client_id_in_session_space` of the key's text, read with no text.
    fn in_space(&self, key: OrderIdKey, space: OrderIdSpace) -> bool;

    /// **The number of a session not of the generator's shape** (`session`, whose [`OrderIdSpace::of`] is `None`: an
    /// older vike.db's past session), added once: what [`Self::minted_by_off_shape`] asks by. Its text is a
    /// session's, never an id's, and adds no row and no foreign id.
    fn session_off_shape(&self, session: &str) -> u32;

    /// **Whether the session numbered `session` ([`Self::session_off_shape`]) minted the FOREIGN key `key`** before its
    /// sequence reached `sequence`: `super::order_client_id_minted_by` of the key's text, its sender's and the one form
    /// such an id has, read inside the table. `false` for a key of ours and for a number the table never gave.
    fn minted_by_off_shape(&self, key: OrderIdKey, session: u32, sequence: u64) -> bool;

    /// Foreign id `number`'s text, `None` past the ones it numbered: what a trade lease's writer declares.
    fn foreign_of(&self, number: u64) -> Option<OrderClientId>;

    /// How many session rows it holds, the foreign row included.
    fn rows(&self) -> usize;

    /// How many foreign ids it numbered, the empty id ([`OrderIdKey::EMPTY`]) included.
    fn foreign_ids(&self) -> usize;
}

/// **A shared table is its table**: a holder of the `Arc` lends it where a face is asked, so a caller passes the
/// `Arc` it holds. A cold path ([`OrderSessionsRender::with_parts`] of an `Arc` goes through the lent closure).
impl<T: OrderSessionsRender + ?Sized> OrderSessionsRender for Arc<T> {
    fn as_face(&self) -> &dyn OrderSessionsRender {
        (**self).as_face()
    }
    fn into_face(self: Arc<Self>) -> Arc<dyn OrderSessionsRender> {
        Arc::clone(&*self).into_face()
    }
    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        Arc::clone(&*self).into_any()
    }
    fn arm_row(&self, space: OrderIdSpace) -> u32 {
        (**self).arm_row(space)
    }
    fn refusal_row(&self, space: OrderIdSpace) -> u32 {
        (**self).refusal_row(space)
    }
    fn session_row(&self, space: OrderIdSpace) -> u32 {
        (**self).session_row(space)
    }
    fn mint_row(
        &self,
        space: OrderIdSpace,
        tagged: bool,
        labels: OrderIdRowLabels,
        width: u8,
    ) -> u32 {
        (**self).mint_row(space, tagged, labels, width)
    }
    fn key_of_external(&self, id: OrderIdExternal<'_>) -> OrderIdKey {
        (**self).key_of_external(id)
    }
    fn lookup_external(&self, id: OrderIdExternal<'_>) -> Option<OrderIdKey> {
        (**self).lookup_external(id)
    }
    fn key_reads_back(&self, key: OrderIdKey) -> bool {
        (**self).key_reads_back(key)
    }
    fn render(&self, key: OrderIdKey) -> OrderClientId {
        (**self).render(key)
    }
    fn with_parts_lent(&self, key: OrderIdKey, f: &mut dyn FnMut(Option<OrderIdKeyParts<'_>>)) {
        (**self).with_parts_lent(key, f);
    }
    fn row_of(&self, row: u32) -> Option<(Box<str>, u8)> {
        (**self).row_of(row)
    }
    fn row_labels(&self, key: OrderIdKey) -> Option<OrderIdRowLabels> {
        (**self).row_labels(key)
    }
    fn origin_of(&self, key: OrderIdKey) -> Option<String> {
        (**self).origin_of(key)
    }
    fn shape_of(&self, key: OrderIdKey) -> Option<OrderIdShape> {
        (**self).shape_of(key)
    }
    fn minted_by(&self, key: OrderIdKey, space: OrderIdSpace, sequence: u64) -> bool {
        (**self).minted_by(key, space, sequence)
    }
    fn in_space(&self, key: OrderIdKey, space: OrderIdSpace) -> bool {
        (**self).in_space(key, space)
    }
    fn session_off_shape(&self, session: &str) -> u32 {
        (**self).session_off_shape(session)
    }
    fn minted_by_off_shape(&self, key: OrderIdKey, session: u32, sequence: u64) -> bool {
        (**self).minted_by_off_shape(key, session, sequence)
    }
    fn foreign_of(&self, number: u64) -> Option<OrderClientId> {
        (**self).foreign_of(number)
    }
    fn rows(&self) -> usize {
        (**self).rows()
    }
    fn foreign_ids(&self) -> usize {
        (**self).foreign_ids()
    }
}

/// **The session table's READ face**: a text in, its key out (decision 0317's amendment of 2026-12-28). Implemented
/// only by `vike_order_sessions::OrderSessions`, which no crate of vike-core's closure links, and held by a HOST and
/// the readers of text it calls (the journal's walk, through `vike_journal::OrderSessionsJournal`, and a scope of
/// [`with_order_table`]). vike-core holds none and is bounded by it nowhere (the fence's P9, decision 0317's amendment
/// of 2026-12-29): a host opens the render face the core hands it (`vike_order_sessions::OrderSessions::of_face`).
pub trait OrderSessionsRead: OrderSessionsRender {
    /// Itself as the trait object.
    fn as_reader(&self) -> &dyn OrderSessionsRead;

    /// [`Self::as_reader`] of a shared table: what a reading scope keeps.
    fn into_reader(self: Arc<Self>) -> Arc<dyn OrderSessionsRead>;

    /// The row of `prefix` in `form`, added once (its labels and owner read off the prefix as it is added).
    fn row(&self, prefix: &str, form: u8) -> u32;

    /// **THE parse**: `text`'s key, one of ours when the split reads it and its suffix is one a mint writes
    /// ([`OrderIdSuffix::read`]), a foreign one otherwise. A debug build counts it on its thread
    /// (`vike_order_sessions::parses_on_this_thread`).
    fn parse(&self, text: &str) -> OrderIdKey;

    /// **THE parse without its insert**: `text`'s key when the table already holds what it names (its session row, or
    /// the foreign id), the key [`Self::parse`] would give; `None` when parsing it would ADD a row or a foreign id.
    fn lookup(&self, text: &str) -> Option<OrderIdKey>;

    /// The key of `parts` (a journal's): `None` when their suffix is not one a mint writes (the text is then a
    /// foreign id).
    fn key_of_parts(&self, parts: OrderIdKeyParts<'_>) -> Option<OrderIdKey>;

    /// **The key of a bracket's stem a SENDER named** (`text`, a v2 id through its `U`: [`OrderClientIdStem::given`]),
    /// TYPED: one of ours, the row of its text before `U` in `U`'s width, `U` its number and no suffix
    /// ([`OrderIdKey::is_stem`]), so its legs are keyed off it with no text ([`OrderIdKey::stem_leg`]) and the journal
    /// writes its numbers. A text that is no v2 stem is [`Self::parse`]d: a foreign key, which no core takes as a stem.
    /// Where a stem's text enters: the tradehub's door, the order-entry planner, and a reader of a record that wrote
    /// the stem as its text (journal format 50 and before).
    fn key_of_stem(&self, text: &str) -> OrderIdKey {
        match OrderClientIdStem::given(text).as_ref().and_then(OrderClientIdStem::row_parts) {
            Some((prefix, width, u)) => {
                OrderIdKey::of(self.row(prefix, width), u, OrderIdSuffix::NONE)
            }
            None => self.parse(text),
        }
    }
}

/// **A new session table, by its type**: what a holder generic over the table (`vike_execution`'s `OrderRegistry`, a
/// boot restore) makes when it is handed none, so it never names the table's crate. Implemented only by
/// `vike_order_sessions::OrderSessions`: a fresh table, and under that crate's `test-support` the process's test table,
/// so a test's `key("c1")` and the keys an engine it builds reads are one table's.
pub trait OrderSessionsNew: OrderSessionsRender + Sized {
    /// The table a new holder starts under.
    fn new_order_sessions() -> Arc<Self>;
}

/// [`OrderSessionsRead`] of a shared table: its table's, as the render face's.
impl<T: OrderSessionsRead + ?Sized> OrderSessionsRead for Arc<T> {
    fn as_reader(&self) -> &dyn OrderSessionsRead {
        (**self).as_reader()
    }
    fn into_reader(self: Arc<Self>) -> Arc<dyn OrderSessionsRead> {
        Arc::clone(&*self).into_reader()
    }
    fn row(&self, prefix: &str, form: u8) -> u32 {
        (**self).row(prefix, form)
    }
    fn parse(&self, text: &str) -> OrderIdKey {
        (**self).parse(text)
    }
    fn lookup(&self, text: &str) -> Option<OrderIdKey> {
        (**self).lookup(text)
    }
    fn key_of_parts(&self, parts: OrderIdKeyParts<'_>) -> Option<OrderIdKey> {
        (**self).key_of_parts(parts)
    }
}
