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

/// The process's test order table and its keys (`vike_order_sessions::test_support`), for this crate's OWN unit tests:
/// the table's one file compiled inside this crate (`crate::order_sessions_table`). Every other crate's test names
/// `vike_order_sessions::test_support` (decision 0317's amendment of 2026-12-28: the table is not this crate's).
#[cfg(test)]
pub use crate::order_sessions_table::test_support::{in_table, key, keys, name, table};
