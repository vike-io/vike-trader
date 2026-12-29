//! **The account holds its position on the engine's lot** (the owner's ruling of 2026-12-22): a fill whose sum lands
//! within float dust of a whole number of lots (`vike_model::RiskLimits::grid_for`) books that number of lots
//! (`vike_model::FillOutcome::on_lot`), so long 0.3 sold 0.1 on a 0.1 lot is exactly 0.2, as the venue holds it. A size
//! truly off the lot, and every size with no lot, is the raw sum; a close ends at exactly 0.

use vike_execution::testing::{EngineBuilder, RecordingClient};
use vike_execution::{Engine, EventBusOutbox, EventHandler};
use vike_model::events::{Event, FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::{RiskLimits, Venue};
use vike_order_sessions::OrderSessions;

const VENUE: Venue = Venue::Binance;
const BTC: &str = "BTCUSDT.P";
const NOW: i64 = 1_000;

/// An engine on BTC whose gate holds it to `lot`.
fn engine_on(lot: Option<f64>) -> Engine<RecordingClient<OrderSessions>> {
    let limits = RiskLimits { lot_size: lot, ..RiskLimits::new() };
    let mut e: Engine<RecordingClient<OrderSessions>> =
        EngineBuilder { venue: VENUE, symbol: BTC.into(), limits, ..Default::default() }.build();
    e.now_ms = NOW;
    e
}

/// Fold fill number `n` of BTC, `side` · `last_qty` at 100.
fn fold_fill(e: &mut Engine<RecordingClient<OrderSessions>>, n: usize, side: i32, last_qty: f64) {
    let fill = FillEvent {
        trade_id: TradeId::new(format!("t{n}")).expect("a non-empty trade id"),
        order_client_id: Default::default(),
        venue: VENUE,
        symbol: BTC.into(),
        side,
        last_qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: NOW,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    let _ = e.on_event(&Event::Fill(fill), &mut EventBusOutbox::default());
}

/// The account's position of BTC after each of `fills` (side, quantity) is folded, on `lot`.
fn sizes(lot: Option<f64>, fills: &[(i32, f64)]) -> Vec<u64> {
    let mut e = engine_on(lot);
    let mut sizes = Vec::new();
    for (n, &(side, last_qty)) in fills.iter().enumerate() {
        fold_fill(&mut e, n, side, last_qty);
        sizes.push(e.account.positions.values().next().map_or(0.0, |p| p.size).to_bits());
    }
    sizes
}

fn bits(sizes: &[f64]) -> Vec<u64> {
    sizes.iter().map(|s| s.to_bits()).collect()
}

const LOT: Option<f64> = Some(0.1);

#[test]
fn a_fill_within_dust_of_the_lot_books_that_many_lots() {
    assert_eq!(sizes(LOT, &[(1, 0.3), (-1, 0.1)]), bits(&[0.3, 0.2]), "long 0.3, 0.1 sold");
    assert_eq!(sizes(LOT, &[(1, 0.1), (1, 0.2)]), bits(&[0.1, 0.3]), "0.1 and 0.2 bought");
    assert_eq!(sizes(LOT, &[(-1, 0.3), (1, 0.1)]), bits(&[-0.3, -0.2]), "a short alike");
}

#[test]
fn a_size_off_the_lot_or_with_no_lot_is_the_raw_sum() {
    assert_eq!(sizes(LOT, &[(1, 0.3), (-1, 0.05)]), bits(&[0.3, 0.3 - 0.05]), "0.25 on a 0.1 lot");
    assert_eq!(sizes(None, &[(1, 0.3), (-1, 0.1)]), bits(&[0.3, 0.3 - 0.1]), "no lot");
    assert_eq!(sizes(None, &[(1, 0.1), (1, 0.2)]), bits(&[0.1, 0.1 + 0.2]), "no lot");
}

/// **The position keeps the lot its fill was put on, and a restore states it again** (`vike_execution::PositionEntry`'s
/// `lot`, decision 0346, site #50): the lot the publish copies onto the row a reader beside the gate reads a close on.
/// With no lot, none is kept. The journal form carries none (`serde(skip)`), and both an engine rebuilt from it and the
/// boot restore onto a running engine state the grid's (`Engine::state_lot`).
#[test]
fn the_position_keeps_its_lot_and_a_restore_states_it_again() {
    let held = |e: &Engine<RecordingClient<OrderSessions>>| {
        e.account.positions.values().next().and_then(|p| p.lot)
    };
    for lot in [LOT, None] {
        let mut e = engine_on(lot);
        fold_fill(&mut e, 0, 1, 0.3);
        assert_eq!(held(&e), lot, "the fill's lot");
        let json = serde_json::to_string(&e.journal_snapshot()).expect("a snapshot encodes");
        let snap: vike_execution::EngineSnapshot = serde_json::from_str(&json).expect("decodes");
        assert_eq!(snap.account.positions.first().map(|(_, p)| p.lot), Some(None), "unwritten");
        let back = Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("restores");
        assert_eq!(held(&back), lot, "rebuilt from the snapshot");
        let mut booted = engine_on(lot);
        booted.restore_runtime_state(&snap);
        assert_eq!(held(&booted), lot, "the boot restore");
    }
}

#[test]
fn a_close_on_the_lot_ends_at_exactly_zero() {
    assert_eq!(sizes(LOT, &[(1, 0.1), (1, 0.2), (-1, 0.3)]), bits(&[0.1, 0.3, 0.0]));
    assert_eq!(sizes(LOT, &[(1, 0.3), (-1, 0.1), (-1, 0.2)]), bits(&[0.3, 0.2, 0.0]));
}

/// **A reader beside the gate reads a reduce on the lot as the gate does** (`Engine::cover_on_lot_of_key`,
/// `vike_model::reduce_on_lot`): a book still holding a fill's float dust (`0.3 - 0.1`, restored from before the ruling)
/// covers a close of 0.2 on a 0.1 lot, and a book of 0.3 covers a close sized `0.1 + 0.2`, so an order the journal could
/// not record still leaves when it closes (`Engine::leaves_unrecorded`). An order that adds reads both as they stand;
/// with no lot the dust stands and the close is past the position.
#[test]
fn a_reader_beside_the_gate_reads_a_reduce_on_the_lot() {
    let holding = |size: f64, lot: Option<f64>| {
        let limits = RiskLimits { lot_size: lot, ..RiskLimits::new() };
        let mut e: Engine<RecordingClient<OrderSessions>> =
            EngineBuilder { venue: VENUE, symbol: BTC.into(), limits, ..Default::default() }
                .build();
        e.account.positions.insert(
            (vike_model::InstrumentKey::new(VENUE, BTC), PositionSide::Both),
            vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
        );
        e
    };
    let close = |qty: f64| vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("close"),
        venue: VENUE,
        symbol: BTC.into(),
        side: -1,
        qty,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    let none = vike_model::orders::client_id::OrderIdKey::EMPTY;
    let read = |e: &Engine<RecordingClient<OrderSessions>>, side: i32, qty: f64| {
        let (position, qty) = e.cover_on_lot_of_key(BTC.into(), (side, qty, false), &none);
        (position.to_bits(), qty.to_bits())
    };
    let bits = |a: f64, b: f64| (a.to_bits(), b.to_bits());

    let dusty = holding(0.3 - 0.1, LOT);
    assert_eq!(read(&dusty, -1, 0.2), bits(0.2, 0.2), "a reduce reads the position on its lot");
    assert_eq!(
        read(&dusty, 1, 0.1 + 0.2),
        bits(0.3 - 0.1, 0.1 + 0.2),
        "an add reads both as they stand"
    );
    assert!(dusty.leaves_unrecorded(&close(0.2)), "the close of 0.2 is covered");
    let whole = holding(0.3, LOT);
    assert_eq!(read(&whole, -1, 0.1 + 0.2), bits(0.3, 0.3), "and the size asked on its lot");
    assert!(whole.leaves_unrecorded(&close(0.1 + 0.2)), "a close sized 0.1 + 0.2 is covered");

    let raw = holding(0.3 - 0.1, None);
    assert_eq!(read(&raw, -1, 0.2), bits(0.3 - 0.1, 0.2), "no lot: as they stand");
    assert!(!raw.leaves_unrecorded(&close(0.2)), "no lot: 0.2 is past the position");
}

// **The engine states a lot where it can change, and only there** (`Engine`'s `state_lot`, `ExecutionClient::on_lot`;
// `RecordingClient::lots` is its one observable): its assembly, a symbol joining it, an admission's grid and a release.
// A fill states none. Each test pins one site: `crate::admit_symbol`'s engine is BTCUSDT on a lot of 0.001, ETH's
// admission a row of 0.0001.

/// The lots stated since the last read, `(symbol, lot)`.
fn stated(e: &mut Engine<RecordingClient<OrderSessions>>) -> Vec<(String, f64)> {
    std::mem::take(&mut e.client.lots)
}

fn lot(symbol: &str, lot: f64) -> (String, f64) {
    (symbol.to_string(), lot)
}

#[test]
fn the_assembly_and_a_pushed_extra_symbol_state_their_lot() {
    let mut e = crate::admit_symbol::engine();
    assert_eq!(stated(&mut e), vec![lot("BTCUSDT", 0.001)], "the assembly");
    e.push_extra_symbol("SOLUSDT".into());
    assert_eq!(stated(&mut e), vec![lot("SOLUSDT", 0.001)], "the mount's lot, its own grid none");
}

#[test]
fn setting_the_extra_symbols_states_each_ones_lot() {
    let mut e = crate::admit_symbol::engine();
    stated(&mut e);
    e.set_extra_symbols(vec!["SOLUSDT".into(), "XRPUSDT".into()]);
    assert_eq!(stated(&mut e), vec![lot("SOLUSDT", 0.001), lot("XRPUSDT", 0.001)]);
}

#[test]
fn an_admission_states_the_lot_of_the_row_it_writes() {
    let mut e = crate::admit_symbol::engine();
    assert_eq!(e.admit_symbol(&crate::admit_symbol::eth()), vike_execution::AdmitOutcome::Admitted);
    assert_eq!(stated(&mut e).last(), Some(&lot("ETHUSDT", 0.0001)), "its own row, last");
    let eth = crate::admit_symbol::eth();
    let refreshed = vike_execution::SymbolAdmission {
        grid: vike_model::SymbolGrid { lot_size: Some(0.05), ..eth.grid.clone() },
        ..eth
    };
    assert_eq!(e.admit_symbol(&refreshed), vike_execution::AdmitOutcome::Refreshed);
    assert_eq!(stated(&mut e), vec![lot("ETHUSDT", 0.05)], "its row refreshed");
}

/// A statement of the mount's grid alone (a datahub grid move, `vike_execution::SymbolAdmission::mount_grid`) states
/// the mount's new lot and the lot of every extra symbol that falls back to it (no row of its own), never one an
/// admission gave its own row.
#[test]
fn a_mount_grid_move_states_its_lot_and_each_extra_symbols_falling_back_to_it() {
    let mut e = crate::admit_symbol::engine();
    e.set_extra_symbols(vec!["SOLUSDT".into(), "XRPUSDT".into()]);
    assert_eq!(e.admit_symbol(&crate::admit_symbol::eth()), vike_execution::AdmitOutcome::Admitted);
    stated(&mut e);
    let grid = vike_model::SymbolGrid {
        tick_size: Some(0.1),
        lot_size: Some(0.01),
        ..vike_model::SymbolGrid::default()
    };
    let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Binance);
    let moved = vike_execution::SymbolAdmission::mount_grid(route_key, "BTCUSDT", grid);
    assert_eq!(e.admit_symbol(&moved), vike_execution::AdmitOutcome::Mounted);
    let all = vec![lot("BTCUSDT", 0.01), lot("SOLUSDT", 0.01), lot("XRPUSDT", 0.01)];
    assert_eq!(stated(&mut e), all, "ETH keeps its own row");
}

/// A DECLARED leg's row that states no lot of its own takes the mount's (`RiskLimits::grid_for`), so a mount grid move
/// re-states it too; a declared row with its own lot keeps it and is not re-stated.
#[test]
fn a_mount_grid_move_states_a_declared_legs_lot_when_its_row_has_none() {
    let mut e = crate::admit_symbol::engine();
    e.set_extra_symbols(vec!["DOGEUSDT".into(), "ADAUSDT".into()]);
    for (symbol, lot_size) in [("DOGEUSDT", None), ("ADAUSDT", Some(1.0))] {
        let row = vike_model::SymbolGrid {
            tick_size: Some(0.5),
            lot_size,
            on_demand: false,
            ..Default::default()
        };
        e.gate.limits.symbol_rows.set_grid(symbol.into(), row);
    }
    assert_eq!(e.gate.limits.grid_for("DOGEUSDT".into()).lot_size, Some(0.001), "the mount's lot");
    stated(&mut e);
    let grid = vike_model::SymbolGrid {
        tick_size: Some(0.1),
        lot_size: Some(0.01),
        ..vike_model::SymbolGrid::default()
    };
    let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Binance);
    let moved = vike_execution::SymbolAdmission::mount_grid(route_key, "BTCUSDT", grid);
    assert_eq!(e.admit_symbol(&moved), vike_execution::AdmitOutcome::Mounted);
    let all = vec![lot("BTCUSDT", 0.01), lot("DOGEUSDT", 0.01)];
    assert_eq!(stated(&mut e), all, "ADA keeps its own lot");
}

#[test]
fn a_release_states_the_lot_the_symbol_falls_back_to() {
    let mut e = crate::admit_symbol::engine();
    assert_eq!(e.admit_symbol(&crate::admit_symbol::eth()), vike_execution::AdmitOutcome::Admitted);
    stated(&mut e);
    assert_eq!(e.unadmit_symbol("ETHUSDT"), vike_execution::UnadmitOutcome::Released);
    assert_eq!(stated(&mut e), vec![lot("ETHUSDT", 0.001)], "the mount's lot again");
}

#[test]
fn a_fill_states_no_lot() {
    let mut e = crate::admit_symbol::engine();
    e.now_ms = NOW;
    stated(&mut e);
    let fill = FillEvent {
        trade_id: TradeId::new("t0").expect("a non-empty trade id"),
        order_client_id: Default::default(),
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 0.001,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: NOW,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    let _ = e.on_event(&Event::Fill(fill), &mut EventBusOutbox::default());
    assert_eq!(e.account.positions.values().next().map(|p| p.size), Some(0.001), "it folded");
    assert!(stated(&mut e).is_empty());
}
