//! Test helpers that several crates' tests carried as identical private copies, each moved here
//! once. A helper joins only when every copy was the same code after renaming; one whose copies
//! differ in any constant is not a duplicate and stays with its crate.
//!
//! ⚠ **The source-walking gates read this module as PRODUCTION code.** Its
//! `any(test, feature = "test-support")` gate is deliberately not one of
//! `vike_utility::libm_walk::cfg_test_ranges`'s test-item markers (that module's doc says why: the
//! code ships whenever the feature is on). So nothing here may call a platform transcendental, read
//! the clock, the environment or a temp directory, or bake in a path at compile time — and a helper
//! that needs the CONSUMER's directory takes it as a parameter, because a compile-time manifest
//! path here would name THIS crate's directory for every consumer. The same goes for an instant: a
//! helper whose copies computed a time from the clock takes that time as a parameter instead, and
//! one whose copies minted a scratch directory under the system temp
//! directory moves only its tree-writing half here, leaving the directory to the caller's
//! `vike_paths::scratch::ScratchDir`.
//!
//! Gated like `OrderBrokerMock` and `scan`: a default build compiles none of it, and a consumer
//! enables `vike-model/test-support` on a DEV edge only.

pub mod bars;
pub mod corpus;
pub mod etxtbsy;
pub mod file;
pub mod instruments;
pub mod maker;
pub mod reports;
pub mod text;

use std::sync::{Arc, LazyLock};

use crate::orders::client_id::{OrderIdKey, OrderSessions};

/// The process's test order table ([`table`]).
static TABLE: LazyLock<Arc<OrderSessions>> = LazyLock::new(|| Arc::new(OrderSessions::new()));

/// **The process's test order table**, the one [`key`] parses into. ONE for every thread, as a core's one table is
/// (decision 0317): a double the core thread calls renders what the test thread keyed. A builder that shares its
/// sessions (`vike_execution`'s `OrderRegistry::share_sessions`) adopts it, so a test's keys and the code's are one
/// table's: a key means something only under the table that gave it. nextest runs each test in a process of its own.
pub fn table() -> Arc<OrderSessions> {
    Arc::clone(&TABLE)
}

/// `text`'s key in the [`table`]: a test's `key("c1")`. Not counted as a parse, so `parses_on_this_thread` still
/// counts the code's parses alone.
pub fn key(text: &str) -> OrderIdKey {
    TABLE.parse_uncounted(text)
}

/// The text `key` names in the [`table`]: [`key`]'s way back, what a test compares or prints.
pub fn name(key: OrderIdKey) -> crate::OrderClientId {
    TABLE.render(key)
}

/// `f` with the [`table`] in scope (`with_order_table`): where a test serializes or reads a key itself, as the
/// journal's and the wire's own scopes do for the code.
pub fn in_table<R>(f: impl FnOnce() -> R) -> R {
    crate::orders::client_id::with_order_table(&table(), f)
}

/// [`key`] of each text, in order.
pub fn keys(texts: &[&str]) -> Vec<OrderIdKey> {
    texts.iter().map(|text| key(text)).collect()
}
