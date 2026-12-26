//! **[`Named<T>`]: a value a PEER named that this build may not know, kept with its word** (the observe typed-wire
//! spec's §4.4, "no silent wrong value").
//!
//! A word this build reads is [`Named::Known`]; any other is [`Named::Unknown`], interned as received, shown as it
//! came and never read as another value: an unknown status is not a terminal, an unknown tier is not "not said", an
//! unknown venue is not a row to drop. Serde writes the word ([`NamedWord::fmt_wire_word`] for a known value, the
//! received text for an unknown one) and reads any string, so a carrier that turns from a `String` into it keeps its
//! bytes, and a frame of a newer peer never fails on one. It compares as its word: two unknown words are equal exactly
//! when their texts are, and an unknown word is never a known value.
//!
//! It lives here, below the read model (`vike_execution`'s order views hold a `Named<Venue>`) and the observe wire
//! (`vike_tradehub_client::wire`), so both hold one type. Each `NamedWord` impl sits beside its type's crate: this
//! module's for this crate's words and `vike_marketdata::interval::BarInterval`, `vike_execution`'s for its own.

use std::fmt;

use serde::de::Deserializer;
use serde::{Deserialize, Serialize, Serializer};
use vike_marketdata::Symbol;

/// A value of `T` as a peer named it: one this build reads, or its word kept as received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Named<T> {
    /// A word this build reads, as its value.
    Known(T),
    /// A word this build does not read (a newer peer's), interned as received.
    Unknown(Symbol),
}

/// The one reading and the one writing of a typed value's word as a peer writes it: the bytes the `String` field it
/// replaced carried.
pub trait NamedWord: Sized {
    /// The value `word` names, EXACTLY as a reader reads it; `None` for a word this build does not read.
    fn from_wire_word(word: &str) -> Option<Self>;
    /// The word a writer writes for this value.
    fn fmt_wire_word(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result;
    /// That word when it is a `&'static str` (every [`named_word!`](crate::named_word) type's): what the observe
    /// stream's numbered form keys its word number by, so a writer hashes no text (`vike_tradehub_client`'s
    /// `observe_names`). `None` for a word made at the write (an interval's).
    fn static_word(&self) -> Option<&'static str> {
        None
    }
}

impl<T: NamedWord> Named<T> {
    /// `word` read once: [`Named::Known`] when this build reads it, else kept as [`Named::Unknown`].
    #[must_use]
    pub fn from_word(word: &str) -> Self {
        T::from_wire_word(word).map_or_else(|| Named::Unknown(Symbol::new(word)), Named::Known)
    }
}

impl<T> Named<T> {
    /// The value, when this build reads it.
    #[must_use]
    pub fn known(&self) -> Option<&T> {
        match self {
            Named::Known(value) => Some(value),
            Named::Unknown(_) => None,
        }
    }

    /// Whether this build reads the word.
    #[must_use]
    pub fn is_known(&self) -> bool {
        matches!(self, Named::Known(_))
    }
}

impl<T: Copy> Named<T> {
    /// The value, when this build reads it (a copy).
    #[must_use]
    pub fn get(&self) -> Option<T> {
        self.known().copied()
    }
}

impl<T: NamedWord> fmt::Display for Named<T> {
    /// The word: the bytes a peer wrote.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Named::Known(value) => value.fmt_wire_word(f),
            Named::Unknown(word) => f.write_str(word.as_str()),
        }
    }
}

impl<T: NamedWord + Eq> PartialOrd for Named<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<T: NamedWord + Eq> Ord for Named<T> {
    /// By the word, as the `String` it replaced ordered (two values of one word are one value: an unknown word is no
    /// known value's).
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.to_string().cmp(&other.to_string())
    }
}

impl<T: NamedWord> From<&str> for Named<T> {
    /// [`Named::from_word`].
    fn from(word: &str) -> Self {
        Named::from_word(word)
    }
}

impl<T: NamedWord> From<String> for Named<T> {
    /// [`Named::from_word`].
    fn from(word: String) -> Self {
        Named::from_word(&word)
    }
}

impl<T: NamedWord> Serialize for Named<T> {
    /// The word, as a `String` serializes (JSON writes it with no allocation).
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de, T: NamedWord> Deserialize<'de> for Named<T> {
    /// Any string (or UTF-8 bytes), never refused ([`Named::from_word`]); any other shape is the decode error a
    /// `String` field made.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Word<T>(std::marker::PhantomData<T>);
        impl<T: NamedWord> serde::de::Visitor<'_> for Word<T> {
            type Value = Named<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a word")
            }
            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<Named<T>, E> {
                Ok(Named::from_word(word))
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Named<T>, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        d.deserialize_str(Word(std::marker::PhantomData))
    }
}

/// [`NamedWord`] for a type whose reader is an `Option` function and whose word is a `&'static str`, plus its
/// `From<T>` (a typed value is always [`Named::Known`]). Exported for the crates whose words these are not
/// (`vike_execution`'s `PriceSource`), so every impl is spelled once.
#[macro_export]
macro_rules! named_word {
    ($($ty:ty => $read:expr, $write:expr;)+) => {$(
        impl $crate::NamedWord for $ty {
            fn from_wire_word(word: &str) -> ::core::option::Option<Self> {
                ($read)(word)
            }
            fn fmt_wire_word(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(($write)(self))
            }
            fn static_word(&self) -> ::core::option::Option<&'static str> {
                ::core::option::Option::Some(($write)(self))
            }
        }
        impl ::core::convert::From<$ty> for $crate::Named<$ty> {
            fn from(value: $ty) -> Self {
                $crate::Named::Known(value)
            }
        }
    )+};
}

named_word! {
    crate::Venue => crate::Venue::from_word, |v: &crate::Venue| v.word();
    // The FSM word every node writes. The Debug spelling a node before it wrote (`Filled`) went with the observe wire's
    // names form (protocol 6): no node that wrote it can connect any more, so it reads as a word this build does not know.
    crate::OrderStatus => crate::OrderStatus::parse, |s: &crate::OrderStatus| s.as_str();
    crate::StreamDelay => crate::StreamDelay::from_word, |d: &crate::StreamDelay| d.word();
    crate::events::PositionSide => position_side_of, position_side_word;
    crate::NotionalKind => crate::NotionalKind::from_word, |k: &crate::NotionalKind| k.word();
    crate::AccountTier => |w: &str| w.parse().ok(), |t: &crate::AccountTier| t.as_str();
    crate::ReconcileDivergenceKind => crate::ReconcileDivergenceKind::from_word,
        |k: &crate::ReconcileDivergenceKind| k.word();
    crate::AssetClass => crate::AssetClass::from_sql_word, |c: &crate::AssetClass| c.sql_word();
    crate::OrderPegAnchor => crate::OrderPegAnchor::parse, |a: &crate::OrderPegAnchor| a.as_word();
    crate::events::EventKind => crate::events::EventKind::from_wire_tag,
        |k: &crate::events::EventKind| k.wire_tag();
}

impl NamedWord for vike_marketdata::interval::BarInterval {
    fn from_wire_word(word: &str) -> Option<Self> {
        vike_marketdata::interval::BarInterval::from_word(word)
    }
    fn fmt_wire_word(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl From<vike_marketdata::interval::BarInterval>
    for Named<vike_marketdata::interval::BarInterval>
{
    fn from(value: vike_marketdata::interval::BarInterval) -> Self {
        Named::Known(value)
    }
}

/// A position side's word EXACTLY (`PositionSide`'s `Display`: `BOTH`, `LONG`, `SHORT`); any other word is not read,
/// where `PositionSide::from_word_or_both` folds it into `Both`.
fn position_side_of(word: &str) -> Option<crate::events::PositionSide> {
    use crate::events::PositionSide;
    [PositionSide::Both, PositionSide::Long, PositionSide::Short]
        .into_iter()
        .find(|side| position_side_word(side) == word)
}

fn position_side_word(side: &crate::events::PositionSide) -> &'static str {
    use crate::events::PositionSide;
    match side {
        PositionSide::Both => "BOTH",
        PositionSide::Long => "LONG",
        PositionSide::Short => "SHORT",
    }
}

#[path = "named_tests.rs"]
#[cfg(test)]
mod named_tests;
