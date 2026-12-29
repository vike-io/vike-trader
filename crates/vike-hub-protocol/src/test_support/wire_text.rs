//! **The text a message puts on a wire, by where it sits** (`test-support` only: test code). The owner's rule
//! (2026-12-02): our wires and the journal carry typed NUMBERS; text only at a venue's own API, in settings or on a
//! person's display. serde's default writes an enum as its variant NAME (rmp-serde, positional or named, and
//! serde_json alike), so a new enum field goes out as text unless someone gives it a code (the sandbox pipe's
//! `venue_code`), and no round-trip test notices: the sandbox pipe's market day did, until F0 found ~280 instructions a
//! row a hook (2026-12-16).
//!
//! [`text_sites`] serializes a message through a probe serializer and answers every place it wrote text, one line a
//! place: an enum as `<where>: <Enum> variant` (a unit variant is a string, a variant with a payload a one-key map
//! named by it), a string as `<where>: text`, a string map key as `<where> key: text`. `<where>` is the struct field
//! (`Bar.symbol`), the enum variant's payload (`Hook::Bar.0`, `BrokerCall::Place.label`), a newtype's inside
//! (`OrderId.0`), or `(root)`; a list, an option or a map value keeps its parent's. A named island
//! (`child_pipe::named`, msgpack bytes inside the message) is read back and each string inside it is
//! `<where> island <keys>: text`. Struct field KEYS are not values and are never listed: decision 0107's amendment
//! decides them.
//!
//! [`assert_pinned`] holds a wire's sites to its pinned list both ways: a site the list does not hold is new text on
//! the wire (give it a number, or pin it with its reason), a row no sample writes any more is stale (a fix landed:
//! take the row off). Each row carries its reason; the shared ones are the consts below.

use std::collections::BTreeSet;
use std::fmt::{self, Display};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde::ser;

use super::Goldens;

/// A value that crosses as text today where a number would do (the inventory of 2026-12-16). A code changes the
/// wire's bytes, which waits for the owner's yes (decision 0107), so the row stays until that change takes it off.
pub const DEBT: &str = "debt: a number would do; a code changes the wire's bytes (the owner's yes)";
/// Text a person wrote (a label, a tag, a path, a strategy's own words), which no number replaces.
pub const USER: &str = "user text";
/// A venue's own id or word, kept as the venue said it (its order id, its trade id).
pub const VENUE: &str = "a venue's own id or word";
/// Words for a person: an error's or a refusal's text, a log line, a reason.
pub const PERSON: &str = "words for a person";
/// Another party's words (a venue's, a child's, the OS's, a library's), carried as a `vike_errors::Foreign`: never
/// ours, so no code replaces them.
pub const FOREIGN: &str = "another party's words, carried as a foreign value";
/// A setting's own words: a strategy's params as its TOML says them, a profile, a setting row.
pub const SETTINGS: &str = "a setting's own words";
/// A name declared once (per connection, per child, per table) and numbered from then on.
pub const ONCE: &str = "a name declared once, numbered after";
/// The same-build handshake's build string.
pub const BUILD: &str = "the build check's own words";

/// Every place `msg` writes text (the module doc), sorted.
///
/// # Panics
/// When `msg`'s `Serialize` fails, as it would on the wire.
#[must_use]
pub fn text_sites<T: Serialize + ?Sized>(msg: &T) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    if let Err(e) = msg.serialize(Probe { found: &mut found, at: "(root)".to_owned() }) {
        panic!("the probe could not serialize the message: {e}");
    }
    found
}

/// [`text_sites`] of every message, together.
#[must_use]
pub fn text_sites_of<'a, T: Serialize + 'a>(
    msgs: impl IntoIterator<Item = &'a T>,
) -> BTreeSet<String> {
    msgs.into_iter().flat_map(text_sites).collect()
}

/// [`text_sites`] of every frame of a committed golden file (`crate::test_support`'s, one JSON frame body a line),
/// each decoded as this build's `T`: a protocol whose goldens cover every variant of its enums (their coverage
/// check) has every variant probed here too.
///
/// # Panics
/// When a line does not decode as `T` (the goldens' own round-trip test says why).
#[must_use]
pub fn golden_text_sites<T: DeserializeOwned + Serialize>(
    goldens: &Goldens,
    rel: &str,
) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in goldens.lines(rel) {
        let frame: T = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("{rel} holds a line that does not decode ({e}): {line}"));
        found.extend(text_sites(&frame));
    }
    found
}

/// Hold `found` (a wire's sites over its samples) to `pinned` (`(site, reason)` rows) both ways (the module doc).
///
/// # Panics
/// On a site `pinned` does not hold, or a row `found` does not: the message lists both, the new ones ready to paste.
pub fn assert_pinned(wire: &str, found: &BTreeSet<String>, pinned: &[(&str, &str)]) {
    let held: BTreeSet<&str> = pinned.iter().map(|(site, _)| *site).collect();
    let new: Vec<&String> = found.iter().filter(|site| !held.contains(site.as_str())).collect();
    let stale: Vec<&str> = held.iter().copied().filter(|site| !found.contains(*site)).collect();
    if new.is_empty() && stale.is_empty() {
        return;
    }
    let mut says = format!(
        "the {wire} writes text its pinned list does not say (vike_hub_protocol::wire_text):\n"
    );
    if !new.is_empty() {
        says.push_str(
            "NEW text on the wire: give the value a number (a code, as `venue_code` gives a venue), or pin it with \
             its reason when it is user text, a venue's own id or words for a person:\n",
        );
        for site in &new {
            says.push_str(&format!("    ({site:?}, DEBT),\n"));
        }
    }
    if !stale.is_empty() {
        says.push_str("STALE rows (no sample writes them any more: a fix landed, or a sample was lost): take them off:\n");
        for site in &stale {
            says.push_str(&format!("    {site:?}\n"));
        }
    }
    panic!("{says}");
}

/// The probe's error: only a message's own `Serialize` raises one.
#[derive(Debug)]
pub struct ProbeError(String);

impl Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProbeError {}

impl ser::Error for ProbeError {
    fn custom<T: Display>(msg: T) -> Self {
        ProbeError(msg.to_string())
    }
}

/// The serializer: it writes nothing and notes each text at `at`.
struct Probe<'a> {
    found: &'a mut BTreeSet<String>,
    at: String,
}

/// A compound value under way: its own fields' places start from `at`.
struct Compound<'a> {
    found: &'a mut BTreeSet<String>,
    /// The place of the compound itself (a list's items and a map's values keep it).
    at: String,
    /// The type a field's place is named under (`Struct`, `Enum::Variant`); `None` for a list or a map.
    under: Option<String>,
    index: usize,
}

impl<'a> Probe<'a> {
    fn text(self) -> Result<(), ProbeError> {
        self.found.insert(format!("{}: text", self.at));
        Ok(())
    }

    fn variant(&mut self, name: &str) {
        self.found.insert(format!("{}: {name} variant", self.at));
    }

    fn compound(self, under: Option<String>) -> Compound<'a> {
        Compound { found: self.found, at: self.at, under, index: 0 }
    }

    /// The msgpack bytes of a named island, read back: each string value inside it, by the keys down to it.
    fn island(self, bytes: &[u8]) {
        let Ok(value) = rmp_serde::from_slice::<serde_json::Value>(bytes) else { return };
        fn walk(found: &mut BTreeSet<String>, at: &str, keys: &str, value: &serde_json::Value) {
            match value {
                serde_json::Value::String(_) => {
                    found.insert(format!("{at} island{keys}: text"));
                }
                serde_json::Value::Array(items) => {
                    items.iter().for_each(|item| walk(found, at, keys, item));
                }
                serde_json::Value::Object(map) => {
                    for (key, item) in map {
                        walk(found, at, &format!("{keys}.{key}"), item);
                    }
                }
                _ => {}
            }
        }
        walk(self.found, &self.at, "", &value);
    }
}

impl Compound<'_> {
    /// A probe for the next field (`key`) or item of this compound.
    fn field(&mut self, key: Option<&str>) -> Probe<'_> {
        let at = match (&self.under, key) {
            (Some(under), Some(key)) => format!("{under}.{key}"),
            (Some(under), None) => format!("{under}.{}", self.index),
            (None, _) => self.at.clone(),
        };
        self.index += 1;
        Probe { found: self.found, at }
    }
}

impl<'a> ser::Serializer for Probe<'a> {
    type Ok = ();
    type Error = ProbeError;
    type SerializeSeq = Compound<'a>;
    type SerializeTuple = Compound<'a>;
    type SerializeTupleStruct = Compound<'a>;
    type SerializeTupleVariant = Compound<'a>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = Compound<'a>;
    type SerializeStructVariant = Compound<'a>;

    /// As msgpack's (rmp-serde's default), so a type that writes a binary form there is probed in that form.
    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, _: bool) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_i8(self, _: i8) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_i16(self, _: i16) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_i32(self, _: i32) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_i64(self, _: i64) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_i128(self, _: i128) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_u8(self, _: u8) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_u16(self, _: u16) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_u32(self, _: u32) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_u64(self, _: u64) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_u128(self, _: u128) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_f32(self, _: f32) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_f64(self, _: f64) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_char(self, _: char) -> Result<(), ProbeError> {
        self.text()
    }
    fn serialize_str(self, _: &str) -> Result<(), ProbeError> {
        self.text()
    }
    fn collect_str<T: Display + ?Sized>(self, _: &T) -> Result<(), ProbeError> {
        self.text()
    }
    fn serialize_bytes(self, bytes: &[u8]) -> Result<(), ProbeError> {
        self.island(bytes);
        Ok(())
    }
    fn serialize_none(self) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), ProbeError> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), ProbeError> {
        Ok(())
    }
    fn serialize_unit_variant(
        mut self,
        name: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<(), ProbeError> {
        self.variant(name);
        Ok(())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<(), ProbeError> {
        value.serialize(Probe { found: self.found, at: format!("{name}.0") })
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        mut self,
        name: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), ProbeError> {
        self.variant(name);
        value.serialize(Probe { found: self.found, at: format!("{name}::{variant}.0") })
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Compound<'a>, ProbeError> {
        Ok(self.compound(None))
    }
    fn serialize_tuple(self, _: usize) -> Result<Compound<'a>, ProbeError> {
        Ok(self.compound(None))
    }
    fn serialize_tuple_struct(
        self,
        name: &'static str,
        _: usize,
    ) -> Result<Compound<'a>, ProbeError> {
        Ok(self.compound(Some(name.to_owned())))
    }
    fn serialize_tuple_variant(
        mut self,
        name: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a>, ProbeError> {
        self.variant(name);
        Ok(self.compound(Some(format!("{name}::{variant}"))))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Compound<'a>, ProbeError> {
        Ok(self.compound(None))
    }
    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Compound<'a>, ProbeError> {
        Ok(self.compound(Some(name.to_owned())))
    }
    fn serialize_struct_variant(
        mut self,
        name: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a>, ProbeError> {
        self.variant(name);
        Ok(self.compound(Some(format!("{name}::{variant}"))))
    }
}

impl ser::SerializeSeq for Compound<'_> {
    type Ok = ();
    type Error = ProbeError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ProbeError> {
        value.serialize(self.field(None))
    }
    fn end(self) -> Result<(), ProbeError> {
        Ok(())
    }
}

impl ser::SerializeTuple for Compound<'_> {
    type Ok = ();
    type Error = ProbeError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ProbeError> {
        value.serialize(self.field(None))
    }
    fn end(self) -> Result<(), ProbeError> {
        Ok(())
    }
}

impl ser::SerializeTupleStruct for Compound<'_> {
    type Ok = ();
    type Error = ProbeError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ProbeError> {
        value.serialize(self.field(None))
    }
    fn end(self) -> Result<(), ProbeError> {
        Ok(())
    }
}

impl ser::SerializeTupleVariant for Compound<'_> {
    type Ok = ();
    type Error = ProbeError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ProbeError> {
        value.serialize(self.field(None))
    }
    fn end(self) -> Result<(), ProbeError> {
        Ok(())
    }
}

impl ser::SerializeMap for Compound<'_> {
    type Ok = ();
    type Error = ProbeError;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), ProbeError> {
        let at = format!("{} key", self.at);
        key.serialize(Probe { found: self.found, at })
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ProbeError> {
        value.serialize(self.field(None))
    }
    fn end(self) -> Result<(), ProbeError> {
        Ok(())
    }
}

impl ser::SerializeStruct for Compound<'_> {
    type Ok = ();
    type Error = ProbeError;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), ProbeError> {
        value.serialize(self.field(Some(key)))
    }
    fn skip_field(&mut self, _: &'static str) -> Result<(), ProbeError> {
        Ok(())
    }
    fn end(self) -> Result<(), ProbeError> {
        Ok(())
    }
}

impl ser::SerializeStructVariant for Compound<'_> {
    type Ok = ();
    type Error = ProbeError;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), ProbeError> {
        value.serialize(self.field(Some(key)))
    }
    fn end(self) -> Result<(), ProbeError> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "wire_text_tests.rs"]
mod tests;
