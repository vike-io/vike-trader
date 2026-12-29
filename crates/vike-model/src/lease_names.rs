//! **The names a trade lease NUMBERS** (the owner's rule of 2026-12-02, our wires carry numbers; his «yes do all» of
//! 2026-12-16 for the tradehub ↔ gatewayhub trade lease). Inside a lease scope that numbers names
//! ([`crate::orders::client_id::names_numbered`]: `crate::orders::client_id::with_order_lease_naming`, which the trade
//! lease's halves open with their connection's [`LeaseOut`] or [`LeaseIn`], its keys and names moved into the thread's
//! scope for one frame so a key or a name is noted or read with no lock):
//!
//! - a venue crosses as its roster code ([`crate::Venue::code`]), an order's kind, its lifetime and a fill's liquidity
//!   and position side as their codes (`crate::OrderType::code`, `crate::TimeInForce::code`,
//!   `crate::events::LiquiditySide::code`, `crate::events::PositionSide::code`), an event as its kind's number and its
//!   payload (`crate::events::lease_coded`), and every other enum of our vocabulary on the lease (its frames' own tags
//!   among them) as its variant's place in the enum's declaration, `[place, payload]` for a variant that carries data
//!   ([`serialize_coded`](crate::lease_codes::serialize_coded), opted into by
//!   [`lease_coded_enum!`](crate::lease_coded_enum) or [`coded_result`](crate::lease_codes::coded_result));
//! - a symbol, an account ([`AccountRef`]), an account label ([`AccountLabel`]) and an asset ([`Asset`]) cross as this
//!   CONNECTION's number ([`LeaseName`]): dense from 1 in the order the writer first writes each, declared once in the
//!   lease's declaration ahead of the first frame that uses it (`OrderKeyDeclarations::names`, as the word), turned
//!   back into its typed value once, when the reader takes the declaration in, and a number never declared refuses the
//!   frame. `0` is "no name" where a field may hold none (an empty symbol, an unstated asset, no account label).
//!
//! Outside such a scope (every other wire, the journal, a snapshot, a fixture, and the observe stream's numbered form,
//! whose lease numbers none) every one of them writes and reads its word, byte for byte. The type-level ones are the
//! types' own serde; a [`Symbol`] field opts in with [`symbol`] (its type is `vike_marketdata`'s, below this crate), and a
//! frame's symbol held as text with [`SymbolText`] and the container codecs below.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, DefaultHasher};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use vike_marketdata::Symbol;

use crate::Asset;
use crate::accounts::account_keys::{
    AccountLabel, AccountRef, RESERVED_DEFAULT_LABEL, parse_wire_account,
};
use crate::orders::client_id::{
    MAX_DECLARED_TEXT_BYTES, OrderKeyDeclarations, OrderKeysIn, OrderKeysOut, OrderSessionsRead,
    lease_name_read, lease_name_write, names_numbered,
};

/// **One name a trade lease numbers** (the module doc), as the writer keys it and the reader holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaseName {
    /// An instrument, in the node's engine spelling.
    Symbol(Symbol),
    /// An account (a routing key).
    Account(AccountRef),
    /// An account label (an order's account, the default one included).
    Label(AccountLabel),
    /// An asset or currency code.
    Asset(Asset),
}

impl LeaseName {
    /// The kind byte a declaration carries it under.
    pub(crate) fn kind(self) -> u8 {
        match self {
            LeaseName::Symbol(_) => 1,
            LeaseName::Account(_) => 2,
            LeaseName::Label(_) => 3,
            LeaseName::Asset(_) => 4,
        }
    }

    /// The word a declaration carries.
    pub(crate) fn word(self) -> String {
        match self {
            LeaseName::Symbol(symbol) => symbol.as_str().to_owned(),
            LeaseName::Account(account) => account.word(),
            LeaseName::Label(label) => label.text().unwrap_or(RESERVED_DEFAULT_LABEL).to_owned(),
            LeaseName::Asset(asset) => asset.word().to_owned(),
        }
    }

    /// The name a peer declared as `word` of `kind`, read once (every door its word's type has: a symbol interned and
    /// bounded, an account and a label parsed exactly, an asset held); the words of a protocol violation otherwise.
    pub(crate) fn declared(kind: u8, word: &str) -> Result<LeaseName, String> {
        let name = match kind {
            1 if word.len() <= Symbol::MAX_READ_LEN => Some(LeaseName::Symbol(Symbol::new(word))),
            2 => AccountRef::from_word(word).ok().map(LeaseName::Account),
            3 => parse_wire_account(word).ok().map(LeaseName::Label),
            4 => Asset::from_word(word).map(LeaseName::Asset),
            _ => None,
        };
        // not-a-refusal: a peer program declared a name no reader takes, no person's input
        name.ok_or_else(|| format!("a declared name of kind {kind} no reader takes: {word:?}"))
    }
}

/// The highest name number a writer gives and a reader takes: a reader's names are an array by the peer's number.
const MAX_LEASE_NAMES: u32 = 1 << 20;

/// What a name's number is keyed by at the writer: a hasher with no per-map seed, so a writer is made with no
/// randomness (the names are our own, never a peer's).
type NameNumbers = HashMap<LeaseName, u32, BuildHasherDefault<DefaultHasher>>;

/// **One connection's name WRITER** (the module doc): the number of every name it numbered, and the declarations due
/// before the frame that named them. Lives and dies with its connection.
#[derive(Debug, Default)]
pub struct LeaseNamesOut {
    numbers: NameNumbers,
    /// The last names numbered, newest first: a frame's names repeat frame after frame (a fill's symbol and commission
    /// asset), so most are found here with no hash.
    recent: [Option<(LeaseName, u32)>; 4],
    due: Vec<(u32, u8, String)>,
}

impl LeaseNamesOut {
    /// `name`'s number, the next one when this connection never numbered it (then due, as its word). `Err` for a name
    /// whose word is past the declaration's bound, or past [`MAX_LEASE_NAMES`] names.
    pub(crate) fn number(&mut self, name: LeaseName) -> Result<u32, String> {
        if let Some(&(_, number)) = self.recent.iter().flatten().find(|(held, _)| *held == name) {
            return Ok(number);
        }
        let number = match self.numbers.get(&name) {
            Some(&number) => number,
            None => {
                let word = name.word();
                let number = u32::try_from(self.numbers.len() + 1).unwrap_or(u32::MAX);
                if word.len() > MAX_DECLARED_TEXT_BYTES || number > MAX_LEASE_NAMES {
                    // not-a-refusal: a name past the lease's bounds (a malformed value or a runaway), no person's input
                    return Err(format!(
                        "a name of {} bytes, number {number}, that cannot be declared",
                        word.len()
                    ));
                }
                self.numbers.insert(name, number);
                self.due.push((number, name.kind(), word));
                number
            }
        };
        self.recent.rotate_right(1);
        self.recent[0] = Some((name, number));
        Ok(number)
    }

    /// The names due before the frame that numbered them, taken: the lease's writer declares them ahead of it.
    pub fn take_due(&mut self) -> Vec<(u32, u8, String)> {
        std::mem::take(&mut self.due)
    }
}

/// **One connection's name READER** (the module doc): the peer's declared names, by its number, each already its
/// typed value.
#[derive(Debug, Default)]
pub struct LeaseNamesIn {
    names: Vec<Option<LeaseName>>,
}

impl LeaseNamesIn {
    /// The peer's declared names taken in, each word turned into its typed value here, once; the words of a protocol
    /// violation for one out of bounds or one its kind does not read.
    pub fn take(&mut self, declared: Vec<(u32, u8, String)>) -> Result<(), String> {
        for (peer, kind, word) in declared {
            if peer == 0 || peer > MAX_LEASE_NAMES || word.len() > MAX_DECLARED_TEXT_BYTES {
                // not-a-refusal: a peer program broke the lease's protocol, no person's input
                return Err(format!(
                    "a declared name {peer} of {} bytes out of bounds",
                    word.len()
                ));
            }
            let name = LeaseName::declared(kind, &word)?;
            let at = peer as usize;
            if self.names.len() <= at {
                self.names.resize(at + 1, None);
            }
            self.names[at] = Some(name);
        }
        Ok(())
    }

    /// The name the peer declared as `number`: one array read. A number it never declared is a protocol violation.
    pub(crate) fn name(&self, number: u32) -> Result<LeaseName, String> {
        let declared = usize::try_from(number).ok().and_then(|at| self.names.get(at)).copied();
        // not-a-refusal: a peer program broke the lease's protocol, no person's input
        declared.flatten().ok_or_else(|| format!("a name number {number} that was not declared"))
    }
}

/// **One connection's lease WRITER state**: its order keys and its names, held whole by the lease's writer and moved
/// into the thread's scope for one frame (`crate::orders::client_id::with_order_lease_naming`), so a key and a name
/// are noted with no lock.
#[derive(Debug, Default)]
pub struct LeaseOut {
    pub(crate) keys: OrderKeysOut,
    pub(crate) names: LeaseNamesOut,
}

impl LeaseOut {
    /// What is due before the frame its keys and names were noted for, taken: one declaration.
    pub fn take_due(&mut self) -> OrderKeyDeclarations {
        let mut due = self.keys.take_due();
        due.names = self.names.take_due();
        due
    }
}

/// **One connection's lease READER state**: the peer's declared keys and names, as [`LeaseOut`] is the writer's.
#[derive(Debug, Default)]
pub struct LeaseIn {
    pub(crate) keys: OrderKeysIn,
    pub(crate) names: LeaseNamesIn,
}

impl LeaseIn {
    /// The peer's declaration taken in: its rows and foreign ids into `sessions` and this connection's translation
    /// (`OrderKeysIn::take`), its names here ([`LeaseNamesIn::take`]); the words of a protocol violation otherwise.
    pub fn take(
        &mut self,
        mut declared: OrderKeyDeclarations,
        sessions: &dyn OrderSessionsRead,
    ) -> Result<(), String> {
        let names = std::mem::take(&mut declared.names);
        self.keys.take(declared, sessions)?;
        self.names.take(names)
    }
}

/// **A connection's lease state, as a scope that numbers names holds it** (`crate::orders::client_id::with_order_lease_naming`):
/// a writer's or a reader's.
#[derive(Debug)]
pub enum LeaseState {
    /// A writer's.
    Out(Box<LeaseOut>),
    /// A reader's.
    In(Box<LeaseIn>),
}

/// The words of a number declared as another kind than the field reads.
fn not_a(what: &str, number: u32, name: LeaseName) -> String {
    // not-a-refusal: a peer program numbered a field with another kind's name, no person's input
    format!("name number {number} is {name:?}, not {what}")
}

/// A symbol's number on the lease in scope; `0` for the empty symbol, which is never declared.
pub fn symbol_number(symbol: Symbol) -> Result<u32, String> {
    if symbol.as_str().is_empty() {
        return Ok(0);
    }
    lease_name_write(LeaseName::Symbol(symbol))
}

/// The symbol the peer numbered `number` ([`symbol_number`]'s inverse).
pub fn symbol_of(number: u32) -> Result<Symbol, String> {
    if number == 0 {
        return Ok(Symbol::EMPTY);
    }
    match lease_name_read(number)? {
        LeaseName::Symbol(symbol) => Ok(symbol),
        name => Err(not_a("a symbol", number, name)),
    }
}

/// An account's number on the lease in scope.
pub fn account_number(account: AccountRef) -> Result<u32, String> {
    lease_name_write(LeaseName::Account(account))
}

/// The account the peer numbered `number` ([`account_number`]'s inverse).
pub fn account_of(number: u32) -> Result<AccountRef, String> {
    match lease_name_read(number)? {
        LeaseName::Account(account) => Ok(account),
        name => Err(not_a("an account", number, name)),
    }
}

/// An account label's number on the lease in scope; `0` for none.
pub fn label_number(label: Option<AccountLabel>) -> Result<u32, String> {
    label.map_or(Ok(0), |label| lease_name_write(LeaseName::Label(label)))
}

/// The account label the peer numbered `number` ([`label_number`]'s inverse).
pub fn label_of(number: u32) -> Result<Option<AccountLabel>, String> {
    if number == 0 {
        return Ok(None);
    }
    match lease_name_read(number)? {
        LeaseName::Label(label) => Ok(Some(label)),
        name => Err(not_a("an account label", number, name)),
    }
}

/// An asset's number on the lease in scope; `0` for an unstated one.
pub fn asset_number(asset: Option<Asset>) -> Result<u32, String> {
    asset.map_or(Ok(0), |asset| lease_name_write(LeaseName::Asset(asset)))
}

/// The asset the peer numbered `number` ([`asset_number`]'s inverse).
pub fn asset_of(number: u32) -> Result<Option<Asset>, String> {
    if number == 0 {
        return Ok(None);
    }
    match lease_name_read(number)? {
        LeaseName::Asset(asset) => Ok(Some(asset)),
        name => Err(not_a("an asset", number, name)),
    }
}

/// `number` written as the field's value, or the serializer's error.
pub(crate) fn put<S: Serializer>(number: Result<u32, String>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u32(number.map_err(serde::ser::Error::custom)?)
}

/// A number read and turned into its value by `of`.
pub(crate) fn get<'de, D: Deserializer<'de>, T>(
    d: D,
    of: fn(u32) -> Result<T, String>,
) -> Result<T, D::Error> {
    of(u32::deserialize(d)?).map_err(serde::de::Error::custom)
}

/// A closed set's code read and turned into its member by `from_code` (a code no member holds refused): the reading
/// of a venue, an order's kind and lifetime and a fill's sides on a numbering lease.
pub(crate) fn get_code<'de, D: Deserializer<'de>, T>(
    d: D,
    from_code: fn(u8) -> Option<T>,
    what: &'static str,
) -> Result<T, D::Error> {
    let code = u8::deserialize(d)?;
    from_code(code).ok_or_else(|| {
        serde::de::Error::invalid_value(serde::de::Unexpected::Unsigned(u64::from(code)), &what)
    })
}

/// serde of a [`Symbol`] field (`#[serde(with = "crate::lease_names::symbol")]`): its number on a numbering lease
/// ([`symbol_number`]), its text everywhere else, as `Symbol`'s own serde writes and reads it.
pub mod symbol {
    use super::{Deserialize, Deserializer, Serialize, Serializer, Symbol, get, put};
    use crate::orders::client_id::names_numbered;

    /// Its number in a numbering lease's scope, its text elsewhere.
    pub fn serialize<S: Serializer>(symbol: &Symbol, s: S) -> Result<S::Ok, S::Error> {
        if names_numbered() {
            return put(super::symbol_number(*symbol), s);
        }
        symbol.serialize(s)
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Symbol, D::Error> {
        if names_numbered() {
            return get(d, super::symbol_of);
        }
        Symbol::deserialize(d)
    }
}

/// **A symbol held as TEXT** (a frame's `String` field), written as [`symbol`] writes a [`Symbol`]: its number on a
/// numbering lease (interned there, at the writer), its text elsewhere.
pub struct SymbolText<T>(pub T);

impl<T: AsRef<str>> Serialize for SymbolText<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if names_numbered() {
            return put(symbol_number(Symbol::new(self.0.as_ref())), s);
        }
        s.serialize_str(self.0.as_ref())
    }
}

impl<'de> Deserialize<'de> for SymbolText<String> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if names_numbered() {
            return get(d, symbol_of).map(|symbol| SymbolText(symbol.as_str().to_owned()));
        }
        String::deserialize(d).map(SymbolText)
    }
}

/// serde of a `String` field that holds a symbol ([`SymbolText`]).
pub mod symbol_text {
    use super::{Deserialize, Deserializer, Serialize, Serializer, SymbolText};

    /// [`SymbolText`]'s form.
    pub fn serialize<S: Serializer>(text: &str, s: S) -> Result<S::Ok, S::Error> {
        SymbolText(text).serialize(s)
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        SymbolText::<String>::deserialize(d).map(|text| text.0)
    }
}

/// serde of a `Vec<String>` field of symbols, each as [`SymbolText`].
pub mod symbol_texts {
    use super::{Deserialize, Deserializer, Serializer, SymbolText};

    /// Each as [`SymbolText`].
    pub fn serialize<S: Serializer>(texts: &[String], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(texts.iter().map(SymbolText))
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        Ok(Vec::<SymbolText<String>>::deserialize(d)?.into_iter().map(|text| text.0).collect())
    }
}

/// serde of an `Option<Vec<String>>` field of symbols, each as [`SymbolText`].
pub mod opt_symbol_texts {
    use super::{Deserialize, Deserializer, Serialize, Serializer, SymbolText};

    /// `None`, or each as [`SymbolText`].
    pub fn serialize<S: Serializer>(texts: &Option<Vec<String>>, s: S) -> Result<S::Ok, S::Error> {
        texts.as_ref().map(|texts| texts.iter().map(SymbolText).collect::<Vec<_>>()).serialize(s)
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
        Ok(Option::<Vec<SymbolText<String>>>::deserialize(d)?
            .map(|texts| texts.into_iter().map(|text| text.0).collect()))
    }
}

/// serde of a `Vec<(K, String)>` field whose text is a symbol, as [`SymbolText`].
pub mod keyed_symbol_texts {
    use super::{Deserialize, Deserializer, Serialize, Serializer, SymbolText};

    /// Each pair with its text as [`SymbolText`].
    pub fn serialize<K: Serialize, S: Serializer>(
        pairs: &[(K, String)],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(pairs.iter().map(|(key, text)| (key, SymbolText(text))))
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, K: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<(K, String)>, D::Error> {
        Ok(Vec::<(K, SymbolText<String>)>::deserialize(d)?
            .into_iter()
            .map(|(key, text)| (key, text.0))
            .collect())
    }
}

/// serde of a `Vec<(String, V)>` field whose text is a symbol, as [`SymbolText`].
pub mod symbol_keyed {
    use super::{Deserialize, Deserializer, Serialize, Serializer, SymbolText};

    /// Each pair with its text as [`SymbolText`].
    pub fn serialize<V: Serialize, S: Serializer>(
        pairs: &[(String, V)],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(pairs.iter().map(|(text, value)| (SymbolText(text), value)))
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, V: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<(String, V)>, D::Error> {
        Ok(Vec::<(SymbolText<String>, V)>::deserialize(d)?
            .into_iter()
            .map(|(text, value)| (text.0, value))
            .collect())
    }
}

#[path = "lease_names_tests.rs"]
#[cfg(test)]
mod lease_names_tests;
