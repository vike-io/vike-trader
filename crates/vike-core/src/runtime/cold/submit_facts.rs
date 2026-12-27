//! COLD: the two fixed facts derived where each is made (`primary_needs_row` at the core's assembly,
//! `strategy_code_of` at the assembly and at a runtime mount), and the role's contract, below. The read every mint
//! pays is `crates/vike-core/src/runtime/hot/submit_facts.rs`'s `mount_strategy_code`.
//!
//! **The submit path's FIXED facts** (the lean order path's L6b, the D5 table's fixed half): what a submit reads that
//! never moves while the core, or the mount slot, lives, written ONCE where it is made and read as kept from then on.
//!
//! No plan generation (`runtime/plans.rs`, decision 0308): nothing moves these facts, so there is no writer to end in
//! `CoreThread::move_plans`. A debug build reads every fact afresh at EVERY read and asserts the kept one equals it, so
//! a writer this list misses fails the first debug test that moves the fact and then submits.
//!
//! # The rows and their one writer each
//!
//! - **Whether the primary's orders need an `OrderFacts::row`** (`CoreHot::primary_needs_row`, read by
//!   `CoreThread::order_client_id_row_needed`): engine 0's route key against its venue, written by `assemble_core`. The
//!   primary is never replaced and both its names are told before it joins.
//! - **A slot's strategy code** (`CoreHot::mount_order_client_id_codes`, read by `CoreThread::mount_strategy_code`
//!   while a mount holds the slot; an empty slot's orders say no code): written by `assemble_core` for
//!   every mount and by `install_mount` beside the slot it appends. A slot is never reused (an unmount empties it, a
//!   mount appends one), and its mount's code is the mount's own.
//!
//! An engine's stated tier and native time release stay live reads (two loads each): a test tells a running core's
//! engine its tier, so they are not fixed while the core lives.

use vike_model::orders::client_id::OrderClientIdStrategyCode;

use super::*;

/// Whether `primary`'s orders need an `OrderFacts::row`: when it is not its venue's DEFAULT account
/// (`CoreThread::order_client_id_row_needed`'s doc).
///
/// How often: once at the core's assembly; a debug build asks it again per order that reads the kept bit
/// (`CoreThread::order_client_id_row_needed`).
pub(crate) fn primary_needs_row<C: ExecutionClient>(primary: &Engine<C>) -> bool {
    !primary.route_key.is_default() || primary.route_key.venue != primary.venue
}

/// `mount`'s strategy code, `NONE` for a mount nobody gave one.
///
/// How often: once per mount at the core's assembly and at a runtime mount; a debug build asks it again per read of a
/// slot's kept code.
pub(crate) fn strategy_code_of(mount: &Mount) -> OrderClientIdStrategyCode {
    mount.order_client_id_code.unwrap_or(OrderClientIdStrategyCode::NONE)
}
