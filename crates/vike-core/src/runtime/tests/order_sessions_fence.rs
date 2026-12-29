//! **The core holds the session table's RENDER face alone** (decision 0317 as amended 2026-12-29): no read of an
//! order id's text into a key compiles in vike-core's own code. A parse, a lookup or a row read has no receiver here:
//! the render face carries none (`vike_model::orders::client_id::OrderSessionsRender`), and the core's roots ask the
//! table type for the render face, the constructor and the journal's seal only
//! (`crates/vike-journal/src/order_sessions_journal.rs`'s `OrderSessionsJournal`), never for the read face.
//!
//! This page pins the second half by the COMPILER: [`roots_ask_no_read_face`] names every generic root a host
//! instantiates with its table type under the render bounds alone, so a root that grows an
//! `OrderSessionsRead` bound fails here with `E0277`. The first half is `crate::CoreHandle::order_sessions`'s
//! `compile_fail,E0599` doctest (a parse on the face the core hands out). Neither reads source text.

use crate::history::CoreStepper;
use crate::replay::{
    ExecutionClientJournalReplay, replay_offline, restore_for_boot, restore_from_journal,
};
use crate::runtime::{assemble_core, spawn_core, spawn_core_multi, spawn_core_without_accounts};
use vike_execution::ExecutionClient;
use vike_journal::OrderSessionsJournal;
use vike_model::orders::client_id::OrderSessionsNew;

/// Every generic root of the core, instantiated under bounds that hold no read face: it compiles only while none of
/// them asks for one.
fn roots_ask_no_read_face<S, C>()
where
    S: OrderSessionsJournal + OrderSessionsNew,
    C: ExecutionClient + Send + 'static,
{
    let _ = restore_for_boot::<S>;
    let _ = replay_offline::<S>;
    let _ = restore_from_journal::<S>;
    let _ = spawn_core::<ExecutionClientJournalReplay<S>>;
    let _ = spawn_core::<C>;
    let _ = spawn_core_multi::<C>;
    let _ = spawn_core_without_accounts::<C>;
    let _ = assemble_core::<C>;
    let _ = CoreStepper::<C>::new;
    let _ = crate::snapshot::build::<C>;
}

#[test]
fn the_core_roots_ask_the_table_for_its_render_face_alone() {
    roots_ask_no_read_face::<
        vike_order_sessions::OrderSessions,
        ExecutionClientJournalReplay<vike_order_sessions::OrderSessions>,
    >();
}
