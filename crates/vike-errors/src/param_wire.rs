//! **A param's KIND crosses a binary wire as its code** (the owner's rule of 2026-12-02: our wires carry numbers):
//! a [`ParamValue`] (and a [`KeptParam`], its bytes) is `[code, value]` in a binary form (msgpack, serde's
//! `is_human_readable` false) and the one-key object named by its kind in a readable one (JSON: `{"int": -5}`, the
//! page's schema, the goldens), byte for byte what it was.
//!
//! The code is the kind's place in [`KINDS`], for good: a kind is APPENDED, never moved or reused (a new kind is a
//! reader step anyway: `crate`'s `ParamValue` doc). The reader takes either form in either format, a code or a
//! name: an older peer's named map in msgpack, and a value serde buffered (an untagged reader, `crate::error_or_none`,
//! reports itself human-readable whatever bytes it holds).

use core::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::code_serde::WireWrite;
use crate::interned::NestedRead;
use crate::{EnumCode, KeptParam, ListId, ParamValue, TextId};

/// Every kind's name, its code its place here: append only.
pub const KINDS: [&str; 12] = [
    "int", "uint", "float", "venue", "text", "error", "list", "symbol", "account", "mount",
    "order", "enum",
];

/// The code of the kind named `name`.
fn code_of_name(name: &str) -> Option<u8> {
    KINDS.iter().position(|kind| *kind == name).and_then(|at| u8::try_from(at).ok())
}

impl ParamValue {
    /// Its kind's code ([`KINDS`]).
    const fn kind_code(&self) -> u8 {
        match self {
            ParamValue::Int(_) => 0,
            ParamValue::Uint(_) => 1,
            ParamValue::Float(_) => 2,
            ParamValue::Venue(_) => 3,
            ParamValue::Text(_) => 4,
            ParamValue::Error(_) => 5,
            ParamValue::List(_) => 6,
            ParamValue::Symbol(_) => 7,
            ParamValue::Account(_) => 8,
            ParamValue::Mount(_) => 9,
            ParamValue::Order(_) => 10,
            ParamValue::Enum(_) => 11,
        }
    }
}

/// `[code, value]`.
fn pair<S: Serializer, V: Serialize + ?Sized>(
    s: S,
    code: u8,
    value: &V,
) -> Result<S::Ok, S::Error> {
    let mut pair = s.serialize_tuple(2)?;
    pair.serialize_element(&code)?;
    pair.serialize_element(value)?;
    pair.end()
}

impl Serialize for ParamValue {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return ParamValue::serialize(self, s);
        }
        let code = self.kind_code();
        match self {
            ParamValue::Int(n) => pair(s, code, n),
            ParamValue::Uint(n) => pair(s, code, n),
            ParamValue::Float(n) => pair(s, code, n),
            ParamValue::Venue(n) => pair(s, code, n),
            ParamValue::Text(text)
            | ParamValue::Symbol(text)
            | ParamValue::Account(text)
            | ParamValue::Mount(text)
            | ParamValue::Order(text) => pair(s, code, text),
            ParamValue::Error(inner) => pair(s, code, &WireWrite(&inner.written())),
            ParamValue::List(list) => pair(s, code, list),
            ParamValue::Enum(value) => pair(s, code, value),
        }
    }
}

impl<'de> Deserialize<'de> for ParamValue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(ParamVisitor)
    }
}

/// Either form, a code or a name: `[code, value]`, or a one-key map keyed by a name (or a code).
struct ParamVisitor;

/// A kind's key: a name or a code.
struct KindKey(u8);

impl<'de> Deserialize<'de> for KindKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Key;
        impl Visitor<'_> for Key {
            type Value = KindKey;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a param kind's name or code")
            }
            fn visit_u64<E: de::Error>(self, code: u64) -> Result<KindKey, E> {
                u8::try_from(code)
                    .ok()
                    .filter(|code| usize::from(*code) < KINDS.len())
                    .map(KindKey)
                    .ok_or_else(|| E::custom(format_args!("no param kind has the code {code}")))
            }
            fn visit_str<E: de::Error>(self, name: &str) -> Result<KindKey, E> {
                code_of_name(name).map(KindKey).ok_or_else(|| E::unknown_variant(name, &KINDS))
            }
            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<KindKey, E> {
                let name = core::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(name)
            }
        }
        d.deserialize_any(Key)
    }
}

/// Reads the value of the kind coded `code` with `next`, the format's reader of one value.
macro_rules! read_kind {
    ($code:expr, $next:ident, $e:ty) => {
        match $code {
            0 => ParamValue::Int($next!(i64)),
            1 => ParamValue::Uint($next!(u64)),
            2 => ParamValue::Float($next!(f64)),
            3 => ParamValue::Venue($next!(u8)),
            4 => ParamValue::Text($next!(TextId)),
            5 => ParamValue::Error($next!(NestedRead).0),
            6 => ParamValue::List($next!(ListId)),
            7 => ParamValue::Symbol($next!(TextId)),
            8 => ParamValue::Account($next!(TextId)),
            9 => ParamValue::Mount($next!(TextId)),
            10 => ParamValue::Order($next!(TextId)),
            11 => ParamValue::Enum($next!(EnumCode)),
            other => {
                return Err(<$e as de::Error>::custom(format_args!(
                    "no param kind has the code {other}"
                )))
            }
        }
    };
}

impl<'de> Visitor<'de> for ParamVisitor {
    type Value = ParamValue;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a param: [code, value] or {kind: value}")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ParamValue, A::Error> {
        let KindKey(code) =
            seq.next_element()?.ok_or_else(|| de::Error::invalid_length(0, &self))?;
        macro_rules! next {
            ($t:ty) => {
                seq.next_element::<$t>()?.ok_or_else(|| de::Error::invalid_length(1, &self))?
            };
        }
        Ok(read_kind!(code, next, A::Error))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ParamValue, A::Error> {
        let key: Option<KindKey> = map.next_key()?;
        // not-a-refusal: serde's own words for bytes no build writes; `error_or_none` reads them as no error
        let KindKey(code) = key.ok_or_else(|| de::Error::custom("an empty map names no kind"))?;
        macro_rules! next {
            ($t:ty) => {
                map.next_value::<$t>()?
            };
        }
        Ok(read_kind!(code, next, A::Error))
    }
}

/// A kept list's value, written as a [`ListId`]'s.
struct KeptList<'a> {
    items: &'a [KeptParam],
    more: bool,
}

impl Serialize for KeptList<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut list = s.serialize_struct("List", 1 + usize::from(self.more))?;
        list.serialize_field("items", self.items)?;
        if self.more {
            list.serialize_field("more", &self.more)?;
        } else {
            list.skip_field("more")?;
        }
        list.end()
    }
}

impl Serialize for KeptParam {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return KeptParam::serialize(self, s);
        }
        match self {
            KeptParam::Int(n) => pair(s, 0, n),
            KeptParam::Uint(n) => pair(s, 1, n),
            KeptParam::Float(n) => pair(s, 2, n),
            KeptParam::Venue(n) => pair(s, 3, n),
            KeptParam::Text(text) => pair(s, 4, text),
            KeptParam::Error(inner) => pair(s, 5, &WireWrite(&**inner)),
            KeptParam::List { items, more } => pair(s, 6, &KeptList { items, more: *more }),
            KeptParam::Symbol(text) => pair(s, 7, text),
            KeptParam::Account(text) => pair(s, 8, text),
            KeptParam::Mount(text) => pair(s, 9, text),
            KeptParam::Order(text) => pair(s, 10, text),
            KeptParam::Enum(value) => pair(s, 11, value),
        }
    }
}
