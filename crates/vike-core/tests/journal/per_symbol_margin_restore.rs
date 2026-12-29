//! A BOOT RESTORE keeps an admitted symbol's own margin rate (`SymbolAdmission::initial_margin_requirement`).
//!
//! Run 1 admits a 1x spot symbol on an engine whose engine-wide initial margin is 0.25 (4x), holds a
//! position on it and stops. Run 2 is the production restart (`restore_for_boot` +
//! `RestoreReport::apply_to`, then a new core built from the SAME settings: engine-wide 0.25, no
//! per-symbol rows, because a restore never writes the limits). Until the node's re-admission lands,
//! the restored symbol must still be margined at ITS rate, not the engine-wide one: that is the
//! restore carrying `initial_margin_by_symbol[symbol]` back with the admitted symbol (`restore_admitted_symbols`).
//! Pinned through what an operator reads and what the gate does:
//!
//! - the published block: `margin_used` and the position's leverage are the symbol's own (1x);
//! - the gate: a 400-notional buy that passes at 0.25 is REFUSED (`insufficient-margin`) at the
//!   restored 1.0;
//! - the node's re-admission with NO rate removes the row (the admission is the complete statement of
//!   it), one with `Some(0.5)` puts one back.
//!
//! Dyadic figures throughout, compared by `to_bits`.

use crate::scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use vike_core::replay::restore_for_boot;
use vike_core::{CoreConfig, CoreHandle, JournalConfig, spawn_core};
use vike_execution::{Command, CoreSnapshot, QuoteUpdate, VenueBlock};
use vike_marketdata::TickQuote;
use vike_model::OrderIntent;
use vike_model::{OrderRequest, OrderType, RefusalOrderDenial, TradingState};
use vike_order_sessions::test_support::key;

use crate::kit::engines::margined_sim_engine;
use crate::kit::events::sim_bare_fill_on;
use crate::kit::handle::{denied_by, wait_for_snapshot};
use crate::kit::journal::journal_at;
use crate::kit::requests::sim_admission;

const SPOT: &str = "SPOT_A";

// The settings of BOTH runs are `margined_sim_engine(0.5, 0.5, 0.25)`: engine-wide 0.25, tick and lot
// 0.5. No per-symbol row: those come only from an admission (and, after a restart, from the restore).

fn config(journal: Option<JournalConfig>) -> CoreConfig {
    let t = Arc::new(AtomicI64::new(0));
    CoreConfig {
        seed_cash: 400.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        journal,
        ..CoreConfig::default()
    }
}

/// The market at 50 (what values a restored position: a restore carries no marks).
fn spot_quote() -> QuoteUpdate {
    QuoteUpdate {
        venue: vike_model::Venue::Sim,
        symbol: SPOT.into(),
        quote: TickQuote {
            timestamp: 1,
            local_timestamp: 1,
            bid: 50.0,
            ask: 50.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: SPOT.into(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }
}

/// Buy 4 @ 100 on the spot symbol: 400 notional, so 400 of margin at 1x, 200 at 0.5 and 100 at 0.25.
fn buy_400(order_client_id: &str) -> Command {
    Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: SPOT.into(),
        side: 1,
        qty: 4.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    })))
}

fn block(snap: &CoreSnapshot) -> &VenueBlock {
    &snap.portfolio.venues[0]
}

/// [`block`] for a wait predicate: the placeholder snapshot the cell holds before the first real
/// build has no venue block at all.
fn try_block(snap: &CoreSnapshot) -> Option<&VenueBlock> {
    snap.portfolio.venues.first()
}

/// The spot position's published leverage (`None` on the placeholder, or with no such position).
fn spot_leverage(snap: &CoreSnapshot) -> Option<f64> {
    try_block(snap)?.positions.iter().find(|p| p.symbol == SPOT).map(|p| p.leverage)
}

/// Run 1: the admission stating `rate`, the position, a clean stop; waits until the block shows
/// `margin_used` of margin at `leverage`.
fn first_run(dir: &Path, rate: Option<f64>, margin_used: f64, leverage: f64) {
    let handle = spawn_core(
        margined_sim_engine(0.5, 0.5, 0.25),
        config(Some(journal_at(dir, 1 << 20, 1_000))),
    );
    let cell = handle.snapshot_cell();
    handle.send_command(sim_admission(SPOT, 50.0, rate));
    handle.event_sender().blocking_send(sim_bare_fill_on(SPOT, "spot1", 2.0, 50.0)).unwrap();
    wait_for_snapshot(&cell, 5, "the spot position at its rate", |s| {
        try_block(s).is_some_and(|b| b.margin_used == margin_used)
            && spot_leverage(s) == Some(leverage)
    });
    handle.shutdown_and_join();
}

/// Run 2: the production restart over `dir`, with the market handed in (a restore carries none).
/// Returns once the restored position is PRICED, so a margin figure read next is the real one, and
/// the row the journal's snapshot held for the spot symbol.
fn restart(dir: &Path) -> (CoreHandle, Arc<arc_swap::ArcSwap<CoreSnapshot>>, Option<f64>) {
    let tmp = Scratch::created("margin-rate-restore-tmp");
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(dir, 1 << 20, 1_000)),
        &tmp,
        42,
        &[],
    )
    .expect("the journal reads");
    let journaled_row = restore.restored_engines()[0]
        .limits
        .symbol_rows
        .initial_margin(vike_marketdata::Symbol::new(SPOT));
    let mut config = config(None);
    restore.apply_to(&mut config);
    let handle = spawn_core(margined_sim_engine(0.5, 0.5, 0.25), config);
    let cell = handle.snapshot_cell();
    handle.tick_sender().quote(spot_quote()).unwrap();
    handle.send_command(Command::SetTradingState(TradingState::Active));
    wait_for_snapshot(&cell, 5, "the restored position priced", |s| {
        try_block(s).is_some_and(|b| b.missing_prices == 0) && spot_leverage(s).is_some()
    });
    (handle, cell, journaled_row)
}

/// **The headline.** After the restart, before any re-admission, the symbol is margined at its own
/// 1x: the block says so (margin and leverage) and the gate refuses an order that only the
/// engine-wide 0.25 would let through.
#[test]
fn a_restart_keeps_the_symbols_own_margin_rate_until_the_node_readmits_it() {
    let dir = Scratch::reserved("margin-rate-restore");
    first_run(&dir, Some(1.0), 100.0, 1.0);
    let (handle, cell, journaled_row) = restart(&dir);
    assert_eq!(
        journaled_row.map(f64::to_bits),
        Some(1.0_f64.to_bits()),
        "the journal's snapshot holds the row"
    );

    let snap = cell.load_full();
    assert_eq!(
        block(&snap).margin_used.to_bits(),
        100.0_f64.to_bits(),
        "2 * 50 at 1x, not at 0.25"
    );
    assert_eq!(spot_leverage(&snap).map(f64::to_bits), Some(1.0_f64.to_bits()));

    // 400 notional: 400 of margin at the restored 1x against 300 free (400 - 100) → refused. At
    // the engine-wide 0.25 it would be 100 → passed.
    handle.send_command(buy_400("o1"));
    wait_for_snapshot(&cell, 5, "the refusal", |s| {
        denied_by(s, "o1", RefusalOrderDenial::InsufficientMargin)
    });
    assert!(cell.load_full().orders.iter().all(|o| o.order_client_id != key("o1")));

    // The node's re-admission states no rate (an exchange that no longer reports a leverage for the
    // symbol): the admission is the whole statement of the row, so it is REMOVED and the engine-wide
    // 0.25 margins the position again (2 x 50 x 0.25).
    handle.send_command(sim_admission(SPOT, 50.0, None));
    wait_for_snapshot(&cell, 5, "the removed row", |s| spot_leverage(s) == Some(4.0));
    assert_eq!(block(&cell.load_full()).margin_used.to_bits(), 25.0_f64.to_bits());

    // …and one that states 0.5 puts a row back: 2x, margin 50, and the order the restored 1x refused
    // now passes (200 of margin against 350 free).
    handle.send_command(sim_admission(SPOT, 50.0, Some(0.5)));
    wait_for_snapshot(&cell, 5, "the replaced row", |s| spot_leverage(s) == Some(2.0));
    assert_eq!(block(&cell.load_full()).margin_used.to_bits(), 50.0_f64.to_bits());
    handle.send_command(buy_400("o3"));
    wait_for_snapshot(&cell, 5, "the order to rest at 2x", |s| {
        s.orders.iter().any(|o| o.order_client_id == key("o3") && o.status.is_live())
    });
    handle.shutdown_and_join();
}

/// The control: a restore of a journal whose admission stated NO rate leaves no row, and the symbol
/// is margined at the engine-wide 0.25 after the restart exactly as before it.
#[test]
fn a_symbol_admitted_without_a_rate_stays_at_the_engine_wide_rate_across_a_restart() {
    let dir = Scratch::reserved("margin-rate-restore-none");
    first_run(&dir, None, 25.0, 4.0);
    let (handle, cell, journaled_row) = restart(&dir);
    assert_eq!(journaled_row, None, "no rate stated, no row written");
    let snap = cell.load_full();
    assert_eq!(block(&snap).margin_used.to_bits(), 25.0_f64.to_bits());
    assert_eq!(spot_leverage(&snap).map(f64::to_bits), Some(4.0_f64.to_bits()));
    handle.send_command(buy_400("o1"));
    wait_for_snapshot(&cell, 5, "the order to rest at 4x", |s| {
        s.orders.iter().any(|o| o.order_client_id == key("o1") && o.status.is_live())
    });
    handle.shutdown_and_join();
}
