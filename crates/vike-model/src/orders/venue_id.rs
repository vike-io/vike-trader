//! **[`OrderVenueId`]: the id a VENUE gives an order, as a VALUE** (the order-id family of `OrderClientId` /
//! `OrderVenueId` / `OrderCoreId`; the FIELD stays named `venue_order_id`, a journal and wire key).
//!
//! A transparent newtype over the [`CompactString`] the fields held: 24 bytes, inline up to 24 bytes of text and on
//! the heap past that, so an accept copies no heap string for the ids most venues give.
//!
//! Serialized as the same string, byte for byte, in every format (`serde(transparent)` over `compact_str`'s serde): a
//! journal, a snapshot and a frame read and write what they did when the field was a `CompactString` or a `String`
//! (`crates/vike-model/src/orders/venue_id_tests.rs`'s `every_owner_keeps_the_bytes_its_text_field_wrote`).
//!
//! **Text is a boundary, not a key**, as for `OrderClientId`: no `Deref` to `str`, no `Borrow<str>` and no comparison
//! with text. A venue's text becomes an id once, where it enters (a bridge's mapper, a stored row's read), and
//! [`OrderVenueId::as_str`] is for a text boundary: a log line, a venue's wire, serde, a stored column.

use std::fmt;

use compact_str::CompactString;

/// A venue's own id of an order (the module doc). Empty for a venue that named none.
#[derive(
    Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
#[repr(transparent)]
pub struct OrderVenueId(CompactString);

impl OrderVenueId {
    /// The id `text`.
    #[inline]
    pub fn new(text: &str) -> Self {
        OrderVenueId(CompactString::new(text))
    }

    /// The id's text.
    #[inline]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Whether the id is empty (a venue that named none).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<&str> for OrderVenueId {
    #[inline]
    fn from(text: &str) -> Self {
        OrderVenueId::new(text)
    }
}

impl From<&String> for OrderVenueId {
    #[inline]
    fn from(text: &String) -> Self {
        OrderVenueId::new(text)
    }
}

impl From<String> for OrderVenueId {
    #[inline]
    fn from(text: String) -> Self {
        OrderVenueId(CompactString::from(text))
    }
}

impl From<CompactString> for OrderVenueId {
    #[inline]
    fn from(text: CompactString) -> Self {
        OrderVenueId(text)
    }
}

impl From<OrderVenueId> for String {
    #[inline]
    fn from(id: OrderVenueId) -> Self {
        id.0.into_string()
    }
}

impl fmt::Display for OrderVenueId {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl fmt::Debug for OrderVenueId {
    /// The text's `Debug` (quoted), as the `CompactString` and `String` fields printed.
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

#[cfg(test)]
#[path = "venue_id_tests.rs"]
mod tests;
