//! The ASSEMBLY half of the boot restore (`crate::runtime::cold::boot_restore`, decision 0127), white-box:
//! a core assembled over what `crate::replay::RestoreReport::apply_to` would put on its config. The
//! engine snapshots are built by hand from engines the test folds itself, so each case states the
//! journal it stands for.

use super::order_owners_tests::{Events, NOW, assembled, cell, config_on, q_id, sid, spy_mount};
use super::restore_tests::{
    fill_of, heard, open, pass_for, report, rest_one, rest_one_stop, restart, run,
    run_claiming_trigger_orders,
};
use super::*;
use crate::replay::RestoreReport;
use crate::runtime::test_support::{
    core_of, nested, param, params_of, said_note, said_notes, said_times, sampled, word_id,
};
use crate::scratch::Scratch;
use tracing_test::traced_test;
use vike_execution::order_owners::OrderOwnersHook;
use vike_execution::recon::{ReconcileBalanceTolerance, ReconcilePolicy};
use vike_execution::testing::RecordingClient;
use vike_execution::testing::engine_on;
use vike_model::AccountTier;
use vike_model::SymbolId;
use vike_model::Venue;
use vike_model::events::{OrderAccepted, OrderFilled, OrderPartiallyFilled, OrderSubmitted};
use vike_model::{FillReport, OrderStatus, OrderStatusReport};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_tradehub_core::order_owners::ORDER_OWNERS_FILE;

#[path = "boot_restore/engine_snapshots.rs"]
#[cfg(test)]
mod engine_snapshots;

#[path = "boot_restore/tier_refusal.rs"]
#[cfg(test)]
mod tier_refusal;

#[path = "boot_restore/refused_ledgers.rs"]
#[cfg(test)]
mod refused_ledgers;

#[path = "boot_restore/restored_arms.rs"]
#[cfg(test)]
mod restored_arms;

#[path = "boot_restore/adopted_terms.rs"]
#[cfg(test)]
mod adopted_terms;

#[path = "boot_restore/operator_orders.rs"]
#[cfg(test)]
mod operator_orders;

#[path = "boot_restore/gone_at_boot.rs"]
#[cfg(test)]
mod gone_at_boot;

#[path = "boot_restore/gateway_cursor.rs"]
#[cfg(test)]
mod gateway_cursor;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// An engine on `sim`/`BTCUSDT` routed as `route_key` (the venue for the default account).
fn engine(route_key: &str) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    e.route_key = vike_execution::testing::account_key(route_key);
    e
}

/// The `Snapshot` entry of `route_key`'s engine after it folded a `size` position, one fill id and a
/// trading state — what a journal of that engine carries. Its engine was never told its tier, so the
/// snapshot states none: the shape of every journal written before the tier field.
fn journaled(route_key: &str, size: f64, state: TradingState) -> vike_execution::EngineSnapshot {
    journaled_at(route_key, size, state, None)
}

/// [`journaled`] from an engine that was told it ran at `tier` (`None`: nobody told it).
fn journaled_at(
    route_key: &str,
    size: f64,
    state: TradingState,
    tier: Option<vike_model::AccountTier>,
) -> vike_execution::EngineSnapshot {
    // a word ending in the suffix is a stopped engine's tombstone: a stand-in, journaled as that word
    let (key, stand_in) = match route_key.strip_suffix(vike_execution::RETIRED_ROUTE_KEY_SUFFIX) {
        Some(key) => (key, true),
        None => (route_key, false),
    };
    let mut e = engine(key);
    e.stand_in = stand_in;
    if let Some(tier) = tier {
        e.set_tier(tier);
    }
    e.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
    );
    e.account.realized_pnl = 5.0;
    e.account.commissions_paid = 0.5;
    e.seed_seen_trade_ids([
        vike_model::events::TradeId::new(format!("t-{route_key}")).expect("non-empty")
    ]);
    e.trading_state = state;
    e.snapshot_state()
}

/// An engine on `route_key` that was told it runs at `tier` (what the mount does at assembly).
fn engine_at(
    route_key: &str,
    tier: vike_model::AccountTier,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine(route_key);
    e.set_tier(tier);
    e
}

fn short(core: &Core) -> f64 {
    core.hot.engine.position_size(vike_model::events::PositionSide::Both)
}

/// Why each journaled engine was skipped (a `RESTORE ENGINE SKIPPED` note's nested `why`), oldest first.
fn skips(core: &Core) -> Vec<vike_errors::ErrorCode> {
    let words =
        [NoteCoreRestoreId::EngineSkipped.word(), NoteCoreRestoreId::EngineSkippedHeld.word()];
    said_notes(core, &words).iter().map(|code| nested(code, "why")).collect()
}

/// What each skipped book held (a skip note's nested `dropped`): its open positions' count and the positions it lists.
fn dropped(core: &Core) -> Vec<(String, Vec<String>)> {
    let held = said_note(core, NoteCoreRestoreId::EngineSkippedHeld.word());
    let book = |code: &vike_errors::ErrorCode| {
        let dropped = nested(code, "dropped");
        (param(&dropped, "positions"), sampled(&dropped, "listed"))
    };
    held.iter().map(book).collect()
}

/// `(count, listed)` of one dropped book: what a test that read `held N open position(s) [..]` compares.
fn held_book(positions: &str, listed: &[&str]) -> (String, Vec<String>) {
    (positions.to_owned(), listed.iter().map(|p| (*p).to_owned()).collect())
}

/// Whether the journal restore said it put the account state back on `applied` of `engines` journaled engines.
fn put_back(core: &Core, applied: usize, engines: usize) -> bool {
    said_times(core, NoteCoreRestore::EnginesRestored { applied, engines }.error_code()) > 0
}

/// The tier notes the boot said (a flat book skipped, one with resting orders skipped, a book refused), oldest first.
fn tier_notes(core: &Core) -> Vec<vike_errors::ErrorCode> {
    let ids = [
        NoteCoreRestoreId::TierSkipped,
        NoteCoreRestoreId::TierSkippedKept,
        NoteCoreRestoreId::TierRefused,
    ];
    said_notes(core, &ids.map(NoteCoreRestoreId::word))
}

/// The journal's candidate for a resting reduce-only stop at `sim`/`BTCUSDT`, owned by `mount_id`.
fn stop_candidate(order_client_id: &str, mount_id: &str) -> crate::replay::OrderOwnerCandidate {
    crate::replay::OrderOwnerCandidate {
        order_client_id: key(order_client_id),
        mount_id: mount_id.into(),
        venue: Some(vike_model::Venue::Sim),
        symbol: Some("BTCUSDT".into()),
        reduce_only: true,
        trigger_price: Some(90.0),
        tier: Some(vike_model::AccountTier::Demo),
        ..crate::replay::OrderOwnerCandidate::default()
    }
}

/// The venue's report of a resting SELL stop: a bare row, with no reduce-only flag and no trigger
/// price, because a venue report carries neither.
fn stop_report(order_client_id: &str) -> OrderStatusReport {
    OrderStatusReport {
        side: -1,
        order_type: vike_model::OrderType::Stop,
        ..report(&oid(order_client_id), OrderStatus::Accepted)
    }
}

/// A `sim` buy fill of `order_client_id`: `qty` at `px`, under the trade id `tid`.
fn fill_event(
    order_client_id: &str,
    tid: &str,
    qty: f64,
    px: f64,
) -> vike_model::events::FillEvent {
    vike_model::events::FillEvent {
        trade_id: vike_model::events::TradeId::new(tid).expect("a non-empty trade id"),
        order_client_id: key(order_client_id),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 5,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}
