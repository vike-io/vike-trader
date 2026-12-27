//! **A catalog id on our wires is its NUMBER** (the owner's rule of 2026-12-02: our wires carry numbers; text only at a
//! venue's API, in settings or on a person's display): a refusal's id word (`tradehub.starting`, a bridge's
//! `ibkr.symbol.…`) crosses a BINARY form (msgpack, `crate::frame`'s `BodyCodec`, serde's `is_human_readable` false)
//! as its `vike_errors::ErrorId`, the FNV-1a 64 of the word, and a READABLE one (JSON: the accesshub's door, a log,
//! the goldens) as the word, byte for byte what it was.
//!
//! The number is a pure function of the word, never a position in a table: adding an id anywhere moves no other
//! id's number, and a word keeps its number across builds for as long as it is spelled the same (the generator of
//! `vike-errors-table` refuses two ids of one number). `catalog_id_tests.rs` pins that.
//!
//! In a process the id is held as its WORD (`HubRefusal::id`, `HubCallError`'s `id`, a carried refusal's), so a
//! screen, a log and a JSON writer read it as they always did. A reader of a binary form words the number through the
//! process's directory (`vike_errors::catalog_word`: the table a binary that links `vike-errors-table` teaches at its
//! start, and every id the process wrote itself); a number the directory does not hold (a newer build's id in a
//! process with no table) is held as `#` and its 16 hex digits, which writes back as the same number, so nothing of
//! it is lost on a relay. A client DECIDES on an id by its number ([`number_of`], an id enum's `from_number`), never
//! on that spelling.
//!
//! - [`serialize`] / [`deserialize`] (`#[serde(with = "vike_hub_protocol::catalog_id")]`): a `String` field.
//! - [`option`]: an `Option<String>` field.

use std::fmt;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use vike_errors::ErrorId;

/// The mark of an id held by its number alone (the module doc).
const NUMBER_MARK: char = '#';

/// The number `word` crosses a binary form as: the FNV-1a 64 of the word, or the number a `#`-spelled id holds.
#[must_use]
pub fn number_of(word: &str) -> ErrorId {
    held_number(word).unwrap_or_else(|| ErrorId(vike_utility::fnv::fnv1a64(word.as_bytes())))
}

/// The word of the id numbered `number`: the process's directory's (`vike_errors::catalog_word`), else `#` and its
/// 16 hex digits.
#[must_use]
pub fn word_of(number: ErrorId) -> String {
    vike_errors::catalog_word(number)
        .map_or_else(|| format!("{NUMBER_MARK}{:016x}", number.0), |word| word.into_owned())
}

/// The number a `#`-spelled id holds, `None` for a word.
fn held_number(word: &str) -> Option<ErrorId> {
    let hex = word.strip_prefix(NUMBER_MARK)?;
    (hex.len() == 16).then(|| u64::from_str_radix(hex, 16).ok().map(ErrorId)).flatten()
}

/// The id `word` as a field writes it: its number in a binary form (learned by the directory, so this process
/// reads it back), its word in a readable one.
///
/// # Errors
/// What `serializer` raises.
pub fn serialize<S: Serializer>(word: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if serializer.is_human_readable() {
        return serializer.serialize_str(word);
    }
    let number = number_of(word);
    if held_number(word).is_none() {
        vike_errors::learn_catalog_word(number, word);
    }
    serializer.serialize_u64(number.0)
}

/// [`serialize`]'s inverse: a binary form's number (or an older peer's word), a readable form's word. Either is read
/// whatever the form says it is: serde's buffer for an untagged or flattened field reports itself human-readable
/// over a binary body's number.
///
/// # Errors
/// A value that is neither a number nor a text, or what `deserializer` raises.
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    deserializer.deserialize_any(IdVisitor)
}

/// A binary form's id: a number, or the word an older peer wrote.
struct IdVisitor;

impl Visitor<'_> for IdVisitor {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a catalog id's number or word")
    }

    fn visit_u64<E: de::Error>(self, number: u64) -> Result<String, E> {
        Ok(word_of(ErrorId(number)))
    }

    fn visit_str<E: de::Error>(self, word: &str) -> Result<String, E> {
        Ok(word.to_owned())
    }

    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<String, E> {
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))
    }
}

/// An `Option<String>` id field (`#[serde(with = "vike_hub_protocol::catalog_id::option")]`).
pub mod option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// `None`, or the id as [`super::serialize`] writes it.
    ///
    /// # Errors
    /// What `serializer` raises.
    pub fn serialize<S: Serializer>(
        word: &Option<String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        word.as_deref().map(super::Id).serialize(serializer)
    }

    /// [`serialize`]'s inverse.
    ///
    /// # Errors
    /// What [`super::deserialize`] raises.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        Ok(Option::<super::IdIn>::deserialize(deserializer)?.map(|id| id.0))
    }
}

/// An id as [`serialize`] writes it: the element of [`option`].
struct Id<'a>(&'a str);

impl Serialize for Id<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize(self.0, serializer)
    }
}

/// An id as [`deserialize`] reads it.
struct IdIn(String);

impl<'de> Deserialize<'de> for IdIn {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize(deserializer).map(IdIn)
    }
}

#[cfg(test)]
#[path = "catalog_id_tests.rs"]
mod catalog_id_tests;
