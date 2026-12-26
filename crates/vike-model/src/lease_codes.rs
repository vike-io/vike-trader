//! **An enum of our vocabulary as a trade lease carries it** (the owner's «yes do all», 2026-12-16; `crate::lease_names`'s
//! module doc): inside a scope that numbers names ([`crate::orders::client_id::names_numbered`]) a unit variant crosses
//! as its PLACE, its index in the enum's declaration, and any other variant as `[place, payload]`, the payload as the
//! variant's own serde writes it; everywhere else the enum's own (derived) serde, its variant's word. The place is the
//! derive's own both ways: the index `serialize_*_variant` is handed going out, the derive's variant list
//! (`deserialize_enum`'s `variants`) coming in, so neither side spells a table of its own. A place this build does not
//! declare refuses the frame.
//!
//! [`binary_coded_enum!`](crate::binary_coded_enum) is the same place on EVERY binary serde form (msgpack between our
//! processes), with no numbering scope, and the word on a readable one: the catalog's enums (an instrument's
//! contract and its tags, its asset class), which a msgpack reply, a kept list's held bytes and a sandboxed child's
//! pipe carry; its reader reads the name form a writer before the codes put in a binary body too.
//!
//! An enum opts in with `#[serde(remote = "Self")]` on its derive (the derived serde stays, as the type's inherent
//! `serialize` and `deserialize`) and [`lease_coded_enum!`](crate::lease_coded_enum); a `Result` field with
//! [`coded_result`]; a type whose own serde stays the derived one everywhere, coded only by one field's codec, with
//! [`LeaseCoded`] and [`LeaseCodedRead`] by hand (`crate::OrderStatus`).

use std::fmt;
use std::marker::PhantomData;

use serde::de::{
    self, DeserializeSeed, EnumAccess, IntoDeserializer, SeqAccess, VariantAccess, Visitor,
};
use serde::ser::{
    self, Impossible, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleVariant,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The derived (word) serialization of an enum that crosses a lease as its code.
pub trait LeaseCoded {
    /// The enum's derived `Serialize`.
    fn derived_serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error>;
}

/// The derived (word) deserialization of an enum that crosses a lease as its code.
pub trait LeaseCodedRead<'de>: Sized {
    /// The enum's derived `Deserialize`.
    fn derived_deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error>;
}

/// **`value` as a lease writes it** (the module doc): its place, or `[place, payload]`.
pub fn serialize_coded<T: LeaseCoded, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
    let (place, unit) =
        value.derived_serialize(Probe).map_err(|e| <S::Error as ser::Error>::custom(e.0))?;
    if unit {
        return s.serialize_u32(place);
    }
    let mut pair = s.serialize_tuple(2)?;
    pair.serialize_element(&place)?;
    pair.serialize_element(&Payload(value))?;
    pair.end()
}

/// **[`serialize_coded`]'s inverse**: a place, or `[place, payload]`, read into the variant the derive declares there.
pub fn deserialize_coded<'de, T: LeaseCodedRead<'de>, D: Deserializer<'de>>(
    d: D,
) -> Result<T, D::Error> {
    d.deserialize_any(Coded(PhantomData))
}

/// **The first bare place `T` reads as a variant it writes at another place**, `None` when its reader and its writer
/// agree (the guard of every coded enum: `assert_eq!(first_misread_place::<T>(), None)` in the tests of the crate that
/// codes it). The reader resolves a place through the derive's variant list, which gains one entry per
/// `#[serde(alias)]` and loses one per `skip_deserializing`, while the writer's index never moves. ⚠ A bare place reads
/// only a UNIT variant, so a data variant is seen only through the unit variants AFTER it that it would shift: an enum
/// with no unit variant is checked for nothing, and so is every data variant with no unit variant after it. A test
/// helper (`test-support`, as `crate::test_support`).
#[cfg(any(test, feature = "test-support"))]
pub fn first_misread_place<T: LeaseCoded + for<'de> LeaseCodedRead<'de>>() -> Option<u64> {
    (0..256u64).find(|&place| {
        let d = de::value::U64Deserializer::<de::value::Error>::new(place);
        deserialize_coded::<T, _>(d).is_ok_and(
            |v| !matches!(v.derived_serialize(Probe), Ok((at, _)) if u64::from(at) == place),
        )
    })
}

/// serde of a `Result` field a lease carries ([`serialize_coded`]: `Ok` is place 0, `Err` place 1), its own serde
/// everywhere else (`#[serde(with = "vike_model::lease_codes::coded_result")]`).
pub mod coded_result {
    use super::{
        Deserialize, Deserializer, Serialize, Serializer, deserialize_coded, serialize_coded,
    };
    use crate::orders::client_id::names_numbered;

    /// The coded pair in a numbering scope, the tagged result elsewhere.
    pub fn serialize<T: Serialize, E: Serialize, S: Serializer>(
        value: &Result<T, E>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if names_numbered() {
            return serialize_coded(value, s);
        }
        value.serialize(s)
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, T: Deserialize<'de>, E: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Result<T, E>, D::Error> {
        if names_numbered() {
            return deserialize_coded(d);
        }
        Result::deserialize(d)
    }
}

/// serde of an `Option<Result>` field a lease carries: `null`, or the result as [`coded_result`] writes it.
pub mod coded_opt_result {
    use super::{Deserialize, Deserializer, Serialize, Serializer, coded_result};

    /// `None`, or the result coded.
    pub fn serialize<T: Serialize, E: Serialize, S: Serializer>(
        value: &Option<Result<T, E>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            None => s.serialize_none(),
            Some(result) => s.serialize_some(&Held(result)),
        }
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, T: Deserialize<'de>, E: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Result<T, E>>, D::Error> {
        Ok(Option::<Read<T, E>>::deserialize(d)?.map(|read| read.0))
    }

    /// A result written as [`coded_result`] writes it.
    struct Held<'a, T, E>(&'a Result<T, E>);

    impl<T: Serialize, E: Serialize> Serialize for Held<'_, T, E> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            coded_result::serialize(self.0, s)
        }
    }

    /// A result read as [`coded_result`] reads it.
    struct Read<T, E>(Result<T, E>);

    impl<'de, T: Deserialize<'de>, E: Deserialize<'de>> Deserialize<'de> for Read<T, E> {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            coded_result::deserialize(d).map(Read)
        }
    }
}

impl<T: Serialize, E: Serialize> LeaseCoded for Result<T, E> {
    fn derived_serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Serialize::serialize(self, s)
    }
}

impl<'de, T: Deserialize<'de>, E: Deserialize<'de>> LeaseCodedRead<'de> for Result<T, E> {
    fn derived_deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Deserialize::deserialize(d)
    }
}

/// **Our vocabulary's enum `$t` crosses a numbering lease as its place** (`crate::lease_codes`'s module doc) and every
/// other wire as its derived serde, which `#[serde(remote = "Self")]` on its derive keeps as `$t`'s inherent
/// `serialize` and `deserialize`.
///
/// ⚠ Never `#[serde(alias)]` or skip-deserialize a variant of `$t`: the derive's variant list the place indexes gains
/// one entry per alias, so every later place reads as another variant. A new invocation joins the list of
/// `first_misread_place`'s test in its crate (`lease_codes_tests`; `vike-gatewayhub-client`'s `proto_tests`), which
/// reads only unit variants: an enum with no unit variant is checked for nothing, and a data variant with no unit
/// variant after it is not seen.
#[macro_export]
macro_rules! lease_coded_enum {
    ($t:ty) => {
        impl $crate::lease_codes::LeaseCoded for $t {
            fn derived_serialize<S: ::serde::Serializer>(
                &self,
                s: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                <$t>::serialize(self, s)
            }
        }

        impl<'de> $crate::lease_codes::LeaseCodedRead<'de> for $t {
            fn derived_deserialize<D: ::serde::Deserializer<'de>>(
                d: D,
            ) -> ::core::result::Result<Self, D::Error> {
                <$t>::deserialize(d)
            }
        }

        impl ::serde::Serialize for $t {
            fn serialize<S: ::serde::Serializer>(
                &self,
                s: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                if $crate::orders::client_id::names_numbered() {
                    return $crate::lease_codes::serialize_coded(self, s);
                }
                <$t>::serialize(self, s)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $t {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                d: D,
            ) -> ::core::result::Result<Self, D::Error> {
                if $crate::orders::client_id::names_numbered() {
                    return $crate::lease_codes::deserialize_coded(d);
                }
                <$t>::deserialize(d)
            }
        }
    };
}

/// **Our vocabulary's enum `$t` crosses every BINARY serde form as its place** (msgpack between our processes:
/// serde's `is_human_readable` false; the owner's rule of 2026-12-02, our wires carry numbers), and every readable
/// one (JSON: a page, a kept file, a golden; the journal's human-readable msgpack) as its derived serde, its word, byte
/// for byte what it was. The place is [`serialize_coded`]'s; a binary reader reads it and the NAME form an older
/// writer put in a binary body too ([`deserialize_binary_coded`]), so a body written before the codes still reads.
/// A place is the variant's index in its DECLARATION and is for good: append a variant, never insert or reorder,
/// and pin every place with an exhaustive test (`crate::instrument`'s `wire_codes_tests.rs`). The derive carries
/// `#[serde(remote = "Self")]`, as [`lease_coded_enum!`](crate::lease_coded_enum)'s does.
///
/// ⚠ Never `#[serde(alias)]` or skip-deserialize a variant of `$t`: the place indexes the derive's variant list, which
/// gains one entry per alias, so every later place reads as another variant. A new invocation joins the list of
/// `first_misread_place`'s test (`lease_codes_tests`), which reads only unit variants: an enum with no unit variant is
/// checked for nothing, and a data variant with no unit variant after it is not seen.
#[macro_export]
macro_rules! binary_coded_enum {
    ($t:ty) => {
        impl $crate::lease_codes::LeaseCoded for $t {
            fn derived_serialize<S: ::serde::Serializer>(
                &self,
                s: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                <$t>::serialize(self, s)
            }
        }

        impl<'de> $crate::lease_codes::LeaseCodedRead<'de> for $t {
            fn derived_deserialize<D: ::serde::Deserializer<'de>>(
                d: D,
            ) -> ::core::result::Result<Self, D::Error> {
                <$t>::deserialize(d)
            }
        }

        impl ::serde::Serialize for $t {
            fn serialize<S: ::serde::Serializer>(
                &self,
                s: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                $crate::lease_codes::binary_coded::serialize(self, s)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $t {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                d: D,
            ) -> ::core::result::Result<Self, D::Error> {
                $crate::lease_codes::binary_coded::deserialize(d)
            }
        }
    };
}

/// serde of a value coded on a BINARY form only ([`binary_coded_enum!`](crate::binary_coded_enum)'s, and a field of
/// an enum of a crate below this one: `#[serde(with = "vike_model::lease_codes::binary_coded")]`, with
/// [`LeaseCoded`] and [`LeaseCodedRead`] for it here).
pub mod binary_coded {
    use super::{
        Deserializer, LeaseCoded, LeaseCodedRead, Serializer, deserialize_binary_coded,
        serialize_coded,
    };

    /// Its place on a binary form, its derived serde on a readable one.
    pub fn serialize<T: LeaseCoded, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return value.derived_serialize(s);
        }
        serialize_coded(value, s)
    }

    /// [`serialize`]'s inverse: a binary form's place (or an older writer's name), a readable form's word.
    pub fn deserialize<'de, T: LeaseCodedRead<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<T, D::Error> {
        if d.is_human_readable() {
            return T::derived_deserialize(d);
        }
        deserialize_binary_coded(d)
    }
}

/// **A binary body's coded enum**: its place, `[place, payload]`, or the NAME form a writer before the codes put
/// there (a unit variant's bare name, a one-entry map keyed by the variant's name).
pub fn deserialize_binary_coded<'de, T: LeaseCodedRead<'de>, D: Deserializer<'de>>(
    d: D,
) -> Result<T, D::Error> {
    d.deserialize_any(CodedOrNamed(PhantomData))
}

/// [`deserialize_binary_coded`]'s visitor.
struct CodedOrNamed<T>(PhantomData<T>);

impl<'de, T: LeaseCodedRead<'de>> Visitor<'de> for CodedOrNamed<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an enum's place, its place and payload, or its name")
    }

    fn visit_u64<E: de::Error>(self, place: u64) -> Result<T, E> {
        Coded::<T>(PhantomData).visit_u64(place)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<T, A::Error> {
        Coded::<T>(PhantomData).visit_seq(seq)
    }

    fn visit_str<E: de::Error>(self, name: &str) -> Result<T, E> {
        T::derived_deserialize(IntoDeserializer::<E>::into_deserializer(name))
    }

    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<T, E> {
        let name = std::str::from_utf8(bytes)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
        self.visit_str(name)
    }

    fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::derived_deserialize(de::value::MapAccessDeserializer::new(map))
    }
}

// ---- writing --------------------------------------------------------------------------------------------------

/// The payload of a data variant, as the variant's own serde writes it with no tag around it.
struct Payload<'a, T>(&'a T);

impl<T: LeaseCoded> Serialize for Payload<'_, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.derived_serialize(Strip(s))
    }
}

/// What [`Probe`] refuses: a value that is no enum's variant.
#[derive(Debug)]
struct NotAVariant(String);

impl fmt::Display for NotAVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotAVariant {}

impl ser::Error for NotAVariant {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        NotAVariant(msg.to_string())
    }
}

/// The error of a value handed where only an enum's variant may be: a program's bug (an enum that opted in without
/// being an externally tagged one).
fn not_a_variant<E: ser::Error>() -> E {
    // not-a-refusal: a program coded a value that is no enum variant (a bug), no person's input
    E::custom("a lease-coded value that is not an enum's variant")
}

/// Which variant a value is (its place) and whether it carries no data: the derive's own call, nothing written.
struct Probe;

/// The probed place, and whether the variant is a unit one.
type Probed = (u32, bool);

/// A data variant's fields, ignored: the probe reads only the place.
struct Fields(u32);

impl SerializeTupleVariant for Fields {
    type Ok = Probed;
    type Error = NotAVariant;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, _: &T) -> Result<(), NotAVariant> {
        Ok(())
    }
    fn end(self) -> Result<Probed, NotAVariant> {
        Ok((self.0, false))
    }
}

impl SerializeStructVariant for Fields {
    type Ok = Probed;
    type Error = NotAVariant;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        _: &'static str,
        _: &T,
    ) -> Result<(), NotAVariant> {
        Ok(())
    }
    fn end(self) -> Result<Probed, NotAVariant> {
        Ok((self.0, false))
    }
}

impl Serializer for Probe {
    type Ok = Probed;
    type Error = NotAVariant;
    type SerializeSeq = Impossible<Probed, NotAVariant>;
    type SerializeTuple = Impossible<Probed, NotAVariant>;
    type SerializeTupleStruct = Impossible<Probed, NotAVariant>;
    type SerializeTupleVariant = Fields;
    type SerializeMap = Impossible<Probed, NotAVariant>;
    type SerializeStruct = Impossible<Probed, NotAVariant>;
    type SerializeStructVariant = Fields;

    fn serialize_unit_variant(
        self,
        _: &'static str,
        place: u32,
        _: &'static str,
    ) -> Result<Probed, NotAVariant> {
        Ok((place, true))
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        place: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Probed, NotAVariant> {
        Ok((place, false))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        place: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Fields, NotAVariant> {
        Ok(Fields(place))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        place: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Fields, NotAVariant> {
        Ok(Fields(place))
    }

    fn serialize_bool(self, _: bool) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_i8(self, _: i8) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_i16(self, _: i16) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_i32(self, _: i32) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_i64(self, _: i64) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_u8(self, _: u8) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_u16(self, _: u16) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_u32(self, _: u32) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_u64(self, _: u64) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_f32(self, _: f32) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_f64(self, _: f64) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_char(self, _: char) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_str(self, _: &str) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_none(self) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_unit(self) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<Probed, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, NotAVariant> {
        Err(not_a_variant())
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, NotAVariant> {
        Err(not_a_variant())
    }
}

/// The real serializer with a variant's tag taken off: a newtype variant is its value, a tuple variant a tuple, a
/// struct variant a struct (its fields named as ever).
struct Strip<S>(S);

/// A tuple variant's fields as a plain tuple's elements.
struct AsTuple<T>(T);

impl<T: SerializeTuple> SerializeTupleVariant for AsTuple<T> {
    type Ok = T::Ok;
    type Error = T::Error;
    fn serialize_field<V: ?Sized + Serialize>(&mut self, value: &V) -> Result<(), T::Error> {
        self.0.serialize_element(value)
    }
    fn end(self) -> Result<T::Ok, T::Error> {
        self.0.end()
    }
}

/// A struct variant's fields as a plain struct's.
struct AsStruct<T>(T);

impl<T: SerializeStruct> SerializeStructVariant for AsStruct<T> {
    type Ok = T::Ok;
    type Error = T::Error;
    fn serialize_field<V: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &V,
    ) -> Result<(), T::Error> {
        self.0.serialize_field(key, value)
    }
    fn skip_field(&mut self, key: &'static str) -> Result<(), T::Error> {
        self.0.skip_field(key)
    }
    fn end(self) -> Result<T::Ok, T::Error> {
        self.0.end()
    }
}

impl<S: Serializer> Serializer for Strip<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Impossible<S::Ok, S::Error>;
    type SerializeTuple = Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = AsTuple<S::SerializeTuple>;
    type SerializeMap = Impossible<S::Ok, S::Error>;
    type SerializeStruct = Impossible<S::Ok, S::Error>;
    type SerializeStructVariant = AsStruct<S::SerializeStruct>;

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
        _: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        value.serialize(self.0)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, S::Error> {
        self.0.serialize_tuple(len).map(AsTuple)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, S::Error> {
        self.0.serialize_struct(variant, len).map(AsStruct)
    }

    fn serialize_bool(self, _: bool) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_i8(self, _: i8) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_i16(self, _: i16) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_i32(self, _: i32) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_i64(self, _: i64) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_u8(self, _: u8) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_u16(self, _: u16) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_u32(self, _: u32) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_u64(self, _: u64) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_f32(self, _: f32) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_f64(self, _: f64) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_char(self, _: char) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_str(self, _: &str) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_none(self) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_unit(self) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<S::Ok, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, S::Error> {
        Err(not_a_variant())
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, S::Error> {
        Err(not_a_variant())
    }
}

// ---- reading --------------------------------------------------------------------------------------------------

/// A coded enum as read: a place (a unit variant) or `[place, payload]`.
struct Coded<T>(PhantomData<T>);

impl<'de, T: LeaseCodedRead<'de>> Visitor<'de> for Coded<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an enum's place, or its place and payload")
    }

    fn visit_u64<E: de::Error>(self, place: u64) -> Result<T, E> {
        T::derived_deserialize(Variant { place, payload: None::<NoPayload<E>> })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<T, A::Error> {
        let place: u64 =
            seq.next_element()?.ok_or_else(|| <A::Error as de::Error>::invalid_length(0, &self))?;
        T::derived_deserialize(Variant { place, payload: Some(&mut seq) })
    }
}

/// The payload a unit variant read as its bare place does not have.
struct NoPayload<E>(PhantomData<E>);

impl<'de, E: de::Error> SeqAccess<'de> for NoPayload<E> {
    type Error = E;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, _: T) -> Result<Option<T::Value>, E> {
        Ok(None)
    }
}

/// The deserializer the derived enum is read through: the variant its place names in the derive's own list, then its
/// payload from the pair.
struct Variant<A> {
    place: u64,
    payload: Option<A>,
}

/// The error of an enum's read that met no payload where its variant carries one.
fn no_payload<E: de::Error>() -> E {
    de::Error::invalid_length(1, &"an enum's place and its payload")
}

/// The error of a coded enum read as anything but an enum: a program's bug.
fn not_an_enum<E: de::Error>() -> E {
    // not-a-refusal: a program read a lease-coded value as no enum (a bug), no person's input
    E::custom("a lease-coded value read as something other than an enum")
}

impl<'de, A: SeqAccess<'de>> Deserializer<'de> for Variant<A> {
    type Error = A::Error;

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, A::Error> {
        let Some(name) = usize::try_from(self.place).ok().and_then(|at| variants.get(at)) else {
            return Err(de::Error::invalid_value(
                de::Unexpected::Unsigned(self.place),
                &"the place of a variant this build declares",
            ));
        };
        visitor.visit_enum(Access { name, payload: self.payload })
    }

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, A::Error> {
        Err(not_an_enum())
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct
        newtype_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

/// One variant read: its name, and its payload when it carries one.
struct Access<A> {
    name: &'static str,
    payload: Option<A>,
}

impl<'de, A: SeqAccess<'de>> EnumAccess<'de> for Access<A> {
    type Error = A::Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), A::Error> {
        let name = IntoDeserializer::<'de, A::Error>::into_deserializer(self.name);
        let value = seed.deserialize(name)?;
        Ok((value, self))
    }
}

impl<'de, A: SeqAccess<'de>> VariantAccess<'de> for Access<A> {
    type Error = A::Error;

    fn unit_variant(self) -> Result<(), A::Error> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, A::Error> {
        let mut payload = self.payload.ok_or_else(no_payload::<A::Error>)?;
        payload.next_element_seed(seed)?.ok_or_else(no_payload)
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, A::Error> {
        let mut payload = self.payload.ok_or_else(no_payload::<A::Error>)?;
        payload.next_element_seed(TupleSeed { len, visitor })?.ok_or_else(no_payload)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, A::Error> {
        let mut payload = self.payload.ok_or_else(no_payload::<A::Error>)?;
        payload.next_element_seed(StructSeed { fields, visitor })?.ok_or_else(no_payload)
    }
}

/// A tuple variant's payload, read as a tuple.
struct TupleSeed<V> {
    len: usize,
    visitor: V,
}

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for TupleSeed<V> {
    type Value = V::Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<V::Value, D::Error> {
        d.deserialize_tuple(self.len, self.visitor)
    }
}

/// A struct variant's payload, read as a struct.
struct StructSeed<V> {
    fields: &'static [&'static str],
    visitor: V,
}

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for StructSeed<V> {
    type Value = V::Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<V::Value, D::Error> {
        d.deserialize_struct("", self.fields, self.visitor)
    }
}

#[path = "lease_codes_tests.rs"]
#[cfg(test)]
mod lease_codes_tests;
