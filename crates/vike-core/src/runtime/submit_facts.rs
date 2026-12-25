//! HOT: runs on every order of a usual run (`mount_strategy_code`, read at each mint); no split without an F0.
//! **The submit path's FIXED facts** (the lean order path's L6b, the D5 table's fixed half): what a submit reads that
//! never moves while the core, or the mount slot, lives, written ONCE where it is made and read as kept from then on.
//!
//! No plan generation (`runtime/plans.rs`, decision 0308): nothing moves these facts, so there is no writer to end in
//! `CoreThread::move_plans`. A debug build reads every fact afresh at EVERY read and asserts the kept one equals it, so
//! a writer this list misses fails the first debug test that moves the fact and then submits.
//!
//! # The rows and their one writer each
//!
//! - **Whether the primary's orders need an `order_client_id_venue` row** (`CoreHot::primary_needs_row`, read by
//!   `CoreThread::order_client_id_row_needed`): engine 0's route key against its venue, written by `assemble_core`. The
//!   primary is never replaced and both its names are told before it joins.
//! - **A slot's strategy code** (`CoreHot::mount_order_client_id_codes`, read by `CoreThread::order_client_id_who`
//!   while a mount holds the slot; an empty slot's orders say no code, as before): written by `assemble_core` for
//!   every mount and by `install_mount` beside the slot it appends. A slot is never reused (an unmount empties it, a
//!   mount appends one), and its mount's code is the mount's own.
//!
//! An engine's stated tier and native time release stay live reads (two loads each): a test tells a running core's
//! engine its tier, so they are not fixed while the core lives.

use super::*;
use vike_model::orders::client_id::OrderClientIdStrategyCode;

/// Whether `primary`'s orders need an `order_client_id_venue` row: when it is not its venue's DEFAULT account
/// (`CoreThread::order_client_id_row_needed`'s doc).
pub(crate) fn primary_needs_row<C: ExecutionClient>(primary: &Engine<C>) -> bool {
    !primary.route_key.is_default() || primary.route_key.venue != primary.venue
}

/// `mount`'s strategy code, `NONE` for a mount nobody gave one.
pub(crate) fn strategy_code_of(mount: &Mount) -> OrderClientIdStrategyCode {
    mount.order_client_id_code.unwrap_or(OrderClientIdStrategyCode::NONE)
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount slot `slot`'s strategy code while a mount holds it, `NONE` otherwise: the code kept since the slot was
    /// made, no read of the mount itself. A debug build reads the mount's and asserts they are equal (the module doc).
    #[inline]
    pub(crate) fn mount_strategy_code(&self, slot: usize) -> OrderClientIdStrategyCode {
        let code = match self.hot.mounts.get(slot) {
            Some(Some(_)) => self.hot.mount_order_client_id_codes[slot],
            _ => OrderClientIdStrategyCode::NONE,
        };
        debug_assert_eq!(
            code,
            self.hot
                .mounts
                .get(slot)
                .and_then(Option::as_ref)
                .map_or(OrderClientIdStrategyCode::NONE, |m| strategy_code_of(m)),
            "slot {slot}'s strategy code moved after the slot was made"
        );
        code
    }
}
