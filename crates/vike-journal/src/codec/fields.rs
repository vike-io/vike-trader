//! The typed journal's FIELD codecs (journal format 39, decision 0316): one marker type per encoding of the spec's
//! table, each a [`Put`] (with the field's empty test) and a [`Get`] (with the value an absent position reads as)
//! for every in-memory type it carries, and [`JournalCodec`], a type's own codec (a row for a struct, a code for an
//! enum), which the marker [`Ty`] puts.
//!
//! | marker | bytes | empty (absent) |
//! |---|---|---|
//! | [`U`] / [`I`] | unsigned / zigzag varint | 0 |
//! | [`F`] | `f64` bits, 8 bytes | +0.0 (`-0.0` and NaN are written) |
//! | [`B`] | none: the presence bit is the value | `false` |
//! | [`H8`] | 8 bytes | 0 |
//! | [`Txt`] | `len:u` + UTF-8, verbatim (user text, and a venue's own ids) | `""` |
//! | [`Blob`] | `len:u` + self-describing msgpack (a law's state, a strategy's parameters) | null |
//! | [`V`] | venue code (`vike_model::Venue::code`); `0` then an [`N`] word for a word off the roster | `""` |
//! | [`S`] [`X`] [`A`] [`M`] [`N`] | a dictionary id of kind Symbol, Asset, AccountLabel, Mount, Name | the null word |
//! | [`R`] | an account: [`V`] then [`A`]; `0` then one [`N`] holding a route word that does not re-render | `""` |
//! | [`O`] | an order client id, or its key in the same bytes ([`super::order_client_id`]) | `""` (the empty key) |
//! | [`T`] | a trade id: `0` a paper id as its order and count, `1` the venue's bytes | never |
//! | [`Hex16`] [`Hex32`] | `0` and 16 / 32 raw bytes for canonical lowercase hex, `1` and [`Txt`] otherwise | `""` |
//! | [`C4`] [`C2`] | 4 / 2 ASCII bytes (the order client id's strategy and account codes) | never |
//! | [`Opt`] | the inner codec; the position's bit is the `Some` | `None` |
//! | [`List`] [`Map`] | `count:u` then the elements | empty |
//! | [`Pair`] [`Tup3`] [`Tup4`] | the elements in order, no header | never |
//!
//! A WORD becomes a number only when the number renders back to the SAME bytes: a venue word off the roster, a route
//! word [`vike_model::accounts::account_keys::AccountRef`] would spell differently and a trade id not of the paper
//! shape are written as they are.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use compact_str::CompactString;
use indexmap::IndexMap;
use vike_execution::RoutedOrderRoute;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::events::TradeId;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    Asset, InstrumentKey, MountId, OrderClientId, OrderClientIdOrigin, OrderVenueId, SeriesKey,
    Venue,
};

use super::dictionary::{DictHandle, DictKind, DictTyped};
use super::wire::{CodecError, CodecResult, Dec, DecKeys, Enc};

/// Writes a field of in-memory type `T`.
pub(crate) trait Put<T: ?Sized> {
    /// Whether `v` is the empty value: its position is written ABSENT.
    fn is_empty(v: &T) -> bool;
    fn put(v: &T, w: &mut Enc<'_>) -> CodecResult<()>;
}

/// Reads a field of in-memory type `T`.
pub(crate) trait Get<T> {
    /// The value an absent position reads as; `None` for a type that has no empty value (it must be present).
    fn empty() -> Option<T>;
    fn get(r: &mut Dec<'_>) -> CodecResult<T>;
}

/// A type with a codec of its own: a struct's row or an enum's code and payload.
pub(crate) trait JournalCodec: Sized {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()>;
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self>;
}

macro_rules! marker {
    ($($(#[$meta:meta])* $name:ident),* $(,)?) => {$(
        $(#[$meta])*
        pub(crate) struct $name;
    )*};
}

marker! {
    /// Unsigned varint.
    U,
    /// Zigzag varint.
    I,
    /// `f64`, 8 bytes, bit for bit.
    F,
    /// `bool`: the presence bit.
    B,
    /// `u64`, 8 fixed bytes.
    H8,
    /// Text kept verbatim.
    Txt,
    /// An opaque self-describing value (msgpack).
    Blob,
    /// A venue.
    V,
    /// A dictionary id of kind Symbol.
    S,
    /// A dictionary id of kind Asset.
    X,
    /// A dictionary id of kind AccountLabel.
    A,
    /// A dictionary id of kind Mount.
    M,
    /// A dictionary id of kind Name.
    N,
    /// An account (a route key).
    R,
    /// An order client id.
    O,
    /// A bracket's group stem: an order client id's key, written as [`O`] writes it, and a stem a record wrote as its
    /// text (journal format 50 and before) read back TYPED (`crate::codec::order_client_id::get_stem_key`).
    Stem,
    /// A trade id.
    T,
    /// A 16-byte lowercase-hex id.
    Hex16,
    /// A 32-byte lowercase-hex digest.
    Hex32,
    /// A 4-character code.
    C4,
    /// A 2-character code.
    C2,
    /// The type's own [`JournalCodec`].
    Ty,
    /// Two `f64`s.
    F2,
}

/// `Option<T>` through `C`.
pub(crate) struct Opt<C>(PhantomData<C>);
/// `Option<&T>` through `C` (a borrowed record's optional field).
pub(crate) struct OptRef<C>(PhantomData<C>);
/// `Vec<T>` (or a slice) through `C`.
pub(crate) struct List<C>(PhantomData<C>);
/// `Box<T>` through `C`.
pub(crate) struct Bx<C>(PhantomData<C>);
/// A map (any `(K, V)` iterable collection) as a list of pairs.
pub(crate) struct Map<K, W>(PhantomData<(K, W)>);
/// A pair.
pub(crate) struct Pair<C1, C2>(PhantomData<(C1, C2)>);
/// A triple.
pub(crate) struct Tup3<C1, C2, C3>(PhantomData<(C1, C2, C3)>);
/// A quadruple.
pub(crate) struct Tup4<C1, C2, C3, C4_>(PhantomData<(C1, C2, C3, C4_)>);

// ---- numbers ---------------------------------------------------------------------------------------------------

macro_rules! unsigned {
    ($($t:ty),*) => {$(
        impl Put<$t> for U {
            fn is_empty(v: &$t) -> bool { *v == 0 }
            fn put(v: &$t, w: &mut Enc<'_>) -> CodecResult<()> { w.u(*v as u64); Ok(()) }
        }
        impl Get<$t> for U {
            fn empty() -> Option<$t> { Some(0) }
            fn get(r: &mut Dec<'_>) -> CodecResult<$t> { <$t>::try_from(r.u()?).map_err(|_| CodecError::Overflow) }
        }
    )*};
}
unsigned!(u64, u32, u16, u8, usize);

macro_rules! signed {
    ($($t:ty),*) => {$(
        impl Put<$t> for I {
            fn is_empty(v: &$t) -> bool { *v == 0 }
            fn put(v: &$t, w: &mut Enc<'_>) -> CodecResult<()> { w.i(i64::from(*v)); Ok(()) }
        }
        impl Get<$t> for I {
            fn empty() -> Option<$t> { Some(0) }
            fn get(r: &mut Dec<'_>) -> CodecResult<$t> { <$t>::try_from(r.i()?).map_err(|_| CodecError::Overflow) }
        }
    )*};
}
signed!(i64, i32);

impl Put<vike_model::OrderStrategyId> for U {
    fn is_empty(_: &vike_model::OrderStrategyId) -> bool {
        false
    }
    fn put(v: &vike_model::OrderStrategyId, w: &mut Enc<'_>) -> CodecResult<()> {
        w.u(v.get());
        Ok(())
    }
}
impl Get<vike_model::OrderStrategyId> for U {
    fn empty() -> Option<vike_model::OrderStrategyId> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<vike_model::OrderStrategyId> {
        vike_model::OrderStrategyId::new(r.u()?).ok_or(CodecError::Overflow)
    }
}

impl Put<f64> for F {
    fn is_empty(v: &f64) -> bool {
        v.to_bits() == 0
    }
    fn put(v: &f64, w: &mut Enc<'_>) -> CodecResult<()> {
        w.f(*v);
        Ok(())
    }
}
impl Get<f64> for F {
    fn empty() -> Option<f64> {
        Some(0.0)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<f64> {
        r.f()
    }
}

impl Put<[f64; 2]> for F2 {
    fn is_empty(_: &[f64; 2]) -> bool {
        false
    }
    fn put(v: &[f64; 2], w: &mut Enc<'_>) -> CodecResult<()> {
        w.f(v[0]);
        w.f(v[1]);
        Ok(())
    }
}
impl Get<[f64; 2]> for F2 {
    fn empty() -> Option<[f64; 2]> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<[f64; 2]> {
        Ok([r.f()?, r.f()?])
    }
}

impl Put<bool> for B {
    fn is_empty(v: &bool) -> bool {
        !*v
    }
    fn put(_: &bool, _: &mut Enc<'_>) -> CodecResult<()> {
        Ok(())
    }
}
impl Get<bool> for B {
    fn empty() -> Option<bool> {
        Some(false)
    }
    fn get(_: &mut Dec<'_>) -> CodecResult<bool> {
        Ok(true)
    }
}

impl Put<u64> for H8 {
    fn is_empty(v: &u64) -> bool {
        *v == 0
    }
    fn put(v: &u64, w: &mut Enc<'_>) -> CodecResult<()> {
        w.h8(*v);
        Ok(())
    }
}
impl Get<u64> for H8 {
    fn empty() -> Option<u64> {
        Some(0)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<u64> {
        r.h8()
    }
}

// ---- text ------------------------------------------------------------------------------------------------------

/// `impl Put<str>` plus `Put` and `Get` for every in-memory text type (`String`, `Symbol`, `CompactString`) of a
/// marker whose bytes are `$put(w, &str)` and whose word is `$get(r)`; `@text` leaves `Symbol` to the marker's own.
macro_rules! text_codec {
    ($marker:ident, $put:expr, $get:expr) => {
        text_codec!(@text $marker, $put, $get);
        text_codec!(@ty $marker, Symbol, Symbol::new, $get);
    };
    (@text $marker:ident, $put:expr, $get:expr) => {
        impl Put<str> for $marker {
            fn is_empty(v: &str) -> bool {
                v.is_empty()
            }
            fn put(v: &str, w: &mut Enc<'_>) -> CodecResult<()> {
                ($put)(w, v)
            }
        }
        text_codec!(@ty $marker, String, |s: &str| s.to_owned(), $get);
        text_codec!(@ty $marker, CompactString, CompactString::new, $get);
    };
    (@ty $marker:ident, $t:ty, $from:expr, $get:expr) => {
        impl Put<$t> for $marker {
            fn is_empty(v: &$t) -> bool {
                v.is_empty()
            }
            fn put(v: &$t, w: &mut Enc<'_>) -> CodecResult<()> {
                <$marker as Put<str>>::put(v.as_str(), w)
            }
        }
        impl Get<$t> for $marker {
            fn empty() -> Option<$t> {
                Some(($from)(""))
            }
            fn get(r: &mut Dec<'_>) -> CodecResult<$t> {
                let word: &str = ($get)(r)?;
                Ok(($from)(word))
            }
        }
    };
}

/// A word written as a dictionary id of `kind`.
fn put_word(w: &mut Enc<'_>, kind: DictKind, word: &str) {
    let id = w.dict.id_for(kind, word);
    w.u(u64::from(id));
}

/// A dictionary id of `kind`, read as its word.
fn get_word<'d>(r: &mut Dec<'d>, kind: DictKind) -> CodecResult<&'d str> {
    let id = r.u()?;
    r.dict.word(kind, id)
}

fn put_text(w: &mut Enc<'_>, v: &str) -> CodecResult<()> {
    w.bytes(v.as_bytes());
    Ok(())
}
fn get_text<'d>(r: &mut Dec<'d>) -> CodecResult<&'d str> {
    r.text()
}
fn put_symbol(w: &mut Enc<'_>, v: &str) -> CodecResult<()> {
    put_word(w, DictKind::Symbol, v);
    Ok(())
}
fn get_symbol<'d>(r: &mut Dec<'d>) -> CodecResult<&'d str> {
    get_word(r, DictKind::Symbol)
}
fn put_mount(w: &mut Enc<'_>, v: &str) -> CodecResult<()> {
    put_word(w, DictKind::Mount, v);
    Ok(())
}
fn get_mount<'d>(r: &mut Dec<'d>) -> CodecResult<&'d str> {
    get_word(r, DictKind::Mount)
}
fn put_name(w: &mut Enc<'_>, v: &str) -> CodecResult<()> {
    put_word(w, DictKind::Name, v);
    Ok(())
}
fn get_name<'d>(r: &mut Dec<'d>) -> CodecResult<&'d str> {
    get_word(r, DictKind::Name)
}

text_codec!(Txt, put_text, get_text);
// A venue's order id is its text, verbatim: the bytes its `CompactString` and `String` fields wrote.
text_codec!(@ty Txt, OrderVenueId, OrderVenueId::new, get_text);
text_codec!(@text S, put_symbol, get_symbol);
text_codec!(M, put_mount, get_mount);
text_codec!(N, put_name, get_name);

/// A [`Symbol`] is its `Symbol` word, named by the handle (`SegmentDictionary::id_for_symbol`): `""` is the null
/// word, written absent.
impl Put<Symbol> for S {
    fn is_empty(v: &Symbol) -> bool {
        v.is_empty()
    }
    fn put(v: &Symbol, w: &mut Enc<'_>) -> CodecResult<()> {
        let id = w.dict.id_for_symbol(*v);
        w.u(u64::from(id));
        Ok(())
    }
}
impl Get<Symbol> for S {
    fn empty() -> Option<Symbol> {
        Some(Symbol::default())
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Symbol> {
        let id = r.u()?;
        match r.dict.typed(DictKind::Symbol, id)? {
            DictTyped::Symbol(symbol) => Ok(symbol),
            _ => Ok(Symbol::new(r.dict.word(DictKind::Symbol, id)?)),
        }
    }
}

/// A typed [`MountId`] is its name, the `Mount` word its text was, named by the handle
/// (`SegmentDictionary::id_for_mount`): `""` is the null word, written absent.
impl Put<MountId> for M {
    fn is_empty(v: &MountId) -> bool {
        v.name().is_empty()
    }
    fn put(v: &MountId, w: &mut Enc<'_>) -> CodecResult<()> {
        let id = w.dict.id_for_mount(*v);
        w.u(u64::from(id));
        Ok(())
    }
}
impl Get<MountId> for M {
    fn empty() -> Option<MountId> {
        Some(MountId::default())
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<MountId> {
        let id = r.u()?;
        match r.dict.typed(DictKind::Mount, id)? {
            DictTyped::Mount(mount) => Ok(mount),
            _ => Ok(MountId::new(r.dict.word(DictKind::Mount, id)?)),
        }
    }
}

/// An asset id read as its value: the one the reader decoded where it defined the word, else its word's.
fn get_asset(r: &mut Dec<'_>) -> CodecResult<Option<Asset>> {
    let id = r.u()?;
    match r.dict.typed(DictKind::Asset, id)? {
        DictTyped::Asset(asset) => Ok(Some(asset)),
        _ => Ok(Asset::from_word(r.dict.word(DictKind::Asset, id)?)),
    }
}

/// An asset's id, found by its value after its first use (`SegmentDictionary::id_for_handle`).
fn put_asset(w: &mut Enc<'_>, asset: Asset) {
    let id = w.dict.id_for_handle(DictHandle::Asset(asset), || asset.word());
    w.u(u64::from(id));
}

// An asset word in a `String` (a balance's, an fx currency): `""` is the null word.
impl Put<String> for X {
    fn is_empty(v: &String) -> bool {
        v.is_empty()
    }
    fn put(v: &String, w: &mut Enc<'_>) -> CodecResult<()> {
        put_word(w, DictKind::Asset, v);
        Ok(())
    }
}
impl Get<String> for X {
    fn empty() -> Option<String> {
        Some(String::new())
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<String> {
        Ok(get_word(r, DictKind::Asset)?.to_owned())
    }
}

/// A typed [`Asset`] is its word; a word no `Asset` holds is refused here (an `Option<Asset>` field reads it through
/// [`AssetStated`]).
impl Put<Asset> for X {
    fn is_empty(_: &Asset) -> bool {
        false
    }
    fn put(v: &Asset, w: &mut Enc<'_>) -> CodecResult<()> {
        put_asset(w, *v);
        Ok(())
    }
}
impl Get<Asset> for X {
    fn empty() -> Option<Asset> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Asset> {
        get_asset(r)?.ok_or(CodecError::BadText)
    }
}

/// An `Option<Asset>` written as the word or nothing (`vike_model::asset_stated`): absent is `None`, and a word no
/// `Asset` holds reads as `None` too, as that serde does.
pub(crate) struct AssetStated;
impl Put<Option<Asset>> for AssetStated {
    fn is_empty(v: &Option<Asset>) -> bool {
        v.is_none()
    }
    fn put(v: &Option<Asset>, w: &mut Enc<'_>) -> CodecResult<()> {
        match v {
            Some(asset) => put_asset(w, *asset),
            None => w.u(0), // the null word, `asset_word`'s `""`
        }
        Ok(())
    }
}
impl Get<Option<Asset>> for AssetStated {
    fn empty() -> Option<Option<Asset>> {
        Some(None)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Option<Asset>> {
        get_asset(r)
    }
}

// An account label in a `String`: `DEFAULT` is id 0, any other word (`""` included) an entry.
impl Put<String> for A {
    fn is_empty(v: &String) -> bool {
        v.is_empty()
    }
    fn put(v: &String, w: &mut Enc<'_>) -> CodecResult<()> {
        put_word(w, DictKind::AccountLabel, v);
        Ok(())
    }
}
impl Get<String> for A {
    fn empty() -> Option<String> {
        Some(String::new())
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<String> {
        Ok(get_word(r, DictKind::AccountLabel)?.to_owned())
    }
}

/// A typed [`AccountLabel`]: the default account is id 0, a named one its label, read back through
/// [`AccountLabel::parse`] (every rule the serde door holds).
impl Put<AccountLabel> for A {
    fn is_empty(_: &AccountLabel) -> bool {
        false
    }
    fn put(v: &AccountLabel, w: &mut Enc<'_>) -> CodecResult<()> {
        let id = match v {
            AccountLabel::Default => 0,
            // found by its interned text after its first use (`SegmentDictionary::id_for_handle`)
            AccountLabel::Named(label) => {
                w.dict.id_for_handle(DictHandle::Label(*label), || label.as_str())
            }
        };
        w.u(u64::from(id));
        Ok(())
    }
}
impl Get<AccountLabel> for A {
    fn empty() -> Option<AccountLabel> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<AccountLabel> {
        let id = r.u()?;
        if id == 0 {
            return Ok(AccountLabel::Default);
        }
        match r.dict.typed(DictKind::AccountLabel, id)? {
            DictTyped::Label(label) => Ok(label),
            _ => AccountLabel::parse(r.dict.word(DictKind::AccountLabel, id)?)
                .map_err(|_| CodecError::BadText),
        }
    }
}

/// An instance origin is a Name, read back through its own parse.
impl Put<OrderClientIdOrigin> for N {
    fn is_empty(_: &OrderClientIdOrigin) -> bool {
        false
    }
    fn put(v: &OrderClientIdOrigin, w: &mut Enc<'_>) -> CodecResult<()> {
        put_word(w, DictKind::Name, v.as_str());
        Ok(())
    }
}
impl Get<OrderClientIdOrigin> for N {
    fn empty() -> Option<OrderClientIdOrigin> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<OrderClientIdOrigin> {
        OrderClientIdOrigin::parse(get_word(r, DictKind::Name)?).map_err(|_| CodecError::BadText)
    }
}

/// A bar interval is a Name, its word (the bytes its `String` wrote), read back through
/// [`BarInterval::from_word`]: a word no interval reads is refused here, never kept as text.
impl Put<BarInterval> for N {
    fn is_empty(_: &BarInterval) -> bool {
        false
    }
    fn put(v: &BarInterval, w: &mut Enc<'_>) -> CodecResult<()> {
        put_word(w, DictKind::Name, v.word().as_str());
        Ok(())
    }
}
impl Get<BarInterval> for N {
    fn empty() -> Option<BarInterval> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<BarInterval> {
        BarInterval::from_word(get_word(r, DictKind::Name)?).ok_or(CodecError::BadText)
    }
}

// ---- venues and accounts ---------------------------------------------------------------------------------------

/// A venue word: its code when the word is a roster venue's exactly, else 0 and the word as a Name.
fn put_venue_word(w: &mut Enc<'_>, word: &str) -> CodecResult<()> {
    match Venue::from_word(word) {
        Some(venue) => w.u(u64::from(venue.code())),
        None => {
            w.u(0);
            put_word(w, DictKind::Name, word);
        }
    }
    Ok(())
}

/// A venue word read back: a code's venue word, or the Name after a 0.
fn get_venue_word<'d>(r: &mut Dec<'d>) -> CodecResult<&'d str> {
    match r.u()? {
        0 => get_word(r, DictKind::Name),
        code => {
            let code = u8::try_from(code).map_err(|_| CodecError::UnknownCode)?;
            Ok(Venue::from_code(code).ok_or(CodecError::UnknownCode)?.word())
        }
    }
}

text_codec!(V, put_venue_word, get_venue_word);

impl Put<Venue> for V {
    fn is_empty(_: &Venue) -> bool {
        false
    }
    fn put(v: &Venue, w: &mut Enc<'_>) -> CodecResult<()> {
        w.u(u64::from(v.code()));
        Ok(())
    }
}
/// A typed venue reads a roster venue only, straight from its code: an off-roster word (an old record's request naming
/// one, `0` and the word) refuses the record, which ends the walk. A text field reads the same word back as its word.
impl Get<Venue> for V {
    fn empty() -> Option<Venue> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Venue> {
        match r.u()? {
            0 => Venue::from_word(get_word(r, DictKind::Name)?).ok_or(CodecError::UnknownCode),
            code => {
                u8::try_from(code).ok().and_then(Venue::from_code).ok_or(CodecError::UnknownCode)
            }
        }
    }
}

/// An account: its venue's code, then its label (id 0 the default account).
fn put_account(w: &mut Enc<'_>, account: &AccountRef) -> CodecResult<()> {
    w.u(u64::from(account.venue.code()));
    <A as Put<AccountLabel>>::put(&account.label, w)
}

impl Put<AccountRef> for R {
    fn is_empty(_: &AccountRef) -> bool {
        false
    }
    fn put(v: &AccountRef, w: &mut Enc<'_>) -> CodecResult<()> {
        put_account(w, v)
    }
}
impl Get<AccountRef> for R {
    fn empty() -> Option<AccountRef> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<AccountRef> {
        let code = u8::try_from(r.u()?).map_err(|_| CodecError::UnknownCode)?;
        let venue = Venue::from_code(code).ok_or(CodecError::UnknownCode)?;
        Ok(AccountRef { venue, label: <A as Get<AccountLabel>>::get(r)? })
    }
}

/// A route WORD (`venue` or `venue#LABEL`): the account when [`AccountRef::from_word`] reads it and spells it back
/// the same, else 0 and the whole word as a Name.
fn put_route_word(w: &mut Enc<'_>, word: &str) -> CodecResult<()> {
    match AccountRef::from_word(word) {
        Ok(account) if account.word() == word => put_account(w, &account),
        _ => {
            w.u(0);
            put_word(w, DictKind::Name, word);
            Ok(())
        }
    }
}

fn get_route_word(r: &mut Dec<'_>) -> CodecResult<String> {
    let code = r.u()?;
    if code == 0 {
        return Ok(get_word(r, DictKind::Name)?.to_owned());
    }
    let venue = Venue::from_code(u8::try_from(code).map_err(|_| CodecError::UnknownCode)?)
        .ok_or(CodecError::UnknownCode)?;
    let label = <A as Get<AccountLabel>>::get(r)?;
    Ok(AccountRef { venue, label }.word())
}

impl Put<str> for R {
    fn is_empty(v: &str) -> bool {
        v.is_empty()
    }
    fn put(v: &str, w: &mut Enc<'_>) -> CodecResult<()> {
        put_route_word(w, v)
    }
}
impl Put<String> for R {
    fn is_empty(v: &String) -> bool {
        v.is_empty()
    }
    fn put(v: &String, w: &mut Enc<'_>) -> CodecResult<()> {
        put_route_word(w, v)
    }
}
impl Get<String> for R {
    fn empty() -> Option<String> {
        Some(String::new())
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<String> {
        get_route_word(r)
    }
}

/// A routed order's route ([`RoutedOrderRoute`]) as the WORD it was before it was typed, so its bytes are that word's:
/// an account's (which re-renders, so it writes as the account), a mount's id, a replaced order's text rendered by the
/// writer's table. Read back by [`RoutedOrderRoute::of_word`].
impl Put<RoutedOrderRoute> for R {
    fn is_empty(v: &RoutedOrderRoute) -> bool {
        match v {
            RoutedOrderRoute::Account(_) => false,
            RoutedOrderRoute::Mount(id) => id.name().is_empty(),
            RoutedOrderRoute::Replaces(old) => old.is_empty(),
        }
    }
    fn put(v: &RoutedOrderRoute, w: &mut Enc<'_>) -> CodecResult<()> {
        match v {
            RoutedOrderRoute::Account(account) => put_route_word(w, &account.word()),
            RoutedOrderRoute::Mount(id) => put_route_word(w, id.name()),
            RoutedOrderRoute::Replaces(old) => {
                let text = w.sessions.ok_or(CodecError::Refused)?.render(*old);
                put_route_word(w, text.as_str())
            }
        }
    }
}
impl Get<RoutedOrderRoute> for R {
    fn empty() -> Option<RoutedOrderRoute> {
        Some(RoutedOrderRoute::of_word(""))
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<RoutedOrderRoute> {
        Ok(RoutedOrderRoute::of_word(&get_route_word(r)?))
    }
}

// ---- ids -------------------------------------------------------------------------------------------------------

macro_rules! order_id_impl {
    ($t:ty, $from:expr) => {
        impl Put<$t> for O {
            fn is_empty(v: &$t) -> bool {
                v.is_empty()
            }
            fn put(v: &$t, w: &mut Enc<'_>) -> CodecResult<()> {
                super::order_client_id::put(w, v.as_str());
                Ok(())
            }
        }
        impl Get<$t> for O {
            fn empty() -> Option<$t> {
                Some(($from)(""))
            }
            fn get(r: &mut Dec<'_>) -> CodecResult<$t> {
                super::order_client_id::get(r, $from)
            }
        }
    };
}
order_id_impl!(OrderClientId, OrderClientId::new);
/// An order KEY: the bytes its text writes, through the writer's and the reader's tables
/// ([`super::order_client_id::put_key`]).
impl Put<OrderIdKey> for O {
    fn is_empty(v: &OrderIdKey) -> bool {
        v.is_empty()
    }
    fn put(v: &OrderIdKey, w: &mut Enc<'_>) -> CodecResult<()> {
        super::order_client_id::put_key(w, *v)
    }
}
impl Get<OrderIdKey> for O {
    fn empty() -> Option<OrderIdKey> {
        Some(OrderIdKey::EMPTY)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<OrderIdKey> {
        super::order_client_id::get_key(r)
    }
}
impl Put<OrderIdKey> for Stem {
    fn is_empty(v: &OrderIdKey) -> bool {
        v.is_empty()
    }
    fn put(v: &OrderIdKey, w: &mut Enc<'_>) -> CodecResult<()> {
        super::order_client_id::put_key(w, *v)
    }
}
impl Get<OrderIdKey> for Stem {
    fn empty() -> Option<OrderIdKey> {
        Some(OrderIdKey::EMPTY)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<OrderIdKey> {
        super::order_client_id::get_stem_key(r)
    }
}
impl Put<str> for O {
    fn is_empty(v: &str) -> bool {
        v.is_empty()
    }
    fn put(v: &str, w: &mut Enc<'_>) -> CodecResult<()> {
        super::order_client_id::put(w, v);
        Ok(())
    }
}

/// A trade id's two shapes: `0` a paper id (its order's key and its count), `1` the bytes as they are.
fn put_trade_id(w: &mut Enc<'_>, id: &TradeId) -> CodecResult<()> {
    match id.paper_parts() {
        Some((order, n)) => put_paper(w, order, n),
        None => put_trade_id_text(w, id.text().as_str()),
    }
}

/// Tag 0: a paper id's order key and count.
fn put_paper(w: &mut Enc<'_>, order: OrderIdKey, n: u64) -> CodecResult<()> {
    w.byte(0);
    super::order_client_id::put_key(w, order)?;
    w.u(n);
    Ok(())
}

/// A trade id held as TEXT: tag 0 when the text has the paper shape and the writer has a table (its order's text
/// written by `put`, the bytes its key would write, so a paper id held as its text writes the bytes it always wrote,
/// with no text read into the table), tag 1 and its bytes otherwise (an empty text included).
fn put_trade_id_text(w: &mut Enc<'_>, text: &str) -> CodecResult<()> {
    match TradeId::paper_text_parts(text).filter(|_| w.sessions.is_some()) {
        Some((order, n)) => {
            w.byte(0);
            super::order_client_id::put(w, order);
            w.u(n);
            Ok(())
        }
        None => {
            w.byte(1);
            w.bytes(text.as_bytes());
            Ok(())
        }
    }
}

/// [`put_trade_id`] read back, its paper order a key of the reader's table; `None` for a tag-1 id with no text (a text
/// field may be empty, a `TradeId` may not).
fn get_trade_id_text(r: &mut Dec<'_>) -> CodecResult<Result<TradeId, String>> {
    match r.byte()? {
        0 => {
            let order = super::order_client_id::get_key(r)?;
            let n = r.u()?;
            Ok(Ok(TradeId::paper(order, n)))
        }
        1 => {
            let text = r.text()?;
            Ok(TradeId::new(text).map_err(|_| text.to_owned()))
        }
        _ => Err(CodecError::UnknownCode),
    }
}

impl Put<TradeId> for T {
    fn is_empty(_: &TradeId) -> bool {
        false
    }
    fn put(v: &TradeId, w: &mut Enc<'_>) -> CodecResult<()> {
        put_trade_id(w, v)
    }
}
impl Get<TradeId> for T {
    fn empty() -> Option<TradeId> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<TradeId> {
        get_trade_id_text(r)?.map_err(|_| CodecError::BadText)
    }
}

macro_rules! trade_id_text_impl {
    ($t:ty, $from:expr) => {
        impl Put<$t> for T {
            fn is_empty(v: &$t) -> bool {
                v.is_empty()
            }
            fn put(v: &$t, w: &mut Enc<'_>) -> CodecResult<()> {
                put_trade_id_text(w, v.as_str())
            }
        }
        impl Get<$t> for T {
            fn empty() -> Option<$t> {
                Some(($from)(""))
            }
            fn get(r: &mut Dec<'_>) -> CodecResult<$t> {
                Ok(match get_trade_id_text(r)? {
                    // a paper id's order is a key of the reader's table, which `get_trade_id_text` required; a walk
                    // that keeps no record dropped it (the empty key, no text)
                    Ok(id) => match r.keys {
                        DecKeys::Table(sessions) => ($from)(id.text_in(sessions).as_str()),
                        DecKeys::Skipped if id.paper_parts().is_some() => ($from)(""),
                        DecKeys::Skipped | DecKeys::Refused => ($from)(id.text().as_str()),
                    },
                    Err(text) => ($from)(text.as_str()),
                })
            }
        }
    };
}
trade_id_text_impl!(String, |s: &str| s.to_owned());
trade_id_text_impl!(CompactString, CompactString::new);

/// A lowercase-hex id of `bytes` bytes: the raw bytes when `text` is exactly that hex, else its text.
fn put_hex(w: &mut Enc<'_>, text: &str, bytes: usize) {
    let canonical = text.len() == 2 * bytes
        && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !canonical {
        w.byte(1);
        w.bytes(text.as_bytes());
        return;
    }
    w.byte(0);
    let nibble = |b: u8| if b.is_ascii_digit() { b - b'0' } else { b - b'a' + 10 };
    for [high, low] in text.as_bytes().as_chunks::<2>().0 {
        w.byte((nibble(*high) << 4) | nibble(*low));
    }
}

fn get_hex(r: &mut Dec<'_>, bytes: usize) -> CodecResult<String> {
    match r.byte()? {
        0 => Ok(r.raw(bytes)?.iter().map(|b| format!("{b:02x}")).collect()),
        1 => Ok(r.text()?.to_owned()),
        _ => Err(CodecError::UnknownCode),
    }
}

macro_rules! hex_impl {
    ($marker:ident, $bytes:expr) => {
        impl Put<str> for $marker {
            fn is_empty(v: &str) -> bool {
                v.is_empty()
            }
            fn put(v: &str, w: &mut Enc<'_>) -> CodecResult<()> {
                put_hex(w, v, $bytes);
                Ok(())
            }
        }
        impl Put<String> for $marker {
            fn is_empty(v: &String) -> bool {
                v.is_empty()
            }
            fn put(v: &String, w: &mut Enc<'_>) -> CodecResult<()> {
                put_hex(w, v, $bytes);
                Ok(())
            }
        }
        impl Get<String> for $marker {
            fn empty() -> Option<String> {
                Some(String::new())
            }
            fn get(r: &mut Dec<'_>) -> CodecResult<String> {
                get_hex(r, $bytes)
            }
        }
    };
}
hex_impl!(Hex16, 16);
hex_impl!(Hex32, 32);

macro_rules! code_impl {
    ($marker:ident, $t:ty, $len:expr) => {
        impl Put<$t> for $marker {
            fn is_empty(_: &$t) -> bool {
                false
            }
            fn put(v: &$t, w: &mut Enc<'_>) -> CodecResult<()> {
                w.raw(v.as_str().as_bytes());
                Ok(())
            }
        }
        impl Get<$t> for $marker {
            fn empty() -> Option<$t> {
                None
            }
            fn get(r: &mut Dec<'_>) -> CodecResult<$t> {
                let text = std::str::from_utf8(r.raw($len)?).map_err(|_| CodecError::BadText)?;
                <$t>::parse(text).ok_or(CodecError::BadText)
            }
        }
    };
}
code_impl!(C4, vike_model::orders::client_id::OrderClientIdStrategyCode, 4);
code_impl!(C2, vike_model::orders::client_id::OrderClientIdAccountCode, 2);

// ---- blobs -----------------------------------------------------------------------------------------------------

/// An opaque value as `len:u` + its msgpack (each struct a map of its field names, human-readable: the frame
/// codec's own form, `crate::frame::encode_into`).
fn put_blob(w: &mut Enc<'_>, v: &impl serde::Serialize) -> CodecResult<()> {
    let mut packed = Vec::new();
    let mut s = rmp_serde::Serializer::new(&mut packed).with_struct_map().with_human_readable();
    v.serialize(&mut s).map_err(|_| CodecError::Refused)?;
    w.bytes(&packed);
    Ok(())
}

fn get_blob<T: serde::de::DeserializeOwned>(r: &mut Dec<'_>) -> CodecResult<T> {
    unpack(r.bytes()?)
}

/// `packed`, a blob's msgpack, read as a `T`.
fn unpack<T: serde::de::DeserializeOwned>(packed: &[u8]) -> CodecResult<T> {
    let mut d = rmp_serde::Deserializer::from_read_ref(packed).with_human_readable();
    T::deserialize(&mut d).map_err(|_| CodecError::BadText)
}

impl Put<serde_json::Value> for Blob {
    fn is_empty(v: &serde_json::Value) -> bool {
        v.is_null()
    }
    fn put(v: &serde_json::Value, w: &mut Enc<'_>) -> CodecResult<()> {
        put_blob(w, v)
    }
}
impl Get<serde_json::Value> for Blob {
    fn empty() -> Option<serde_json::Value> {
        Some(serde_json::Value::Null)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<serde_json::Value> {
        get_blob(r)
    }
}

impl Put<vike_model::StrategyParams> for Blob {
    fn is_empty(_: &vike_model::StrategyParams) -> bool {
        false
    }
    fn put(v: &vike_model::StrategyParams, w: &mut Enc<'_>) -> CodecResult<()> {
        put_blob(w, v)
    }
}
impl Get<vike_model::StrategyParams> for Blob {
    fn empty() -> Option<vike_model::StrategyParams> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<vike_model::StrategyParams> {
        strategy_params_of(r.bytes()?)
    }
}

/// The key an xEMM maker's params spelled their commission with before journal format 50 (`total_fee`), and the key
/// they have now (`total_commission`), each as the msgpack string a blob writes (a fixstr: its length in the mark).
const XEMM_COMMISSION_KEY_BEFORE_FORMAT_50: (&[u8], &[u8]) =
    (b"\xa9total_fee", b"\xb0total_commission");

/// A journaled `StrategyParams` blob. One a build before format 50 wrote for an xEMM maker names its commission
/// `total_fee`, which today's params do not read: when the blob does not decode as it stands and holds that key, the
/// key is read as `total_commission` (msgpack counts a map's entries, not its bytes, so the longer key splices in).
pub(crate) fn strategy_params_of(packed: &[u8]) -> CodecResult<vike_model::StrategyParams> {
    unpack(packed).or_else(|error| {
        let (before, now) = XEMM_COMMISSION_KEY_BEFORE_FORMAT_50;
        let at = packed.windows(before.len()).position(|w| w == before).ok_or(error)?;
        unpack(&[&packed[..at], now, &packed[at + before.len()..]].concat())
    })
}

// ---- structure -------------------------------------------------------------------------------------------------

impl<X: JournalCodec> Put<X> for Ty {
    fn is_empty(_: &X) -> bool {
        false
    }
    fn put(v: &X, w: &mut Enc<'_>) -> CodecResult<()> {
        v.put_coded(w)
    }
}
impl<X: JournalCodec> Get<X> for Ty {
    fn empty() -> Option<X> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<X> {
        X::get_coded(r)
    }
}

impl<C: Put<X>, X> Put<Option<X>> for Opt<C> {
    fn is_empty(v: &Option<X>) -> bool {
        v.is_none()
    }
    fn put(v: &Option<X>, w: &mut Enc<'_>) -> CodecResult<()> {
        match v {
            Some(inner) => C::put(inner, w),
            None => Err(CodecError::Refused), // an absent position writes no bytes; a list holds no `Option`
        }
    }
}
impl<C: Get<X>, X> Get<Option<X>> for Opt<C> {
    fn empty() -> Option<Option<X>> {
        Some(None)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Option<X>> {
        C::get(r).map(Some)
    }
}

impl<C: Put<X>, X: ?Sized> Put<Option<&X>> for OptRef<C> {
    fn is_empty(v: &Option<&X>) -> bool {
        v.is_none()
    }
    fn put(v: &Option<&X>, w: &mut Enc<'_>) -> CodecResult<()> {
        match v {
            Some(inner) => C::put(inner, w),
            None => Err(CodecError::Refused),
        }
    }
}

impl<C: Put<X>, X> Put<Box<X>> for Bx<C> {
    fn is_empty(v: &Box<X>) -> bool {
        C::is_empty(v)
    }
    fn put(v: &Box<X>, w: &mut Enc<'_>) -> CodecResult<()> {
        C::put(v, w)
    }
}
impl<C: Get<X>, X> Get<Box<X>> for Bx<C> {
    fn empty() -> Option<Box<X>> {
        C::empty().map(Box::new)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Box<X>> {
        C::get(r).map(Box::new)
    }
}

impl<C: Put<X>, X> Put<[X]> for List<C> {
    fn is_empty(v: &[X]) -> bool {
        v.is_empty()
    }
    fn put(v: &[X], w: &mut Enc<'_>) -> CodecResult<()> {
        w.u(v.len() as u64);
        v.iter().try_for_each(|x| C::put(x, w))
    }
}
impl<C: Put<X>, X> Put<Vec<X>> for List<C> {
    fn is_empty(v: &Vec<X>) -> bool {
        v.is_empty()
    }
    fn put(v: &Vec<X>, w: &mut Enc<'_>) -> CodecResult<()> {
        <List<C> as Put<[X]>>::put(v, w)
    }
}
impl<C: Get<X>, X> Get<Vec<X>> for List<C> {
    fn empty() -> Option<Vec<X>> {
        Some(Vec::new())
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Vec<X>> {
        let n = r.count()?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(C::get(r)?);
        }
        Ok(out)
    }
}

/// A map as `count:u` then its `(key, value)` pairs in its own iteration order (an `IndexMap`'s insertion order, a
/// `BTreeMap`'s key order), read back in that order.
macro_rules! map_codec {
    ($coll:ident, $($kbound:path),*) => {
        impl<CK: Put<K>, CV: Put<W>, K, W> Put<$coll<K, W>> for Map<CK, CV> {
            fn is_empty(v: &$coll<K, W>) -> bool {
                v.is_empty()
            }
            fn put(v: &$coll<K, W>, w: &mut Enc<'_>) -> CodecResult<()> {
                w.u(v.len() as u64);
                v.iter().try_for_each(|(k, x)| {
                    CK::put(k, w)?;
                    CV::put(x, w)
                })
            }
        }
        impl<CK: Get<K>, CV: Get<W>, K: $($kbound +)*, W> Get<$coll<K, W>> for Map<CK, CV> {
            fn empty() -> Option<$coll<K, W>> {
                Some($coll::new())
            }
            fn get(r: &mut Dec<'_>) -> CodecResult<$coll<K, W>> {
                let n = r.count()?;
                (0..n).map(|_| Ok((CK::get(r)?, CV::get(r)?))).collect()
            }
        }
    };
}
map_codec!(IndexMap, std::hash::Hash, Eq);
map_codec!(BTreeMap, Ord);

impl<C1: Put<X1>, C2: Put<X2>, X1, X2> Put<(X1, X2)> for Pair<C1, C2> {
    fn is_empty(_: &(X1, X2)) -> bool {
        false
    }
    fn put(v: &(X1, X2), w: &mut Enc<'_>) -> CodecResult<()> {
        C1::put(&v.0, w)?;
        C2::put(&v.1, w)
    }
}
impl<C1: Get<X1>, C2: Get<X2>, X1, X2> Get<(X1, X2)> for Pair<C1, C2> {
    fn empty() -> Option<(X1, X2)> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<(X1, X2)> {
        Ok((C1::get(r)?, C2::get(r)?))
    }
}

impl<C1: Put<X1>, C2: Put<X2>, C3: Put<X3>, X1, X2, X3> Put<(X1, X2, X3)> for Tup3<C1, C2, C3> {
    fn is_empty(_: &(X1, X2, X3)) -> bool {
        false
    }
    fn put(v: &(X1, X2, X3), w: &mut Enc<'_>) -> CodecResult<()> {
        C1::put(&v.0, w)?;
        C2::put(&v.1, w)?;
        C3::put(&v.2, w)
    }
}
impl<C1: Get<X1>, C2: Get<X2>, C3: Get<X3>, X1, X2, X3> Get<(X1, X2, X3)> for Tup3<C1, C2, C3> {
    fn empty() -> Option<(X1, X2, X3)> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<(X1, X2, X3)> {
        Ok((C1::get(r)?, C2::get(r)?, C3::get(r)?))
    }
}

/// A bar series is its three parts in order: the venue's code, the symbol's id, the interval's Name word.
impl Put<SeriesKey> for Tup3<V, S, N> {
    fn is_empty(_: &SeriesKey) -> bool {
        false
    }
    fn put(v: &SeriesKey, w: &mut Enc<'_>) -> CodecResult<()> {
        let parts = (v.instrument.venue, v.instrument.symbol, v.interval);
        <Self as Put<(Venue, Symbol, BarInterval)>>::put(&parts, w)
    }
}
impl Get<SeriesKey> for Tup3<V, S, N> {
    fn empty() -> Option<SeriesKey> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<SeriesKey> {
        let (venue, symbol, interval) = <Self as Get<(Venue, Symbol, BarInterval)>>::get(r)?;
        Ok(SeriesKey { instrument: InstrumentKey { venue, symbol }, interval })
    }
}

impl<C1, C2, C3, C4_, X1, X2, X3, X4> Put<(X1, X2, X3, X4)> for Tup4<C1, C2, C3, C4_>
where
    C1: Put<X1>,
    C2: Put<X2>,
    C3: Put<X3>,
    C4_: Put<X4>,
{
    fn is_empty(_: &(X1, X2, X3, X4)) -> bool {
        false
    }
    fn put(v: &(X1, X2, X3, X4), w: &mut Enc<'_>) -> CodecResult<()> {
        C1::put(&v.0, w)?;
        C2::put(&v.1, w)?;
        C3::put(&v.2, w)?;
        C4_::put(&v.3, w)
    }
}
impl<C1, C2, C3, C4_, X1, X2, X3, X4> Get<(X1, X2, X3, X4)> for Tup4<C1, C2, C3, C4_>
where
    C1: Get<X1>,
    C2: Get<X2>,
    C3: Get<X3>,
    C4_: Get<X4>,
{
    fn empty() -> Option<(X1, X2, X3, X4)> {
        None
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<(X1, X2, X3, X4)> {
        Ok((C1::get(r)?, C2::get(r)?, C3::get(r)?, C4_::get(r)?))
    }
}
