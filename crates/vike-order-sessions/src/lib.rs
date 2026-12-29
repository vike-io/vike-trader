//! The order SESSION TABLE and its TEXT half (decision 0317, its amendment of 2026-12-28: the table's code leaves the
//! core's closure).
//!
//! [`OrderSessions`] numbers each (prefix, form) row of our ids and each foreign id once, where a text comes in, and
//! renders a key back to the same bytes. What only this crate holds is the way IN: [`OrderSessions::parse`],
//! [`OrderSessions::lookup`], the row of a prefix read off its text and the foreign intern. The one split of an id's
//! text into its parts ([`vike_model::orders::client_id::OrderIdKeyParts::split`]) stays in vike-model, which writes
//! the journal's ids by it, and yields parts, never a key. The way OUT, the render face
//! (`vike_model::orders::client_id::OrderSessionsRender`), is vike-model's, and is what vike-core, vike-execution and
//! vike-journal hold on the order path; the read face (`vike_model::orders::client_id::OrderSessionsRead`) is what a
//! host and the readers of text it calls hold (the journal's walk, a scope of `with_order_table`, a door's parse), and
//! has no other implementation.
//!
//! ⚠ No crate of vike-core's normal closure may link this one:
//! `crates/vike-ops/tests/architecture/named_run_closure_gate/fences.rs`'s `ORDER_SESSIONS_FENCE` refuses it by name,
//! transitively. That keeps the table's CODE out of the core, and with it the core's last read face (the fence's P9,
//! decision 0317's amendment of 2026-12-29): a core hands its hosts the table by the render face alone, and a host
//! opens it by this crate's type ([`OrderSessions::of_face`]), which vike-core cannot name, so a parse in the core's
//! own code has no receiver and does not compile.

mod table;

pub use table::OrderSessions;
#[cfg(debug_assertions)]
pub use table::parses_on_this_thread;
#[cfg(any(test, feature = "test-support"))]
pub use table::test_support;

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
