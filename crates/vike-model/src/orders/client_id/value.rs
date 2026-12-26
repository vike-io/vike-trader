//! **[`OrderClientId`]: an order client id as a VALUE** (the identity seam's PR 7, the order-id family of
//! `OrderClientId` / `OrderVenueId` / `OrderCoreId`; the FIELD stays named `order_client_id`, a journal and wire key).
//!
//! Every id this workspace mints is at most 32 characters (decision 0270), so it is held inline in 32 bytes with its
//! length kept ([`arrayvec::ArrayString`]): a clone is a copy of the buffer, never an allocation, and
//! [`OrderClientId::as_str`] reads no byte. A foreign id longer than that (an order a venue names that this node did not
//! mint) is held on the heap. **One text has ONE form**: every constructor is inline iff the text fits. 40 bytes. (A
//! zero-padded 32-byte form with no length word, `tinystr::TinyAsciiStr`, was measured first: its `as_str` finds the
//! length by a byte scan, and the core rose 4 instructions a bar over main where this form drops 19.)
//!
//! Serialized as the same string, byte for byte, in every format: a journal, a snapshot and a frame read and write
//! what they did when the field was a `String`.
//!
//! **Text is a boundary, not a key.** No `Deref` to `str` and no `Borrow<str>`: text becomes an id once at the door,
//! and a table keyed by the type is looked up by the type. [`OrderClientId::as_str`] is for a text boundary: a log
//! line, a venue's wire, serde, the strategy SDK's lent rows.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

use arrayvec::ArrayString;

/// The longest order client id held inline: every id this workspace mints (decision 0270).
pub const ORDER_CLIENT_ID_INLINE_LEN: usize = 32;

/// An order client id: inline up to [`ORDER_CLIENT_ID_INLINE_LEN`] bytes, on the heap past that (the module doc).
#[derive(Clone)]
pub struct OrderClientId(Repr);

#[derive(Clone)]
enum Repr {
    /// At most [`ORDER_CLIENT_ID_INLINE_LEN`] bytes, its length kept: `as_str` reads no byte.
    Inline(ArrayString<ORDER_CLIENT_ID_INLINE_LEN>),
    /// A longer text (never one the inline arm can hold).
    Heap(Box<str>),
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<OrderClientId>() == 40, "OrderClientId is 40 bytes");

impl OrderClientId {
    /// The id `text`.
    #[inline]
    pub fn new(text: &str) -> Self {
        match ArrayString::from(text) {
            Ok(inline) => OrderClientId(Repr::Inline(inline)),
            Err(_) => OrderClientId(Repr::Heap(text.into())),
        }
    }

    /// The id a mint built inline (`format.rs`'s `IdBuffer`).
    pub(super) fn of_inline(inline: ArrayString<ORDER_CLIENT_ID_INLINE_LEN>) -> Self {
        OrderClientId(Repr::Inline(inline))
    }

    /// The id's text.
    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Repr::Inline(inline) => inline.as_str(),
            Repr::Heap(heap) => heap,
        }
    }

    /// The text's length in bytes.
    #[inline]
    pub fn len(&self) -> usize {
        self.as_str().len()
    }

    /// Whether the id is empty (an order nobody named yet).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.as_str().is_empty()
    }

    /// Append `text`, staying inline while the whole id can be: the mint writes its id here.
    pub fn push_str(&mut self, text: &str) {
        if let Repr::Inline(inline) = &mut self.0
            && inline.try_push_str(text).is_ok()
        {
            return;
        }
        let mut grown = String::with_capacity(self.len() + text.len());
        grown.push_str(self.as_str());
        grown.push_str(text);
        self.0 = Repr::Heap(grown.into_boxed_str());
    }

    /// Empty the id, keeping it inline.
    #[inline]
    pub fn clear(&mut self) {
        self.0 = Repr::Inline(ArrayString::new());
    }

    /// Whether the id's text is `text`.
    #[inline]
    fn is_text(&self, text: &str) -> bool {
        self.as_str() == text
    }
}

impl Default for OrderClientId {
    #[inline]
    fn default() -> Self {
        OrderClientId(Repr::Inline(ArrayString::new()))
    }
}

impl fmt::Write for OrderClientId {
    #[inline]
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text);
        Ok(())
    }
}

impl From<&str> for OrderClientId {
    #[inline]
    fn from(text: &str) -> Self {
        OrderClientId::new(text)
    }
}

impl From<&String> for OrderClientId {
    #[inline]
    fn from(text: &String) -> Self {
        OrderClientId::new(text)
    }
}

impl From<String> for OrderClientId {
    #[inline]
    fn from(text: String) -> Self {
        match ArrayString::from(&text) {
            Ok(inline) => OrderClientId(Repr::Inline(inline)),
            Err(_) => OrderClientId(Repr::Heap(text.into_boxed_str())),
        }
    }
}

impl From<&OrderClientId> for OrderClientId {
    #[inline]
    fn from(id: &OrderClientId) -> Self {
        id.clone()
    }
}

impl From<OrderClientId> for String {
    #[inline]
    fn from(id: OrderClientId) -> Self {
        match id.0 {
            Repr::Inline(inline) => inline.as_str().to_owned(),
            Repr::Heap(heap) => heap.into_string(),
        }
    }
}

impl AsRef<str> for OrderClientId {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for OrderClientId {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for OrderClientId {}

impl PartialEq<str> for OrderClientId {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.is_text(other)
    }
}

impl PartialEq<&str> for OrderClientId {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.is_text(other)
    }
}

impl PartialEq<String> for OrderClientId {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        self.is_text(other)
    }
}

impl PartialEq<OrderClientId> for str {
    #[inline]
    fn eq(&self, other: &OrderClientId) -> bool {
        other.is_text(self)
    }
}

impl PartialEq<OrderClientId> for &str {
    #[inline]
    fn eq(&self, other: &OrderClientId) -> bool {
        other.is_text(self)
    }
}

impl PartialEq<OrderClientId> for String {
    #[inline]
    fn eq(&self, other: &OrderClientId) -> bool {
        other.is_text(self)
    }
}

impl Hash for OrderClientId {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialOrd for OrderClientId {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OrderClientId {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl fmt::Display for OrderClientId {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl fmt::Debug for OrderClientId {
    /// The text's `Debug` (quoted), as the `String` field printed.
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl serde::Serialize for OrderClientId {
    #[inline]
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for OrderClientId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Text;
        impl serde::de::Visitor<'_> for Text {
            type Value = OrderClientId;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an order client id string")
            }
            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<OrderClientId, E> {
                Ok(OrderClientId::new(text))
            }
            fn visit_string<E: serde::de::Error>(self, text: String) -> Result<OrderClientId, E> {
                Ok(OrderClientId::from(text))
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<OrderClientId, E> {
                std::str::from_utf8(bytes)
                    .map(OrderClientId::new)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))
            }
        }
        deserializer.deserialize_str(Text)
    }
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
