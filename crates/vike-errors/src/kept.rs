//! [`KeptError`]: an [`ErrorCode`] that keeps its own words, for a value that is collected or held before it is
//! written.
//!
//! An `ErrorCode`'s texts and carried codes are handles into this process's bounded tables
//! (`crates/vike-errors/src/interned.rs`), so a reply or a store job that builds many rows before it writes them, or a
//! row held while a write is retried, writes `<evicted>` for the early ones once enough newer texts were made. A
//! `KeptError` reads them when it is made and holds them by value. Its serde bytes are the `ErrorCode`'s, byte for
//! byte, and it reads through the `ErrorCode`'s own checks (it reads an `ErrorCode` and keeps it at once), so
//! [`crate::error_or_none`] reads one too. Like the `ErrorCode`, it has no serde of its own: a field that holds one is
//! written and read through [`crate::code_serde`].

use serde::Serialize;

use crate::interned::EVICTED_TEXT;
use crate::{EnumCode, ErrorCode, ErrorId, ParamValue, Producer};

/// An error with its words kept by value (the module doc): what a row that is collected or held carries in place of
/// an [`ErrorCode`]. On a serde wire it is the `ErrorCode`'s `{"id": <u64>, "params": [..]}`. `Hash` agrees with its
/// `Eq` (a float by its bits), so a row that carries one can key a map.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeptError {
    id: ErrorId,
    params: Vec<KeptParam>,
    /// The producer whose catalog words it (`ErrorCode::producer`).
    from: Option<Producer>,
}

/// Its bytes are an [`ErrorCode`]'s, byte for byte (the module doc), so its schema is a reference to that one.
#[cfg(feature = "ws-schema")]
impl schemars::JsonSchema for KeptError {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "KeptError".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<ErrorCode>()
    }
}

/// One of a [`KeptError`]'s params: a [`ParamValue`] in its serde shape, a text, an identity's name, a carried error
/// and a list by value. A reader sees it through [`KeptError::params`]; a `KeptError` is still made only from an [`ErrorCode`], so
/// no param list goes around `error_enum!`'s gate.
// Its serde is a `ParamValue`'s, a readable form by this derive (the inherent `KeptParam::serialize`), a binary one
// by `crates/vike-errors/src/param_wire.rs`.
#[derive(Debug, Clone, Serialize)]
#[serde(remote = "Self", rename = "ParamValue", rename_all = "lowercase")]
pub enum KeptParam {
    /// [`ParamValue::Int`].
    Int(i64),
    /// [`ParamValue::Uint`].
    Uint(u64),
    /// [`ParamValue::Float`].
    Float(f64),
    /// [`ParamValue::Venue`]'s code.
    Venue(u8),
    /// [`ParamValue::Text`]'s text.
    Text(Box<str>),
    /// [`ParamValue::Error`]'s carried error.
    #[serde(serialize_with = "KeptError::write_wire")]
    Error(Box<KeptError>),
    /// [`ParamValue::List`]'s items and whether it was cut short.
    List {
        /// The items, each a param of its own kind.
        items: Box<[KeptParam]>,
        /// The list held more items than it kept (`crate::LIST_MORE`).
        #[serde(skip_serializing_if = "crate::interned::is_false")]
        more: bool,
    },
    /// [`ParamValue::Symbol`]'s name.
    Symbol(Box<str>),
    /// [`ParamValue::Account`]'s word.
    Account(Box<str>),
    /// [`ParamValue::Mount`]'s name.
    Mount(Box<str>),
    /// [`ParamValue::Order`]'s client id.
    Order(Box<str>),
    /// [`ParamValue::Enum`]'s code.
    Enum(EnumCode),
}

/// Hashed as it compares ([`KeptParam`]'s `Eq`): a float by its bits.
impl core::hash::Hash for KeptParam {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
        match self {
            KeptParam::Int(n) => n.hash(state),
            KeptParam::Uint(n) => n.hash(state),
            KeptParam::Float(n) => n.to_bits().hash(state),
            KeptParam::Venue(code) => code.hash(state),
            KeptParam::Text(text)
            | KeptParam::Symbol(text)
            | KeptParam::Account(text)
            | KeptParam::Mount(text)
            | KeptParam::Order(text) => text.hash(state),
            KeptParam::Error(inner) => inner.hash(state),
            KeptParam::Enum(code) => code.hash(state),
            KeptParam::List { items, more } => {
                items.hash(state);
                more.hash(state);
            }
        }
    }
}

/// Equality as [`ParamValue`]'s: BITWISE on a float, so a [`KeptError`] is `Eq` as an [`ErrorCode`] is, and a row
/// that carries one keeps its `Eq`.
impl PartialEq for KeptParam {
    fn eq(&self, other: &Self) -> bool {
        use KeptParam::{Account, Enum, Error, Float, Int, List, Mount, Order, Symbol, Text};
        use KeptParam::{Uint, Venue};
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
            (List { items: a, more: x }, List { items: b, more: y }) => a == b && x == y,
            (Enum(a), Enum(b)) => a == b,
            _ => false,
        }
    }
}
impl Eq for KeptParam {}

impl From<ErrorCode> for KeptError {
    /// `code` with its words read now. A handle whose entry is already gone keeps what every encoding writes for it
    /// (`TextId::written`, `NestedError::written`).
    fn from(code: ErrorCode) -> Self {
        KeptError {
            id: code.id,
            params: code.params().iter().map(KeptParam::of).collect(),
            from: code.producer(),
        }
    }
}

impl KeptParam {
    /// `param` with its words read now ([`KeptError::from`]).
    fn of(param: &ParamValue) -> Self {
        match *param {
            ParamValue::Int(n) => KeptParam::Int(n),
            ParamValue::Uint(n) => KeptParam::Uint(n),
            ParamValue::Float(n) => KeptParam::Float(n),
            ParamValue::Venue(code) => KeptParam::Venue(code),
            ParamValue::Text(text) => KeptParam::Text(Box::from(&*text.written())),
            ParamValue::Symbol(name) => KeptParam::Symbol(Box::from(&*name.written())),
            ParamValue::Account(word) => KeptParam::Account(Box::from(&*word.written())),
            ParamValue::Mount(name) => KeptParam::Mount(Box::from(&*name.written())),
            ParamValue::Order(id) => KeptParam::Order(Box::from(&*id.written())),
            ParamValue::Enum(code) => KeptParam::Enum(code),
            ParamValue::Error(inner) => {
                KeptParam::Error(Box::new(KeptError::from(inner.written())))
            }
            ParamValue::List(list) => {
                let (items, more) = list.written();
                KeptParam::List { items: items.iter().map(KeptParam::of).collect(), more }
            }
        }
    }

    /// It with its text put through `cut` ([`KeptError::cut`]).
    fn cut(&self, cut: &impl Fn(&str) -> String) -> Self {
        match self {
            KeptParam::Text(text) => KeptParam::Text(cut(text).into()),
            KeptParam::Error(inner) => KeptParam::Error(Box::new(inner.cut(cut))),
            KeptParam::List { items, more } => KeptParam::List {
                items: items.iter().map(|item| item.cut(cut)).collect(),
                more: *more,
            },
            other => other.clone(),
        }
    }

    /// A live param of these words, interned now ([`KeptError::code`]).
    fn param(&self) -> ParamValue {
        match self {
            KeptParam::Int(n) => ParamValue::Int(*n),
            KeptParam::Uint(n) => ParamValue::Uint(*n),
            KeptParam::Float(n) => ParamValue::Float(*n),
            KeptParam::Venue(code) => ParamValue::Venue(*code),
            KeptParam::Text(text) => ParamValue::text(text),
            KeptParam::Symbol(name) => ParamValue::symbol(name),
            KeptParam::Account(word) => ParamValue::account(word),
            KeptParam::Mount(name) => ParamValue::mount(name),
            KeptParam::Order(id) => ParamValue::order(id),
            KeptParam::Enum(code) => ParamValue::Enum(*code),
            KeptParam::Error(inner) => ParamValue::error(inner.code()),
            KeptParam::List { items, more } => {
                let items: Vec<ParamValue> = items.iter().map(KeptParam::param).collect();
                // a KeptError is only ever made from an ErrorCode, so its list is one the kind takes
                ParamValue::list(&items, *more).unwrap_or_else(|| ParamValue::text(EVICTED_TEXT))
            }
        }
    }
}

impl KeptError {
    /// The id's number.
    #[must_use]
    pub fn id(&self) -> ErrorId {
        self.id
    }

    /// The params, in the declaring variant's field order, read-only.
    #[must_use]
    pub fn params(&self) -> &[KeptParam] {
        &self.params
    }

    /// `code`'s words written over these, read now, in the params' own allocation: what a value written over at every
    /// repeat keeps (a count of repeated denials, `vike_core`'s `DenialStreak`), so a code of figures alone allocates
    /// nothing once the first has sized it. Equal to `*self = KeptError::from(code)`.
    pub fn assign(&mut self, code: ErrorCode) {
        self.id = code.id;
        self.from = code.producer();
        self.params.clear();
        self.params.extend(code.params().iter().map(KeptParam::of));
    }

    /// The producer whose catalog words it (`ErrorCode::producer`).
    #[must_use]
    pub fn producer(&self) -> Option<Producer> {
        self.from
    }

    /// These words with each text param put through `cut` (a carried error's and a list's text items too, at any
    /// depth); every other param, the id and the producer as they are. A kit method, so a hub that caps what it
    /// relays (the gatewayhub's lease, `crates/vike-gatewayhub/src/server/trade.rs`) maps a code to a code and builds
    /// none by hand.
    #[must_use]
    pub fn cut(&self, cut: &impl Fn(&str) -> String) -> KeptError {
        KeptError {
            id: self.id,
            params: self.params.iter().map(|param| param.cut(cut)).collect(),
            from: self.from,
        }
    }

    /// Its wire form, the `ErrorCode`'s own fields and rule (`crate::write_code_fields`), so a kept code writes its
    /// live code's bytes.
    pub(crate) fn write_wire<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        crate::write_code_fields(serializer, self.id, &self.params, self.from)
    }

    /// A live [`ErrorCode`] of these words, interned now: what a screen or an encoder that takes an `ErrorCode` reads.
    /// Use it at once (the module doc); the `KeptError` stays the value that is held.
    #[must_use]
    pub fn code(&self) -> ErrorCode {
        let params: Vec<ParamValue> = self.params.iter().map(KeptParam::param).collect();
        // a KeptError is only ever made from an ErrorCode, so it never holds more than MAX_PARAMS
        let code = ErrorCode::new(self.id, &params).unwrap_or(crate::interned::EVICTED_ERROR);
        match self.from {
            Some(from) => code.stamped(from),
            None => code,
        }
    }
}
