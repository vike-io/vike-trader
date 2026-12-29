//! The BOOT RESTORE (`vike_core::replay::restore_for_boot`, decision 0127), end to end: a real core
//! journals, stops (or "crashes"), and the next boot restores from that directory — refolded across
//! several engines, from a torn tail, from a broken journal (moved aside), from a tail of waker
//! records — and says how deep it went.
//!
//! The assembly half (precedence, engines by route key, paper books, lost held exits, the price at
//! adoption) is white-box in `src/runtime/tests/boot_restore.rs`, `order_owners.rs` and
//! `restore.rs`; these gate what only a journal on disk can show.

use crate::scratch::Scratch;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use vike_model::Venue;
use vike_order_sessions::test_support::key;

use vike_core::replay::{
    NoteCoreJournalCounts, NoteCoreJournalOutcome, NoteCoreJournalRestore,
    NoteCoreJournalRestoreId, RestoreOutcome, restore_for_boot,
};
use vike_core::{CoreConfig, JournalConfig, spawn_core, spawn_core_multi};
use vike_execution::recon::{ReconcileBalanceTolerance, ReconcileMode, ReconcilePolicy};
use vike_execution::testing::RecordingClient;
use vike_execution::{Command, CoreSnapshot, ExecutionClient, Ingest, ReconcileReports};
use vike_journal::{
    Journal, JournalCorruptCause, JournalFileConfig, JournalSnapshotParts, end_of_frames, fnv1a32,
};
use vike_model::OrderIntent;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{Event, FillEvent, OrderAccepted, OrderSubmitted, TradeId};
use vike_model::mount_id_with;
use vike_model::test_support::file::plant;
use vike_model::{
    AccountTier, OrderClientId, OrderRequest, OrderStatus, OrderStatusReport, OrderType,
};

use crate::kit::doubles::RestOnce;
use crate::kit::engines::sim_engine;
use crate::kit::events::{sim_bare_fill, sim_quote};
use crate::kit::handle::wait_for;
use crate::kit::journal::{build_source_journal, counter_clock, journal_at, records};
use crate::kit::requests::sim_limit;
use vike_core::testkit::mount_of;
use vike_execution::testing::engine_on;

#[path = "boot_restore/arm_walk.rs"]
mod arm_walk;
#[path = "boot_restore/control_door_orders.rs"]
mod control_door_orders;
#[path = "boot_restore/engines_and_accounts.rs"]
mod engines_and_accounts;
#[path = "boot_restore/paper_book_orders.rs"]
mod paper_book_orders;
#[path = "boot_restore/restore_outcomes.rs"]
mod restore_outcomes;
#[path = "boot_restore/segments_and_tails.rs"]
mod segments_and_tails;

/// A 1 MiB segment config for a journal a test opens by hand (the default pre-allocates 64 MiB).
fn small_file() -> JournalFileConfig {
    JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 }
}

/// A bare external fill on `venue`/`symbol` (no order client id): it folds into that engine's position and
/// fill dedup, exactly as `sim_bare_fill` does on `sim`.
fn bare_fill_on(venue: &str, symbol: &str, tid: &str, qty: f64, px: f64) -> Event {
    Event::Fill(FillEvent {
        trade_id: TradeId::new(tid).expect("a non-empty trade id"),
        order_client_id: Default::default(),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: symbol.into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(px),
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// Every engine's positions. ⚠ NOT `CoreSnapshot::positions`, which mirrors the PRIMARY engine only
/// (`crates/vike-core/src/snapshot/build.rs`'s `build`): an extra engine's positions are on its own
/// `portfolio.venues` block.
fn every_position(s: &CoreSnapshot) -> Vec<&vike_execution::PositionView> {
    s.portfolio.venues.iter().flat_map(|v| v.positions.iter()).collect()
}

/// The highest-indexed segment file of `dir`.
fn last_segment(dir: &Path) -> PathBuf {
    let mut segments: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| {
            let p = e.unwrap().path();
            let name = p.file_name()?.to_str()?.to_string();
            (name.starts_with("journal-") && name.ends_with(".vjl")).then_some(p)
        })
        .collect();
    segments.sort();
    segments.pop().expect("the journal wrote a segment")
}
