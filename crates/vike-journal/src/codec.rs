//! The TYPED journal payload, format 39 (decision 0316; the spec the owner approved on 2026-12-02): a record is a
//! positional ROW of numbers, its identity words named through a per-segment dictionary, and text only where a person
//! reads it.
//!
//! - **Rows, not maps.** Every struct is `len`, `n`, a presence bitmap, then its present positions in order
//!   ([`wire`]): no field name and no enum word is written, and an absent position keeps its slot, so nothing shifts.
//! - **Venues are codes** from the workspace's ONE venue code table (`vike_model::Venue::code`, the numbers the stream's
//!   keyed tick frames carry too), never the discriminant, never reused; this crate keeps no table of its own. A
//!   field typed `vike_model::Venue` (an order request's, an event's) reads a roster venue only: a word off the roster
//!   there (format 39 can still spell one, as `0` and the word) REFUSES the record, and the walk ends at it. No build
//!   writes one into a request.
//! - **Symbols, assets, account labels, mount ids and the other identity words are dictionary ids** ([`dictionary`]):
//!   one table per SEGMENT, its entries written in a dictionary frame before their first use, and one inside every
//!   `Snapshot`, so a segment, and a `Snapshot`, decodes alone. A stale id can never resolve to another instrument.
//! - **Our own order client ids are numbers** ([`order_client_id`]): the text around one number, and the number;
//!   every other id, and every venue-assigned id, is kept as its verbatim bytes.
//! - **Text stays only where a person reads it**: refusal reasons, labels and a strategy file's path. A law's state and
//!   a strategy's parameters are opaque self-describing blobs ([`fields`]'s `Blob`).
//! - **Codes are written out** ([`tables`], [`enums`], [`records`]), append-only, and pinned by golden bytes
//!   (`codec_tests.rs`).
//!
//! The writer writes every segment it begins in this format (`crate::format::BASE_VERSION` is
//! `crate::format::TYPED_VERSION`; `crates/vike-journal/src/writer/append.rs`'s `frame_typed` frames a record behind the
//! dictionary frame its first words need), and every reader walks a typed segment through `crate::frame`'s
//! `walk_frames_until`, the segment's
//! dictionary collected from its header. Every older format keeps its own reader unchanged (`crate::frame`'s `decode`:
//! JSON for 31..=33, named msgpack for 34..=38).

pub(crate) mod dictionary;
pub(crate) mod enums;
pub(crate) mod fields;
pub(crate) mod laws;
pub(crate) mod order_client_id;
pub(crate) mod records;
pub(crate) mod rows;
pub(crate) mod tables;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod test_support;
pub(crate) mod wire;

#[path = "codec_tests.rs"]
#[cfg(test)]
mod codec_tests;
