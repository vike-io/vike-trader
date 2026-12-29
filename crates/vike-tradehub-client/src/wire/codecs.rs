//! The observe rows' FIELD CODECS. On the wire (protocol 6) every frame is written inside a NUMBERED scope
//! (`crate::observe_names`, decision 0323): each identity and word is its number ([`Numbered`]), read back from what the
//! connection declared. OUTSIDE every scope, where an edge prints a frame (the CLI's `--json`, MCP's JSON) or a test
//! builds one, the same codecs write and read the typed values as their WORDS, each read back leniently where the
//! field's reader was lenient. A value a peer may name that this build does not know is a `vike_model::Named`, whose
//! serde writes the word itself; these codecs are the shapes around it (an `Option` written `""`, a reading that is not
//! a string, a label the grammar refuses, the decision-0270 codes). A model type the frame carries whole (a venue
//! block's trading status, the core's group notes) is its own serde at an edge and a private mirror of numbers on the
//! wire ([`status_numbered`], [`notes_numbered`]; protocol 9): an enum of ours that has no word there is its PLACE in
//! its declaration ([`Place`]).

use serde::de::IntoDeserializer;
use serde::{Deserialize, Serialize};
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::{
    AccountLabel, AccountNamed, AccountRef, parse_wire_account,
};
use vike_model::lease_codes::{LeaseCoded, LeaseCodedRead, deserialize_coded, serialize_coded};
use vike_model::orders::client_id::{
    OrderClientIdAccountCode, OrderClientIdStrategyCode, OrderIdKey, order_table_in_scope,
    with_order_table,
};
use vike_model::{
    ArmingBlock, Asset, MountId, Named, NamedWord, NotRunningBlock, NotRunningReason,
    OrderClientId, OrderGroupKind, OrderGroupNote, OrderGroupVerdict, OrderType, RefusalOrderGroup,
    TradingState, TradingStatus, TradingStatusCause, Venue,
};

use crate::observe_names::{self, Raw, WordKey};

// A mount's sandbox state on the wire (`MountSandboxWire::state`).
vike_model::named_word! {
    super::MountSandboxState => super::MountSandboxState::from_word, |s: &super::MountSandboxState| s.word();
}

/// **A value the numbered observe form writes as a number** (`crate::observe_names`): its number inside a numbered
/// writer's scope (noted for the connection's next declaration), read back from it inside a reader's, and itself
/// everywhere else. A value with no number (a venue this build's roster lacks) is written as its word in every form.
pub(crate) trait Numbered: Sized + Serialize + serde::de::DeserializeOwned {
    /// Its number, or its word where it has none.
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error>;
    /// The value `raw` names: a declared number's, or a word's as the names form reads it.
    fn read_numbered(raw: Raw) -> Result<Self, String>;
}

/// A value written in the numbered form.
struct Num<'a, T>(&'a T);

impl<T: Numbered> Serialize for Num<'_, T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.write_numbered(s)
    }
}

/// A list written in the numbered form.
struct NumList<'a, T>(&'a [T]);

impl<T: Numbered> Serialize for NumList<'_, T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.0.iter().map(Num))
    }
}

/// A word read in the numbered form: a declared number's word, or a text kept as its word.
fn word_of(raw: Raw, what: &str) -> Result<Symbol, String> {
    match raw {
        Raw::Number(n) => observe_names::declared_word(n),
        Raw::Text(text) => Ok(Symbol::new(&text)),
        other => Err(other.unread(what)),
    }
}

/// An interned word's number.
fn symbol_number(word: Symbol) -> u32 {
    observe_names::word_number(WordKey::Symbol(word), || word)
}

impl Numbered for Symbol {
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u32(symbol_number(*self))
    }

    fn read_numbered(raw: Raw) -> Result<Self, String> {
        word_of(raw, "a symbol")
    }
}

impl Numbered for Asset {
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u32(observe_names::word_number(WordKey::Asset(*self), || {
            Symbol::new(self.word())
        }))
    }

    fn read_numbered(raw: Raw) -> Result<Self, String> {
        let word = word_of(raw, "an asset")?;
        // not-a-refusal: a node declared a word no asset holds (a bug), no person's input
        Asset::from_word(&word).ok_or_else(|| format!("{word:?} is no asset"))
    }
}

impl Numbered for MountId {
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let n =
            observe_names::word_number(WordKey::Mount(self.number()), || Symbol::new(self.name()));
        s.serialize_u32(n)
    }

    fn read_numbered(raw: Raw) -> Result<Self, String> {
        word_of(raw, "a mount id").map(|word| MountId::from(word.as_str()))
    }
}

impl Numbered for OrderType {
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let n = match self {
            // A kind outside the ten is its text, interned once per write.
            OrderType::Unrecognized(text) => symbol_number(Symbol::new(text)),
            _ => {
                let word = self.as_str();
                observe_names::word_number(
                    WordKey::Static(word.as_ptr().addr(), word.len()),
                    || Symbol::new(word),
                )
            }
        };
        s.serialize_u32(n)
    }

    fn read_numbered(raw: Raw) -> Result<Self, String> {
        word_of(raw, "an order type").map(|word| OrderType::from_stored(&word))
    }
}

impl Numbered for TradingState {
    /// Its word's number (`TradingState::word`); the words form keeps the variant name (`"Active"`) for the edges.
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let word = self.word();
        s.serialize_u32(observe_names::word_number(WordKey::of_static(word), || Symbol::new(word)))
    }

    fn read_numbered(raw: Raw) -> Result<Self, String> {
        let word = word_of(raw, "a trading state")?;
        // not-a-refusal: a node declared a word no trading state holds (a bug), no person's input
        TradingState::parse(&word).ok_or_else(|| format!("{word:?} is no trading state"))
    }
}

/// **An arming block** (`crate::wire::ArmingNotRunningViewWire::block_word`): its key's number in the numbered form
/// (`ArmingBlock::word`), its key everywhere else; a key this build does not know reads as `ArmingBlock::AdapterFailed`
/// (the model's rule: an unknown cause never reads as a block that runs), and any other value as not said.
pub(crate) mod block_word {
    use super::{ArmingBlock, Deserialize, Raw, Serialize, Symbol, WordKey, observe_names};

    pub fn serialize<S: serde::Serializer>(
        block: &Option<ArmingBlock>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match block {
            Some(block) if observe_names::writing() => {
                let word = block.word();
                s.serialize_u32(observe_names::word_number(WordKey::of_static(word), || {
                    Symbol::new(word)
                }))
            }
            _ => block.map(ArmingBlock::word).serialize(s),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<ArmingBlock>, D::Error> {
        let read = |word: &str| ArmingBlock::from_word(word).unwrap_or(ArmingBlock::AdapterFailed);
        if observe_names::reading() {
            return Ok(match Option::<Raw>::deserialize(d)? {
                Some(Raw::Number(n)) => observe_names::declared_word(n)
                    .map(|word| read(&word))
                    .map(Some)
                    .map_err(serde::de::Error::custom)?,
                Some(Raw::Text(word)) => Some(read(&word)),
                _ => None,
            });
        }
        let raw = Option::<serde_json::Value>::deserialize(d)?;
        Ok(raw.and_then(|value| match value {
            serde_json::Value::String(word) => Some(read(&word)),
            _ => None,
        }))
    }
}

impl Numbered for AccountNamed {
    /// `[venue code, label number]` (`0` the default account); an account this build cannot name, its word.
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            AccountNamed::Known(account) => {
                (observe_names::venue_code(account.venue), label_number(&account.label))
                    .serialize(s)
            }
            AccountNamed::Unknown { .. } => self.serialize(s),
        }
    }

    fn read_numbered(raw: Raw) -> Result<Self, String> {
        match raw {
            Raw::Pair(venue, label) => {
                let venue = observe_names::venue_word(venue)?;
                let label = match label {
                    0 => None,
                    n => Some(observe_names::declared_word(n)?),
                };
                Ok(AccountNamed::from_wire(&venue, label.as_deref()))
            }
            Raw::Text(word) => Ok(AccountNamed::from_word(&word)),
            other => Err(other.unread("an account")),
        }
    }
}

/// A label's number: `0` the default account.
fn label_number(label: &AccountLabel) -> u32 {
    match label {
        AccountLabel::Default => 0,
        AccountLabel::Named(word) => symbol_number(*word),
    }
}

/// **How a `Named<T>` is numbered**: by its word's number (every word of ours), or, for a venue, by its roster code.
pub(crate) trait NamedNumber: NamedWord {
    /// `value`'s number.
    fn write_named<S: serde::Serializer>(value: &Named<Self>, s: S) -> Result<S::Ok, S::Error> {
        let n = match value {
            Named::Known(known) => match known.static_word() {
                Some(word) => {
                    observe_names::word_number(WordKey::of_static(word), || Symbol::new(word))
                }
                // A word made at the write (an interval's): keyed by its interned text.
                None => symbol_number(Symbol::new(&value.to_string())),
            },
            Named::Unknown(word) => symbol_number(*word),
        };
        s.serialize_u32(n)
    }

    /// The value a number or a word names, read as the names form reads its word.
    fn read_named(raw: Raw) -> Result<Named<Self>, String> {
        word_of(raw, "a word").map(|word| Named::from_word(&word))
    }
}

impl NamedNumber for Venue {
    /// Its roster code; a venue this build does not know, its word.
    fn write_named<S: serde::Serializer>(value: &Named<Self>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Named::Known(venue) => s.serialize_u8(observe_names::venue_code(*venue)),
            Named::Unknown(_) => value.serialize(s),
        }
    }

    fn read_named(raw: Raw) -> Result<Named<Self>, String> {
        match raw {
            Raw::Number(code) => {
                observe_names::venue_word(code).map(|word| Named::from_word(&word))
            }
            Raw::Text(word) => Ok(Named::from_word(&word)),
            other => Err(other.unread("a venue")),
        }
    }
}

impl NamedNumber for vike_model::OrderStatus {}
impl NamedNumber for vike_model::StreamDelay {}
impl NamedNumber for vike_model::events::PositionSide {}
impl NamedNumber for vike_model::NotionalKind {}
impl NamedNumber for vike_model::AccountTier {}
impl NamedNumber for vike_model::ReconcileDivergenceKind {}
impl NamedNumber for vike_model::AssetClass {}
impl NamedNumber for vike_model::OrderPegAnchor {}
impl NamedNumber for vike_model::events::EventKind {}
impl NamedNumber for vike_marketdata::interval::BarInterval {}
impl NamedNumber for vike_execution::PriceSource {}
impl NamedNumber for vike_execution::OrderEmulationViewKind {}
impl NamedNumber for vike_execution::MountStopCause {}
impl NamedNumber for super::MountSandboxState {}

impl<T: NamedNumber> Numbered for Named<T> {
    fn write_numbered<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        T::write_named(self, s)
    }

    fn read_numbered(raw: Raw) -> Result<Self, String> {
        T::read_named(raw)
    }
}

/// **A field the numbered form writes as a number** ([`Numbered`]): its own serde outside a numbered scope, byte for
/// byte.
pub(crate) mod numbered {
    use super::{Numbered, Raw, observe_names};
    use serde::Deserialize;

    pub fn serialize<T: Numbered, S: serde::Serializer>(
        value: &T,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if observe_names::writing() { value.write_numbered(s) } else { value.serialize(s) }
    }

    pub fn deserialize<'de, T: Numbered, D: serde::Deserializer<'de>>(d: D) -> Result<T, D::Error> {
        if observe_names::reading() {
            return T::read_numbered(Raw::deserialize(d)?).map_err(serde::de::Error::custom);
        }
        T::deserialize(d)
    }
}

/// [`numbered`] for an `Option` (the field skips its `None`).
pub(crate) mod numbered_option {
    use super::{Num, Numbered, Raw, observe_names};
    use serde::{Deserialize, Serialize};

    pub fn serialize<T: Numbered, S: serde::Serializer>(
        value: &Option<T>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) if observe_names::writing() => s.serialize_some(&Num(value)),
            _ => value.serialize(s),
        }
    }

    pub fn deserialize<'de, T: Numbered, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<T>, D::Error> {
        if observe_names::reading() {
            return Option::<Raw>::deserialize(d)?
                .map(T::read_numbered)
                .transpose()
                .map_err(serde::de::Error::custom);
        }
        Option::<T>::deserialize(d)
    }
}

/// [`numbered`] for a list.
pub(crate) mod numbered_list {
    use super::{NumList, Numbered, Raw, observe_names};
    use serde::{Deserialize, Serialize};

    pub fn serialize<T: Numbered, S: serde::Serializer>(
        values: &[T],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if observe_names::writing() { NumList(values).serialize(s) } else { values.serialize(s) }
    }

    pub fn deserialize<'de, T: Numbered, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<T>, D::Error> {
        if observe_names::reading() {
            return Vec::<Raw>::deserialize(d)?
                .into_iter()
                .map(T::read_numbered)
                .collect::<Result<_, _>>()
                .map_err(serde::de::Error::custom);
        }
        Vec::<T>::deserialize(d)
    }
}

/// [`numbered`] for an `Option` of a list (the field skips its `None`).
pub(crate) mod numbered_list_option {
    use super::{NumList, Numbered, Raw, observe_names};
    use serde::{Deserialize, Serialize};

    pub fn serialize<T: Numbered, S: serde::Serializer>(
        value: &Option<Vec<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(values) if observe_names::writing() => s.serialize_some(&NumList(values)),
            _ => value.serialize(s),
        }
    }

    pub fn deserialize<'de, T: Numbered, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<T>>, D::Error> {
        if observe_names::reading() {
            return Option::<Vec<Raw>>::deserialize(d)?
                .map(|raws| raws.into_iter().map(T::read_numbered).collect())
                .transpose()
                .map_err(serde::de::Error::custom);
        }
        Option::<Vec<T>>::deserialize(d)
    }
}

/// `skip_serializing_if` of a text the wire leaves out while empty (a refused mount's params, said by its `error`), still
/// written `""` at an edge, as the words form always wrote it.
pub(crate) fn omitted_empty(text: &str) -> bool {
    text.is_empty() && observe_names::writing()
}

/// A READING's typed word that never fails the frame (`word_or_not_said`'s rule for a typed value): a string is
/// `Some`, a word this build does not read kept as [`Named::Unknown`]; any other value or shape, `null` and an absent
/// key are `None` ("the node did not say"). Writes the word, or its number in the numbered form.
pub(crate) mod named_or_not_said {
    use super::{Named, NamedNumber, Raw, observe_names};
    use serde::{Deserialize, Serialize};

    pub fn serialize<T: NamedNumber, S: serde::Serializer>(
        value: &Option<Named<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) if observe_names::writing() => T::write_named(value, s),
            _ => value.serialize(s),
        }
    }

    pub fn deserialize<'de, T: NamedNumber, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Named<T>>, D::Error> {
        if observe_names::reading() {
            return Ok(Option::<Raw>::deserialize(d)?.and_then(|raw| match raw {
                Raw::Number(_) | Raw::Text(_) => T::read_named(raw).ok(),
                _ => None,
            }));
        }
        let raw = Option::<serde_json::Value>::deserialize(d)?;
        Ok(raw.and_then(|value| match value {
            serde_json::Value::String(word) => Some(Named::from_word(&word)),
            _ => None,
        }))
    }
}

/// An `Option<T>` the node writes as `""` when `None` (a `#[serde(default)] String` field it always wrote): `""` reads
/// back as `None`, any other string as `T` reads it. A value is its number in the numbered form, `None` still `""`.
pub(crate) mod or_empty {
    use super::{Deserialize, IntoDeserializer, Num, Numbered, Raw, Serialize, observe_names};

    pub fn serialize<T: Numbered, S: serde::Serializer>(
        value: &Option<T>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) if observe_names::writing() => Num(value).serialize(s),
            Some(value) => value.serialize(s),
            None => s.serialize_str(""),
        }
    }

    pub fn deserialize<'de, T, D>(d: D) -> Result<Option<T>, D::Error>
    where
        T: Numbered,
        D: serde::Deserializer<'de>,
    {
        if observe_names::reading() {
            return match Raw::deserialize(d)? {
                Raw::Text(text) if text.is_empty() => Ok(None),
                raw => T::read_numbered(raw).map(Some).map_err(serde::de::Error::custom),
            };
        }
        let text = String::deserialize(d)?;
        if text.is_empty() {
            return Ok(None);
        }
        let read: Result<T, serde::de::value::Error> = T::deserialize(text.into_deserializer());
        read.map(Some).map_err(serde::de::Error::custom)
    }
}

/// **A row's ACCOUNT LABEL as the node wrote it** (`Option<AccountLabel>`; absent = the default account): written
/// through `AccountLabel`'s `Display` (the projection's `ToString`), read by `parse_wire_account`, and a label this
/// build's grammar refuses (a newer node's) KEPT AS ITSELF (`crate::wire::account_label`'s rule), so it is never read
/// as the default account and re-encodes to the bytes it came in. A value that is not a string is the decode error a
/// `String` made. In the numbered form a label is its word's number, `0` the default account.
pub(crate) mod label_kept {
    use super::{
        AccountLabel, Deserialize, Raw, Symbol, label_number, observe_names, parse_wire_account,
    };

    /// A label's text as a peer wrote it.
    fn read_label(text: &str) -> AccountLabel {
        parse_wire_account(text).unwrap_or_else(|_| AccountLabel::Named(Symbol::new(text)))
    }

    pub fn serialize<S: serde::Serializer>(
        label: &Option<AccountLabel>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match label {
            Some(label) if observe_names::writing() => s.serialize_u32(label_number(label)),
            Some(label) => s.collect_str(label),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<AccountLabel>, D::Error> {
        if observe_names::reading() {
            return Option::<Raw>::deserialize(d)?
                .map(|raw| match raw {
                    Raw::Number(0) => Ok(AccountLabel::Default),
                    Raw::Number(n) => observe_names::declared_word(n).map(|word| read_label(&word)),
                    Raw::Text(text) => Ok(read_label(&text)),
                    other => Err(other.unread("an account label")),
                })
                .transpose()
                .map_err(serde::de::Error::custom);
        }
        Ok(Option::<String>::deserialize(d)?.map(|text| read_label(&text)))
    }
}

/// Whether a label [`label_kept`] read is one this build's grammar refuses, kept as itself.
#[must_use]
pub fn label_unreadable(label: &AccountLabel) -> bool {
    label.text().is_some_and(|text| parse_wire_account(text).is_err())
}

/// An `Option<Asset>` that crosses as its WORD, `""` when unstated (`vike_model::asset_stated`), and as its number in
/// the numbered form; a word no `Asset` holds reads as unstated.
pub(crate) mod asset_stated {
    use super::{Asset, Deserialize, Numbered, Raw, observe_names};

    pub fn serialize<S: serde::Serializer>(asset: &Option<Asset>, s: S) -> Result<S::Ok, S::Error> {
        match asset {
            Some(asset) if observe_names::writing() => asset.write_numbered(s),
            _ => vike_model::asset_stated::serialize(asset, s),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Asset>, D::Error> {
        if observe_names::reading() {
            return Ok(match Raw::deserialize(d)? {
                raw @ Raw::Number(_) => Asset::read_numbered(raw).ok(),
                Raw::Text(word) => Asset::from_word(&word),
                _ => None,
            });
        }
        vike_model::asset_stated::deserialize(d)
    }
}

/// **An observe row's ORDER KEY**: its text through the table a scope names (`with_order_table`: the node frames a
/// snapshot inside its core's table), and, outside every scope, through the READER's one table
/// (`crate::observe_decode::reader_sessions`): a process that reads frames holds every key of theirs in that table, so
/// an edge that prints a frame (`vike-trader`'s `--json`, the MCP's JSON) writes the very text the node wrote. The bytes
/// are the `String`'s (the observe typed-wire spec's option (a)). In the numbered form the scope is a lease's
/// (`crate::observe_names`): one of OUR keys writes the numbers the trade lease writes (its session row declared once),
/// and a FOREIGN one its text, which crosses once a connection either way, so a declaration of it would add a number and
/// an entry for nothing.
pub(crate) mod order_key {
    use super::{OrderIdKey, observe_names, order_table_in_scope, with_order_table};
    use serde::{Deserialize, Serialize};
    use vike_model::orders::client_id::{OrderIdSuffix, lease_read};

    pub fn serialize<S: serde::Serializer>(key: &OrderIdKey, s: S) -> Result<S::Ok, S::Error> {
        if let Some(table) = order_table_in_scope() {
            if observe_names::writing() && !key.is_ours() {
                return s.serialize_str(table.render(*key).as_str());
            }
            return key.serialize(s);
        }
        with_order_table(&crate::observe_decode::reader_sessions(), || key.serialize(s))
    }

    /// A key as the numbered form writes it: its sender's numbers, or a foreign id's text, read in place (an untagged
    /// enum would buffer a copy of every key first, and of a text twice).
    struct Numbered;

    impl<'de> serde::de::Visitor<'de> for Numbered {
        type Value = OrderIdKey;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an order id's text or its sender's five numbers")
        }

        fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<OrderIdKey, E> {
            Ok(match text {
                "" => OrderIdKey::EMPTY,
                text => crate::observe_decode::reader_sessions().parse(text),
            })
        }

        fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<OrderIdKey, E> {
            match std::str::from_utf8(bytes) {
                Ok(text) => self.visit_str(text),
                Err(_) => Err(E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self)),
            }
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<OrderIdKey, A::Error> {
            use serde::de::Error;
            let session: u32 =
                seq.next_element()?.ok_or_else(|| A::Error::invalid_length(0, &self))?;
            let number: u64 =
                seq.next_element()?.ok_or_else(|| A::Error::invalid_length(1, &self))?;
            let intent: u8 =
                seq.next_element()?.ok_or_else(|| A::Error::invalid_length(2, &self))?;
            let role: u8 = seq.next_element()?.ok_or_else(|| A::Error::invalid_length(3, &self))?;
            let generation: u8 =
                seq.next_element()?.ok_or_else(|| A::Error::invalid_length(4, &self))?;
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(A::Error::invalid_length(6, &self));
            }
            lease_read(session, number, OrderIdSuffix { intent, role, generation })
                .map_err(A::Error::custom)
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<OrderIdKey, D::Error> {
        if observe_names::reading() {
            return d.deserialize_any(Numbered);
        }
        if order_table_in_scope().is_some() {
            return OrderIdKey::deserialize(d);
        }
        with_order_table(&crate::observe_decode::reader_sessions(), || OrderIdKey::deserialize(d))
    }
}

/// [`order_key`] for an `Option` (absent when `None`, written only when present).
pub(crate) mod order_key_option {
    use super::OrderIdKey;
    use serde::Deserialize;

    pub fn serialize<S: serde::Serializer>(
        key: &Option<OrderIdKey>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match key {
            Some(key) => super::order_key::serialize(key, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<OrderIdKey>, D::Error> {
        #[derive(Deserialize)]
        struct Key(#[serde(with = "super::order_key")] OrderIdKey);
        Ok(Option::<Key>::deserialize(d)?.map(|Key(key)| key))
    }
}

/// The two-character ACCOUNT CODE of decision 0270 as its word; a word the model cannot read is not said (`None`), as
/// the decode read it when the field was a `String`. Its base36 value in the numbered form.
pub(crate) mod account_code_word {
    use super::{Deserialize, OrderClientIdAccountCode, Raw, observe_names};

    pub fn serialize<S: serde::Serializer>(
        code: &Option<OrderClientIdAccountCode>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match code {
            Some(code) if observe_names::writing() => s.serialize_u16(code.number().unwrap_or(0)),
            Some(code) => s.serialize_str(code.as_str()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<OrderClientIdAccountCode>, D::Error> {
        if observe_names::reading() {
            return Ok(Option::<Raw>::deserialize(d)?.and_then(|raw| match raw {
                Raw::Number(n) => i64::try_from(n)
                    .ok()
                    .filter(|n| *n <= OrderClientIdAccountCode::MAX_ID)
                    .map(OrderClientIdAccountCode::of_id),
                Raw::Text(word) => OrderClientIdAccountCode::parse(&word),
                _ => None,
            }));
        }
        Ok(Option::<String>::deserialize(d)?
            .and_then(|word| OrderClientIdAccountCode::parse(&word)))
    }
}

/// The four-character STRATEGY CODE of decision 0270 as its word, read as [`account_code_word`] reads its code; its
/// base36 value in the numbered form.
pub(crate) mod strategy_code_word {
    use super::{Deserialize, OrderClientIdStrategyCode, Raw, observe_names};

    pub fn serialize<S: serde::Serializer>(
        code: &Option<OrderClientIdStrategyCode>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match code {
            Some(code) if observe_names::writing() => s.serialize_i64(code.id()),
            Some(code) => s.serialize_str(code.as_str()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<OrderClientIdStrategyCode>, D::Error> {
        if observe_names::reading() {
            return Ok(Option::<Raw>::deserialize(d)?.and_then(|raw| match raw {
                Raw::Number(n) => i64::try_from(n).ok().and_then(OrderClientIdStrategyCode::new),
                Raw::Text(word) => OrderClientIdStrategyCode::parse(&word),
                _ => None,
            }));
        }
        Ok(Option::<String>::deserialize(d)?
            .and_then(|word| OrderClientIdStrategyCode::parse(&word)))
    }
}

/// **A value of an enum of ours as its PLACE** (`vike_model::lease_codes`): a unit variant is its index in the enum's
/// declaration, a variant with data `[place, payload]`, the payload as the variant's own serde writes it; read back
/// through the derive's own variant list, so no table is spelled here. ⚠ A place is for good: an enum whose place
/// crosses this wire APPENDS a variant, never inserts or reorders one (`crate::wire`'s tests pin every place:
/// `every_place_of_a_trading_status_is_pinned`, `every_place_of_a_group_note_is_pinned`).
struct Place<T>(T);

impl<T: Serialize> LeaseCoded for Place<T> {
    fn derived_serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de, T: Deserialize<'de>> LeaseCodedRead<'de> for Place<T> {
    fn derived_deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d).map(Place)
    }
}

impl<T: Serialize> Serialize for Place<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize_coded(self, s)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Place<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        deserialize_coded(d)
    }
}

/// `value`'s place, whatever data its variant carries.
fn place_of<T: Serialize>(value: &T) -> Option<u64> {
    match serde_json::to_value(Place(value)).ok()? {
        serde_json::Value::Array(pair) => pair.first()?.as_u64(),
        bare => bare.as_u64(),
    }
}

/// The unit variant at `place`: `None` for a place this build does not declare, and for a variant that carries data.
fn of_place<T: serde::de::DeserializeOwned>(place: u64) -> Option<T> {
    serde_json::from_value::<Place<T>>(place.into()).ok().map(|place| place.0)
}

/// **A trading status in the numbered form** ([`status_numbered`]): its route an account's two numbers, its state its
/// word's number (as `crate::wire::VenueBlockWire::trading_state`), and its cause the three numbers the strategy ABI
/// carries (`crates/vike-rust-strategy/src/abi.rs`'s `TradingStatusAbi`): the cause's place (the sandbox pipe's index,
/// `crates/vike-tradehub-core/src/remote_strategy/protocol/codes.rs`'s `TradingStatusCause` form; the ABI's code less
/// one), the place of the reason an account does not run, and an arming's block as [`block_word`] writes it.
#[derive(Serialize, Deserialize)]
struct StatusNumbered {
    /// `[venue code, label number]` (`0` the default account); absent for no route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<(u8, u32)>,
    #[serde(with = "numbered")]
    state: TradingState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cause: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    not_running: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "block_word")]
    block: Option<ArmingBlock>,
    since_ms: i64,
}

impl StatusNumbered {
    fn of(status: &TradingStatus) -> Self {
        let cause = status.cause();
        let reason = match cause {
            Some(TradingStatusCause::AccountNotRunning(reason)) => Some(reason),
            _ => None,
        };
        StatusNumbered {
            route: status
                .route()
                .map(|route| (observe_names::venue_code(route.venue), label_number(&route.label))),
            state: status.state(),
            cause: cause.as_ref().and_then(place_of),
            not_running: reason.as_ref().and_then(place_of),
            block: match reason {
                Some(NotRunningReason::Arming(block)) => Some(block.block()),
                _ => None,
            },
            since_ms: status.since_ms(),
        }
    }

    /// The status these numbers say, read as the model reads its words: a route this build cannot name is no route; a
    /// cause or a reason it does not declare, and a block the account runs under, is `TradingStatusCause::Unknown` at
    /// the state said; a cause off its step, or none at a step that is not `Active`, is `None` (not said).
    fn status(self) -> Option<TradingStatus> {
        let route = self.route.and_then(|(venue, label)| {
            let venue = Venue::from_word(&observe_names::venue_word(venue.into()).ok()?)?;
            let label = match label {
                0 => AccountLabel::Default,
                n => AccountLabel::parse(&observe_names::declared_word(n.into()).ok()?).ok()?,
            };
            Some(AccountRef { venue, label })
        });
        let Some(place) = self.cause else {
            return (self.state == TradingState::Active)
                .then(|| TradingStatus::active(route, self.since_ms));
        };
        let said = match (self.not_running, self.block) {
            (None, None) => of_place(place),
            (Some(reason), None) => of_place(reason).map(TradingStatusCause::AccountNotRunning),
            (Some(reason), Some(block)) => NotRunningBlock::try_from(block)
                .ok()
                .map(NotRunningReason::Arming)
                .filter(|arming| place_of(arming) == Some(reason))
                .map(TradingStatusCause::AccountNotRunning),
            (None, Some(_)) => None,
        };
        // A cause is read only at the place it was said at.
        let cause = said
            .filter(|cause| place_of(cause) == Some(place))
            .unwrap_or(TradingStatusCause::Unknown);
        TradingStatus::new(route, self.state, cause, self.since_ms)
    }
}

/// **A venue block's trading status** (`crate::wire::VenueBlockWire::trading_status`): [`StatusNumbered`] in the
/// numbered form, the model's own serde (its words) everywhere else. A READING in both: a status this build cannot
/// read (a shape it does not know, a cause off its step) is not said, never a failed frame, and a cause it cannot name
/// keeps its state (`crate::wire`'s `status_or_not_said`).
pub(crate) mod status_numbered {
    use super::{StatusNumbered, TradingStatus, observe_names};
    use serde::{Deserialize, Serialize};

    pub fn serialize<S: serde::Serializer>(
        status: &Option<TradingStatus>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match status {
            Some(status) if observe_names::writing() => {
                s.serialize_some(&StatusNumbered::of(status))
            }
            _ => status.serialize(s),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<TradingStatus>, D::Error> {
        if observe_names::reading() {
            let raw = Option::<serde_json::Value>::deserialize(d)?;
            return Ok(raw
                .and_then(|value| serde_json::from_value::<StatusNumbered>(value).ok()?.status()));
        }
        super::super::status_or_not_said(d)
    }
}

/// A group note's leg in the numbered form: one of OUR ids as its key (the lease's numbers, as [`order_key`] writes
/// an order's), any other id as its text.
struct Leg(OrderClientId);

impl Serialize for Leg {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // `lookup`, never `parse`: a leg nobody minted adds no row to the node's table. The key only where it renders
        // the very text, which is what the reader puts back.
        let ours = order_table_in_scope().and_then(|table| {
            let key = table.lookup(self.0.as_str())?;
            (key.is_ours() && table.render(key) == self.0).then_some(key)
        });
        match ours {
            Some(key) => key.serialize(s),
            None => self.0.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Leg {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Read {
            Text(OrderClientId),
            Key(OrderIdKey),
        }
        Ok(Leg(match Read::deserialize(d)? {
            Read::Text(text) => text,
            Read::Key(key) => crate::observe_decode::reader_sessions().render(key),
        }))
    }
}

/// **A group note in the numbered form** ([`notes_numbered`]): its group and its verdict their places ([`Place`]), a
/// whole refusal's cause `[place, params]`, its venue its code and each leg its key ([`Leg`]). A refusal's params stay
/// the refusal's own serde: an account or an id the sender wrote, and the words of a rule another crate states, which
/// are text at their source until that rule has a catalog of its own (`crate::wire`'s tests' `OBSERVE_TEXT_DEBT`).
#[derive(Serialize, Deserialize)]
struct NoteNumbered {
    sequence: u64,
    group: Place<OrderGroupKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verdict: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refusal: Option<Place<RefusalOrderGroup>>,
    #[serde(with = "numbered")]
    venue: Named<Venue>,
    legs: Vec<Leg>,
}

impl NoteNumbered {
    fn of(note: &OrderGroupNote) -> Self {
        NoteNumbered {
            sequence: note.sequence,
            group: Place(note.group),
            verdict: place_of(&note.verdict),
            refusal: match &note.verdict {
                OrderGroupVerdict::RefusedWhole { refusal } => Some(Place(refusal.clone())),
                OrderGroupVerdict::LegHeld => None,
            },
            venue: Named::Known(note.venue),
            legs: note.legs.iter().cloned().map(Leg).collect(),
        }
    }

    /// The note these numbers say; `None` for one this build cannot read (a verdict or a venue it does not know).
    fn note(self) -> Option<OrderGroupNote> {
        let place = self.verdict?;
        let verdict = match self.refusal {
            Some(Place(refusal)) => OrderGroupVerdict::RefusedWhole { refusal },
            None => of_place(place)?,
        };
        let Named::Known(venue) = self.venue else { return None };
        // A verdict is read only at the place it was said at.
        (place_of(&verdict) == Some(place)).then(|| OrderGroupNote {
            sequence: self.sequence,
            group: self.group.0,
            verdict,
            venue,
            legs: self.legs.into_iter().map(|Leg(leg)| leg).collect(),
        })
    }
}

/// **The core's group notes** (`crate::wire::CoreSnapshotWire::group_notes`): each a [`NoteNumbered`] in the numbered
/// form, the model's own serde (its words) everywhere else. A READING in both: a note this build cannot read is left
/// out, never a failed frame (`crate::wire`'s `notes_or_not_said`).
pub(crate) mod notes_numbered {
    use super::{NoteNumbered, OrderGroupNote, observe_names};
    use serde::Serialize;

    pub fn serialize<S: serde::Serializer>(
        notes: &Option<Vec<OrderGroupNote>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match notes {
            Some(notes) if observe_names::writing() => {
                s.collect_seq(notes.iter().map(NoteNumbered::of))
            }
            _ => notes.serialize(s),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<OrderGroupNote>>, D::Error> {
        if observe_names::reading() {
            let notes = super::super::notes_or_not_said::<D, NoteNumbered>(d)?;
            return Ok(
                notes.map(|notes| notes.into_iter().filter_map(NoteNumbered::note).collect())
            );
        }
        super::super::notes_or_not_said(d)
    }
}
