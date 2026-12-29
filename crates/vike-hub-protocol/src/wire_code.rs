//! **Numbers on our own wires** (the owner's rule of 2026-12-02: our wires and the journal carry typed NUMBERS; text
//! only at a venue's API, in settings or on a person's display). A value written in a BINARY form (msgpack: serde's
//! `is_human_readable` is `false`, every hub's own body between our processes, `crate::frame`'s `BodyCodec`) carries
//! a CODE where its HUMAN-READABLE form (JSON: what a page reads through the door, what a person reads in a log, the
//! committed goldens) carries its word. So the JSON is byte for byte what it was, and the msgpack our processes
//! exchange carries numbers: `crate::test_support::wire_text`'s probe, which serializes as msgpack does, sees them.
//!
//! - [`coded_enum!`](crate::coded_enum!): an enum's TAG as its code. The binary form is a one-entry map `{code: payload}`, the shape
//!   msgpack gives an enum by name with the name replaced by its code (a unit variant's payload is nil, a newtype's
//!   is its value, a struct variant's its fields by name). The codes are EXPLICIT in the macro's list, so moving a
//!   variant changes no byte; a code is never reused for another variant (a retired variant's code stays out of the
//!   list for good). A reader of this build reads the old name form too (a bare variant name, or a one-entry map keyed
//!   by it), so a frame written before the codes, or a golden decoded as JSON, still reads.
//! - [`vocabulary!`](crate::vocabulary!): a field holding one value of a CLOSED vocabulary (a venue, a bar interval, a lane, a store kind):
//!   its code in a binary form, its own serde (its word) in a readable one, typed or held as its word in a `String`.
//!   A word the vocabulary does not hold (a user's lane, a series stored under an older spelling, a newer build's
//!   word) crosses as the text it is: never refused at the writer, never guessed at the reader.
//!
//! A code is a property of the BUILD pair: a change of codes is a change an old peer cannot decode, so it steps the
//! hosting protocol's version (decision 0112's verdict 1).

use std::fmt;
use std::marker::PhantomData;

use serde::de::{
    self, DeserializeSeed, Deserializer, EnumAccess, IntoDeserializer, MapAccess, VariantAccess,
    Visitor,
};
use serde::ser::{self, Serialize, SerializeMap, Serializer};

#[doc(hidden)]
pub use serde as __serde;

/// An enum whose tag crosses a binary form as its code: what [`coded_enum!`](crate::coded_enum!) implements.
/// The derive the enum carries is `#[serde(remote = "Self")]`, so its NAMED serde is the inherent pair this
/// trait reaches.
pub trait CodedEnum: Sized {
    /// The enum's name, for a refusal's words.
    const NAME: &'static str;
    /// This value's variant's code.
    fn wire_code(&self) -> u32;
    /// The serde NAME of the variant whose code is `code`, `None` for a code this build holds no variant for.
    fn variant_of(code: u32) -> Option<&'static str>;
    /// The derived serde (by the variant's name).
    fn serialize_named<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;
    /// The derived serde (by the variant's name).
    fn deserialize_named<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error>;
}

/// [`CodedEnum`]'s `Serialize`: the derived form where `serializer` is human-readable, `{code: payload}` where it is not.
///
/// # Errors
/// What `serializer` raises.
pub fn serialize<T: CodedEnum, S: Serializer>(value: &T, serializer: S) -> Result<S::Ok, S::Error> {
    if serializer.is_human_readable() {
        return value.serialize_named(serializer);
    }
    let mut map = serializer.serialize_map(Some(1))?;
    map.serialize_entry(&value.wire_code(), &Payload(value))?;
    map.end()
}

/// [`CodedEnum`]'s `Deserialize`: the derived form where `deserializer` is human-readable; where it is not, a code (a
/// one-entry map keyed by it, or a bare code for a unit variant) or the old name form.
///
/// # Errors
/// A code no variant of this build holds, or what `deserializer` raises.
pub fn deserialize<'de, T: CodedEnum, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    if deserializer.is_human_readable() {
        return T::deserialize_named(deserializer);
    }
    deserializer.deserialize_any(Coded::<T>(PhantomData))
}

/// The refusal of a code no variant holds.
fn unknown_code<T: CodedEnum, E: de::Error>(code: u64) -> E {
    E::custom(format_args!("{}: no variant of this build has the code {code}", T::NAME))
}

/// The variant name a code stands for.
fn name_of<T: CodedEnum, E: de::Error>(code: u64) -> Result<&'static str, E> {
    u32::try_from(code).ok().and_then(T::variant_of).ok_or_else(|| unknown_code::<T, E>(code))
}

/// A coded value's payload alone: the derived serde run through [`PayloadOnly`].
struct Payload<'a, T>(&'a T);

impl<T: CodedEnum> Serialize for Payload<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize_named(PayloadOnly(serializer))
    }
}

/// A serializer the derived serde of an enum writes ITS VARIANT'S CONTENT through, without the tag: a unit variant
/// as a unit, a newtype variant as a newtype struct named by the variant, a struct (tuple) variant as a struct (tuple
/// struct) named by it. Anything but a variant is refused: only [`Payload`] hands it a value.
struct PayloadOnly<S>(S);

/// The refusal of a value that is no variant.
fn no_variant<E: ser::Error>() -> E {
    E::custom("wire_code: a coded enum's payload is written from its variant alone")
}

impl<S: Serializer> Serializer for PayloadOnly<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = ser::Impossible<S::Ok, S::Error>;
    type SerializeTuple = ser::Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = ser::Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = AsVariant<S::SerializeTupleStruct>;
    type SerializeMap = ser::Impossible<S::Ok, S::Error>;
    type SerializeStruct = ser::Impossible<S::Ok, S::Error>;
    type SerializeStructVariant = AsVariant<S::SerializeStruct>;

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_unit()
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_newtype_struct(variant, value)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, S::Error> {
        self.0.serialize_tuple_struct(variant, len).map(AsVariant)
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, S::Error> {
        self.0.serialize_struct(variant, len).map(AsVariant)
    }

    fn serialize_bool(self, _: bool) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_i8(self, _: i8) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_i16(self, _: i16) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_i32(self, _: i32) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_i64(self, _: i64) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_u8(self, _: u8) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_u16(self, _: u16) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_u32(self, _: u32) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_u64(self, _: u64) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_f32(self, _: f32) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_f64(self, _: f64) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_char(self, _: char) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_str(self, _: &str) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_none(self) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_unit(self) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<S::Ok, S::Error> {
        Err(no_variant())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, S::Error> {
        Err(no_variant())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, S::Error> {
        Err(no_variant())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, S::Error> {
        Err(no_variant())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, S::Error> {
        Err(no_variant())
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, S::Error> {
        Err(no_variant())
    }
}

/// A struct (tuple struct) written as the variant [`PayloadOnly`] was handed.
struct AsVariant<C>(C);

impl<C: ser::SerializeStruct> ser::SerializeStructVariant for AsVariant<C> {
    type Ok = C::Ok;
    type Error = C::Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), C::Error> {
        self.0.serialize_field(key, value)
    }
    fn skip_field(&mut self, key: &'static str) -> Result<(), C::Error> {
        self.0.skip_field(key)
    }
    fn end(self) -> Result<C::Ok, C::Error> {
        self.0.end()
    }
}

impl<C: ser::SerializeTupleStruct> ser::SerializeTupleVariant for AsVariant<C> {
    type Ok = C::Ok;
    type Error = C::Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), C::Error> {
        self.0.serialize_field(value)
    }
    fn end(self) -> Result<C::Ok, C::Error> {
        self.0.end()
    }
}

/// The binary form's reader: a one-entry map keyed by a code (or by a name), or a bare code or name (a unit variant).
struct Coded<T>(PhantomData<T>);

impl<'de, T: CodedEnum> Visitor<'de> for Coded<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a coded {}", T::NAME)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<T, A::Error> {
        let tag = map.next_key_seed(TagSeed::<T>(PhantomData))?.ok_or_else(|| {
            de::Error::custom(format_args!("{}: an empty map names no variant", T::NAME))
        })?;
        T::deserialize_named(OneVariant { tag, map })
    }

    fn visit_u64<E: de::Error>(self, code: u64) -> Result<T, E> {
        T::deserialize_named(name_of::<T, E>(code)?.into_deserializer())
    }

    fn visit_str<E: de::Error>(self, name: &str) -> Result<T, E> {
        T::deserialize_named(name.into_deserializer())
    }

    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<T, E> {
        let name = std::str::from_utf8(bytes)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
        self.visit_str(name)
    }
}

/// A variant's tag as it was read: a code's name, or a name the frame spelled.
enum Tag {
    Code(&'static str),
    Name(String),
}

/// The map key of the binary form: a code, or a name.
struct TagSeed<T>(PhantomData<T>);

impl<'de, T: CodedEnum> DeserializeSeed<'de> for TagSeed<T> {
    type Value = Tag;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Tag, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de, T: CodedEnum> Visitor<'de> for TagSeed<T> {
    type Value = Tag;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a {} code or variant name", T::NAME)
    }

    fn visit_u64<E: de::Error>(self, code: u64) -> Result<Tag, E> {
        name_of::<T, E>(code).map(Tag::Code)
    }

    fn visit_str<E: de::Error>(self, name: &str) -> Result<Tag, E> {
        Ok(Tag::Name(name.to_owned()))
    }

    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Tag, E> {
        let name = std::str::from_utf8(bytes)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
        self.visit_str(name)
    }
}

/// One variant of the binary form, its tag read, its payload the map's value: what the derived serde reads.
struct OneVariant<A> {
    tag: Tag,
    map: A,
}

impl<'de, A: MapAccess<'de>> Deserializer<'de> for OneVariant<A> {
    type Error = A::Error;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, A::Error> {
        Err(de::Error::custom("wire_code: a coded variant is read as an enum"))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, A::Error> {
        visitor.visit_enum(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

impl<'de, A: MapAccess<'de>> EnumAccess<'de> for OneVariant<A> {
    type Error = A::Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), A::Error> {
        let value = match &self.tag {
            Tag::Code(name) => seed.deserialize(name.into_deserializer())?,
            Tag::Name(name) => seed.deserialize(name.as_str().into_deserializer())?,
        };
        Ok((value, self))
    }
}

impl<'de, A: MapAccess<'de>> VariantAccess<'de> for OneVariant<A> {
    type Error = A::Error;

    fn unit_variant(mut self) -> Result<(), A::Error> {
        self.map.next_value::<de::IgnoredAny>().map(drop)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(
        mut self,
        seed: T,
    ) -> Result<T::Value, A::Error> {
        self.map.next_value_seed(seed)
    }

    fn tuple_variant<V: Visitor<'de>>(
        mut self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, A::Error> {
        self.map.next_value_seed(TupleSeed { len, visitor })
    }

    fn struct_variant<V: Visitor<'de>>(
        mut self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, A::Error> {
        self.map.next_value_seed(StructSeed { fields, visitor })
    }
}

/// A tuple variant's payload.
struct TupleSeed<V> {
    len: usize,
    visitor: V,
}

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for TupleSeed<V> {
    type Value = V::Value;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<V::Value, D::Error> {
        deserializer.deserialize_tuple(self.len, self.visitor)
    }
}

/// A struct variant's payload.
struct StructSeed<V> {
    fields: &'static [&'static str],
    visitor: V,
}

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for StructSeed<V> {
    type Value = V::Value;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<V::Value, D::Error> {
        deserializer.deserialize_struct("", self.fields, self.visitor)
    }
}

/// Whether every code of a [`coded_enum!`] list is distinct: the macro's compile-time check.
#[doc(hidden)]
#[must_use]
pub const fn codes_are_distinct(codes: &[u32]) -> bool {
    let mut i = 0;
    while i < codes.len() {
        let mut j = i + 1;
        while j < codes.len() {
            if codes[i] == codes[j] {
                return false;
            }
            j += 1;
        }
        i += 1;
    }
    true
}

/// **An enum's tag as its code on a binary form** (the module doc). The enum derives `Serialize` and `Deserialize`
/// with `#[serde(remote = "Self")]` (its named serde, which the human-readable form keeps), and this implements both
/// traits over it. Every variant is listed with its code, `Variant = code`, or `Variant as "name" = code` when its
/// serde name is not its Rust one; the list is exhaustive (a variant left out does not compile) and its codes are
/// distinct (checked at compile time). A code is FOR GOOD: never renumber a variant, never reuse a retired one's.
/// An enum that also derives `schemars::JsonSchema` names its schema with `#[schemars(rename = "...")]`, or the
/// remote derive names it `Self`.
#[macro_export]
macro_rules! coded_enum {
    ($ty:ident { $($variant:ident $(as $name:literal)? = $code:literal),+ $(,)? }) => {
        impl $crate::wire_code::CodedEnum for $ty {
            const NAME: &'static str = stringify!($ty);
            fn wire_code(&self) -> u32 {
                match self {
                    $( $ty::$variant { .. } => $code, )+
                }
            }
            fn variant_of(code: u32) -> Option<&'static str> {
                match code {
                    $( $code => Some($crate::__wire_name!($variant $(, $name)?)), )+
                    _ => None,
                }
            }
            fn serialize_named<S: $crate::wire_code::__serde::Serializer>(
                &self,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                $ty::serialize(self, serializer)
            }
            fn deserialize_named<'de, D: $crate::wire_code::__serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Self, D::Error> {
                $ty::deserialize(deserializer)
            }
        }
        impl $crate::wire_code::__serde::Serialize for $ty {
            fn serialize<S: $crate::wire_code::__serde::Serializer>(
                &self,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                $crate::wire_code::serialize(self, serializer)
            }
        }
        impl<'de> $crate::wire_code::__serde::Deserialize<'de> for $ty {
            fn deserialize<D: $crate::wire_code::__serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Self, D::Error> {
                $crate::wire_code::deserialize(deserializer)
            }
        }
        const _: () = assert!(
            $crate::wire_code::codes_are_distinct(&[$($code),+]),
            concat!(stringify!($ty), ": two variants share a wire code"),
        );
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __wire_name {
    ($variant:ident) => {
        stringify!($variant)
    };
    ($variant:ident, $name:literal) => {
        $name
    };
}

/// **A field holding one value of a closed vocabulary, as its code on a binary form** (the module doc). Declares a
/// module of `serde(with = ...)` helpers:
///
/// ```ignore
/// vike_hub_protocol::vocabulary! {
///     /// A bar interval.
///     pub(crate) mod interval: BarInterval as "bar interval" {
///         code: |v: &BarInterval| v.code(),
///         from_code: BarInterval::from_code,
///         word: |v: &BarInterval| v.word().as_str().to_owned(),
///         from_word: BarInterval::from_word,
///     }
/// }
/// ```
///
/// - `interval` (`serialize`/`deserialize`): a field of the type itself; its own serde (its word) where the form is
///   human-readable, its `code` (a `u64`) where it is not. `interval::option`: an `Option` of it.
/// - `interval::text`: a `String` holding its WORD (a field not typed yet): the code of the value `from_word` reads it
///   as, or the text itself when it reads as none (a user's lane, an older spelling); read back as `word` writes the
///   value. `interval::text_option`, `interval::text_vec`: an `Option` and a `Vec` of it.
///
/// A binary reader takes a code, or the word as text (an older frame), for every form.
#[macro_export]
macro_rules! vocabulary {
    (
        $(#[$meta:meta])*
        $vis:vis mod $m:ident: $ty:ty as $what:literal {
            code: $code:expr,
            from_code: $from_code:expr,
            word: $word:expr,
            from_word: $from_word:expr $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis mod $m {
            #![allow(dead_code, unused_imports)]
            use super::*;
            use $crate::wire_code::__serde as serde;

            const WHAT: &str = $what;

            fn code_of(value: &$ty) -> u64 {
                let code: fn(&$ty) -> u64 = $code;
                code(value)
            }

            fn value_of(code: u64) -> Option<$ty> {
                let from_code: fn(u64) -> Option<$ty> = $from_code;
                from_code(code)
            }

            fn word_of(value: &$ty) -> String {
                let word: fn(&$ty) -> String = $word;
                word(value)
            }

            fn read_word(text: &str) -> Option<$ty> {
                let from_word: fn(&str) -> Option<$ty> = $from_word;
                from_word(text)
            }

            fn unknown<E: serde::de::Error>(code: u64) -> E {
                E::custom(format_args!("no {} of this build has the code {code}", WHAT))
            }

            /// The value a binary form wrote: a code, or its word.
            struct Typed;

            impl<'de> serde::de::Visitor<'de> for Typed {
                type Value = $ty;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    write!(f, "a {} code or word", WHAT)
                }
                fn visit_u64<E: serde::de::Error>(self, code: u64) -> Result<$ty, E> {
                    value_of(code).ok_or_else(|| unknown(code))
                }
                fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<$ty, E> {
                    read_word(text).ok_or_else(|| {
                        E::custom(format_args!("{text:?} is no {} word", WHAT))
                    })
                }
                fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<$ty, E> {
                    let text = std::str::from_utf8(bytes).map_err(|_| {
                        E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self)
                    })?;
                    self.visit_str(text)
                }
            }

            /// The text a binary form wrote: a code (its value's word), or the text itself.
            struct Text;

            impl<'de> serde::de::Visitor<'de> for Text {
                type Value = String;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    write!(f, "a {} code or text", WHAT)
                }
                fn visit_u64<E: serde::de::Error>(self, code: u64) -> Result<String, E> {
                    value_of(code).map(|value| word_of(&value)).ok_or_else(|| unknown(code))
                }
                fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<String, E> {
                    Ok(text.to_owned())
                }
                fn visit_string<E: serde::de::Error>(self, text: String) -> Result<String, E> {
                    Ok(text)
                }
                fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<String, E> {
                    let text = std::str::from_utf8(bytes).map_err(|_| {
                        E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self)
                    })?;
                    Ok(text.to_owned())
                }
            }

            pub fn serialize<S: serde::Serializer>(value: &$ty, s: S) -> Result<S::Ok, S::Error> {
                if s.is_human_readable() {
                    serde::Serialize::serialize(value, s)
                } else {
                    s.serialize_u64(code_of(value))
                }
            }

            pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                if d.is_human_readable() {
                    <$ty as serde::Deserialize>::deserialize(d)
                } else {
                    d.deserialize_any(Typed)
                }
            }

            /// A typed value, as the field's own module writes it: the element of the option and vec forms.
            struct One<'a>(&'a $ty);

            impl serde::Serialize for One<'_> {
                fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    serialize(self.0, s)
                }
            }

            struct OneIn($ty);

            impl<'de> serde::Deserialize<'de> for OneIn {
                fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    deserialize(d).map(OneIn)
                }
            }

            /// A text as the field's `text` module writes it: the element of the text option and vec forms.
            struct Word<'a>(&'a str);

            impl serde::Serialize for Word<'_> {
                fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    text::serialize_str(self.0, s)
                }
            }

            struct WordIn(String);

            impl<'de> serde::Deserialize<'de> for WordIn {
                fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    text::deserialize(d).map(WordIn)
                }
            }

            /// An `Option` of the typed value.
            pub mod option {
                use super::*;

                pub fn serialize<S: serde::Serializer>(
                    value: &Option<$ty>,
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    serde::Serialize::serialize(&value.as_ref().map(One), s)
                }

                pub fn deserialize<'de, D: serde::Deserializer<'de>>(
                    d: D,
                ) -> Result<Option<$ty>, D::Error> {
                    Ok(<Option<OneIn> as serde::Deserialize>::deserialize(d)?.map(|one| one.0))
                }
            }

            /// A `Vec` of the typed value.
            pub mod vec {
                use super::*;

                pub fn serialize<S: serde::Serializer>(
                    value: &[$ty],
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    s.collect_seq(value.iter().map(One))
                }

                pub fn deserialize<'de, D: serde::Deserializer<'de>>(
                    d: D,
                ) -> Result<Vec<$ty>, D::Error> {
                    Ok(<Vec<OneIn> as serde::Deserialize>::deserialize(d)?.into_iter().map(|one| one.0).collect())
                }
            }

            /// A `String` holding the value's word.
            pub mod text {
                use super::*;

                pub(super) fn serialize_str<S: serde::Serializer>(
                    text: &str,
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    match read_word(text) {
                        Some(value) if !s.is_human_readable() => s.serialize_u64(code_of(&value)),
                        _ => s.serialize_str(text),
                    }
                }

                pub fn serialize<S: serde::Serializer>(text: &str, s: S) -> Result<S::Ok, S::Error> {
                    serialize_str(text, s)
                }

                pub fn deserialize<'de, D: serde::Deserializer<'de>>(
                    d: D,
                ) -> Result<String, D::Error> {
                    if d.is_human_readable() {
                        <String as serde::Deserialize>::deserialize(d)
                    } else {
                        d.deserialize_any(Text)
                    }
                }
            }

            /// An `Option<String>` holding the value's word.
            pub mod text_option {
                use super::*;

                pub fn serialize<S: serde::Serializer>(
                    text: &Option<String>,
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    serde::Serialize::serialize(&text.as_deref().map(Word), s)
                }

                pub fn deserialize<'de, D: serde::Deserializer<'de>>(
                    d: D,
                ) -> Result<Option<String>, D::Error> {
                    Ok(<Option<WordIn> as serde::Deserialize>::deserialize(d)?.map(|word| word.0))
                }
            }

            /// A `Vec<String>` of the value's words.
            pub mod text_vec {
                use super::*;

                pub fn serialize<S: serde::Serializer>(
                    texts: &[String],
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    s.collect_seq(texts.iter().map(|text| Word(text)))
                }

                pub fn deserialize<'de, D: serde::Deserializer<'de>>(
                    d: D,
                ) -> Result<Vec<String>, D::Error> {
                    Ok(<Vec<WordIn> as serde::Deserialize>::deserialize(d)?.into_iter().map(|word| word.0).collect())
                }
            }
        }
    };
}

#[cfg(test)]
#[path = "wire_code_tests.rs"]
mod tests;
