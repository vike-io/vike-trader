//! A journaled PER-SYMBOL MARGIN RATE (`SymbolAdmission::initial_margin_requirement`) replays deterministically.
//!
//! The rate rides the journaled `Command::AdmitSymbol`, writes the symbol's `initial_margin_by_symbol` row, and
//! `RiskLimits::initial_margin_for` puts that row ahead of the engine-wide rate in the gate's buying power, so a
//! replay that did not re-apply the row would admit or refuse orders differently and fail the fence.
//! The scenario is built so the decisions DISCRIMINATE: the engine-wide rate is 0.25 (4x), the
//! account's equity is 400, and an order of 600 notional passes at 0.25 (margin 150) and is refused
//! (`insufficient-margin`, margin 600) at 1.0.
//!
//! 1. admit `SPOT_A` at 1.0 and `PERP_B` with no rate (it stays at the engine-wide 0.25);
//! 2. buy 6 `SPOT_A` @ 100: REFUSED at its 1x;
//! 3. buy 6 `PERP_B` @ 100: passes at the engine-wide 4x and rests (150 committed);
//! 4. re-admit `SPOT_A` at 0.5 (a repeat admission replaces the row);
//! 5. buy 4 `SPOT_A` @ 100: passes at 0.5 (margin 200 against 250 free) where it would be refused at
//!    its old 1.0 (margin 400);
//! 6. both orders fill.
//!
//! The registry the replay reproduces holds the two orders that passed and not the one refused, and
//! the replayed limits hold exactly `SPOT_A: 0.5`: nothing is written for `PERP_B`, which stated no
//! rate. The fence runs in four shapes, so the base `Snapshot` falls before the first admission, between
//! the refused order and the re-admission, and after the re-admission (the base then carries the
//! row, because `from_snapshot` restores every limit).

use crate::scratch::Scratch;
use std::path::Path;

use vike_core::spawn_core;
use vike_execution::Command;
use vike_journal::{Journal, JournalRecord};
use vike_model::OrderIntent;
use vike_model::events::{Event, FillEvent, PositionSide, TradeId};
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::test_support::key;

use crate::kit::engines::{journaled_config, margined_sim_engine};
use crate::kit::events::sim_bare_fill;
use crate::kit::requests::sim_admission;

const SPOT_A: &str = "SPOT_A";
const PERP_B: &str = "PERP_B";

fn buy(order_client_id: &str, symbol: &str, qty: f64) -> Command {
    Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    })))
}

fn fill(tid: &str, order_client_id: &str, symbol: &str, qty: f64) -> Event {
    Event::Fill(FillEvent {
        trade_id: TradeId::new(tid).expect("test trade ids are non-empty"),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        side: 1,
        last_qty: qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: PositionSide::Both,
    })
}

enum Step {
    Command(Command),
    RecordedEvent(Event),
}

/// The eight journaled records of the scenario, in order.
fn scenario() -> Vec<Step> {
    vec![
        Step::Command(sim_admission(SPOT_A, 100.0, Some(1.0))),
        Step::Command(sim_admission(PERP_B, 100.0, None)),
        Step::Command(buy("oA1", SPOT_A, 6.0)),
        Step::Command(buy("oB1", PERP_B, 6.0)),
        Step::Command(sim_admission(SPOT_A, 100.0, Some(0.5))),
        Step::Command(buy("oA2", SPOT_A, 4.0)),
        Step::RecordedEvent(fill("fB1", "oB1", PERP_B, 6.0)),
        Step::RecordedEvent(fill("fA2", "oA2", SPOT_A, 4.0)),
    ]
}

/// `pad` leading half-unit fills of the mounted symbol at 1.0 (a notional of a fraction of a unit:
/// they trip the cadence `Snapshot` without taking any margin the scenario's orders count on).
fn run(dir: &Path, pad: usize, snapshot_every: u64) {
    let handle = spawn_core(
        margined_sim_engine(0.5, 0.5, 0.25),
        journaled_config(dir, 400.0, snapshot_every),
    );
    let sender = handle.event_sender();
    for i in 0..pad {
        sender.blocking_send(sim_bare_fill(&format!("pad{i}"), 0.5, 1.0)).unwrap();
    }
    for step in scenario() {
        match step {
            Step::Command(c) => handle.send_command(c),
            Step::RecordedEvent(e) => sender.blocking_send(e).unwrap(),
        }
    }
    handle.shutdown_and_join();
}

/// The last `Snapshot`'s engine: what the LIVE run ended as (the exit snapshot every clean stop writes).
fn live_end(dir: &Path) -> vike_execution::EngineSnapshot {
    Journal::read_all(dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { mut engines, .. } => engines.pop(),
            _ => None,
        })
        .expect("the journal holds a Snapshot")
}

fn assert_replays_to_the_live_run(tag: &str, pad: usize, snapshot_every: u64) {
    let dir = Scratch::reserved(tag);
    run(&dir, pad, snapshot_every);
    let live = live_end(&dir);

    let out = vike_core::replay::replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("the fence holds");
    assert!(out.records > 0 && out.snaps_compared >= 1);
    let engine = &out.engines[0];

    // The row: SPOT_A's replacement stands, PERP_B (no rate stated) has none, and the replay agrees
    // with the live run on the whole map.
    assert_eq!(
        engine
            .limits
            .symbol_rows
            .initial_margin(vike_marketdata::Symbol::new(SPOT_A))
            .map(f64::to_bits),
        Some(0.5_f64.to_bits())
    );
    assert!(
        engine.limits.symbol_rows.initial_margin(vike_marketdata::Symbol::new(PERP_B)).is_none(),
        "a symbol that states no rate gets no row"
    );
    assert_eq!(engine.limits.symbol_rows.initial_margins().len(), 1);
    assert_eq!(
        engine.limits.symbol_rows.initial_margins(),
        live.limits.symbol_rows.initial_margins(),
        "replay == live"
    );
    assert_eq!(
        engine.limits.initial_margin_requirement,
        Some(0.25),
        "the engine-wide rate is untouched"
    );

    // The decisions that rode the rows: the refused order never registered, the two that passed did.
    let order_client_ids: Vec<&str> = engine.registry.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(
        order_client_ids,
        ["oB1", "oA2"],
        "oA1 was refused at 1x; oB1 and the 0.5x oA2 passed"
    );
    let sizes: Vec<(&str, f64)> = engine
        .account
        .positions
        .iter()
        .filter(|((_, s, _), _)| s.as_str() == SPOT_A || s.as_str() == PERP_B)
        .map(|((_, s, _), p)| (s.as_str(), p.size))
        .collect();
    assert_eq!(sizes, [(PERP_B, 6.0), (SPOT_A, 4.0)]);
}

/// The whole scenario after the base `Snapshot` (four pad fills trip it): every admission, order and
/// fill is re-applied by the replay.
#[test]
fn a_margin_rate_admitted_after_the_replay_base_is_re_applied_and_fenced() {
    assert_replays_to_the_live_run("margin-rate-tail", 4, 4);
}

/// The base falls after the two admissions: it already holds the 1.0 row, and the refused order, the
/// re-admission and the rest are the tail.
#[test]
fn a_base_holding_the_row_replays_the_refusal_and_the_replacement() {
    assert_replays_to_the_live_run("margin-rate-base-admits", 0, 2);
}

/// The base falls after the re-admission: the 0.5 row is BEFORE the base and rides the snapshot;
/// only the order at 0.5 and the fills are replayed.
#[test]
fn a_replacement_before_the_replay_base_rides_the_snapshot() {
    assert_replays_to_the_live_run("margin-rate-base-replaced", 0, 5);
}

/// The base falls after the first rested order: the tail re-applies the replacement, and the second
/// order must see 0.5 and not the 1.0 the base holds.
#[test]
fn a_replacement_in_the_tail_replaces_the_row_the_base_holds() {
    assert_replays_to_the_live_run("margin-rate-base-resting", 0, 4);
}

/// A margin figure that is not a number is journaled as `null` (`serde_json` writes a non-finite float
/// that way), which reads back as NO figure. The live engine therefore has to treat it as no figure
/// too, or the fence breaks: an engine that REFUSED the admission (the old `bad-im-requirement`) would
/// not have the symbol, and the replay, reading `null`, would admit it. A first-sight NaN admits the
/// symbol with no row; a NaN after a real figure removes the row, exactly as a `None` does.
#[test]
fn a_margin_rate_that_is_not_a_number_replays_as_the_live_run_took_it() {
    let dir = Scratch::reserved("margin-rate-nan");
    let handle =
        spawn_core(margined_sim_engine(0.5, 0.5, 0.25), journaled_config(&dir, 400.0, 1024));
    handle.send_command(sim_admission(SPOT_A, 100.0, Some(f64::NAN)));
    handle.send_command(sim_admission(PERP_B, 100.0, Some(0.5)));
    handle.send_command(sim_admission(PERP_B, 100.0, Some(f64::NAN)));
    handle.shutdown_and_join();
    let live = live_end(&dir);
    assert_eq!(live.extra_symbols, [SPOT_A, PERP_B], "the live run admitted both");
    assert!(
        !live.limits.symbol_rows.holds_initial_margins(),
        "and holds no row: the 0.5 was removed"
    );

    let out = vike_core::replay::replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("the fence holds");
    let engine = &out.engines[0];
    assert_eq!(engine.extra_symbols, live.extra_symbols, "replay == live");
    assert_eq!(
        engine.limits.symbol_rows.initial_margins(),
        live.limits.symbol_rows.initial_margins(),
        "replay == live"
    );
}

/// The stamps: a journal whose admissions state a margin rate is v20 (a v19 reader would margin the
/// symbol at the engine-wide rate), while the same admission stating none leaves the segment at the
/// v19 an ordinary admission needs, even with the margin lane armed.
#[test]
fn only_an_admission_that_states_a_rate_raises_the_header_to_20() {
    let stated = Scratch::reserved("margin-rate-v20");
    run(&stated, 0, 1024);
    // its orders' folds are reported (format 33); the admission alone needs no more than the typed base
    assert_eq!(Journal::latest_segment_version(&stated).unwrap(), Some(50));

    let none = Scratch::reserved("margin-rate-v19");
    let handle =
        spawn_core(margined_sim_engine(0.5, 0.5, 0.25), journaled_config(&none, 400.0, 1024));
    handle.send_command(sim_admission(PERP_B, 100.0, None));
    handle.shutdown_and_join();
    assert_eq!(Journal::latest_segment_version(&none).unwrap(), Some(50));
}
