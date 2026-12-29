//! `Engine::apply_snapshot` writes the venue-REPORTED margin mode + isolated wallet from
//! `ReconcileSnapshot.position_margin` (index-aligned with `positions`, like `position_sides`)
//! onto the seeded `PositionEntry`. An EMPTY `position_margin` (a venue that reports no margin
//! info) carries the prior entry's mode forward; a venue that DOES report is the mode authority:
//! a Cross report flips a stale local Isolated back to Cross.

use vike_execution::testing::RecordingClient;
use vike_execution::{Engine, PositionEntry, ReconcileSnapshot};
use vike_model::MarginMode;
use vike_model::events::PositionSide;
use vike_order_sessions::OrderSessions;

use vike_execution::testing::EngineBuilder;

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    EngineBuilder::default().build()
}

fn pos(e: &Engine<RecordingClient<OrderSessions>>, side: PositionSide) -> PositionEntry {
    *e.account
        .positions
        .get(&(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), side))
        .expect("position seeded")
}

/// A reported Isolated mode + wallet lands on the entry; a same-snapshot Cross row stays Cross/None.
#[test]
fn reported_margin_mode_is_written() {
    let mut e = engine();
    let snap = ReconcileSnapshot {
        positions: vec![("BTCUSDT".to_string(), 1.5)],
        position_average_price: vec![("BTCUSDT".to_string(), 100.0)],
        position_margin: vec![("BTCUSDT".to_string(), MarginMode::Isolated, Some(75.0))],
        ..Default::default()
    };
    e.apply_snapshot(&snap);
    let p = pos(&e, PositionSide::Both);
    assert_eq!(p.size, 1.5);
    assert_eq!(p.margin_mode, MarginMode::Isolated);
    assert_eq!(p.isolated_margin, Some(75.0));
}

/// No margin info in the snapshot (empty `position_margin`) carries the PRIOR mode forward: an
/// overwrite must not silently flip an isolated position back to cross.
#[test]
fn absent_margin_report_carries_prior_forward() {
    let mut e = engine();
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Both),
        PositionEntry {
            size: 1.0,
            average_price: 90.0,
            margin_mode: MarginMode::Isolated,
            isolated_margin: Some(40.0),
            lot: None,
        },
    );
    let snap = ReconcileSnapshot {
        positions: vec![("BTCUSDT".to_string(), 2.0)],
        position_average_price: vec![("BTCUSDT".to_string(), 100.0)],
        ..Default::default() // position_margin EMPTY = venue reported nothing
    };
    e.apply_snapshot(&snap);
    let p = pos(&e, PositionSide::Both);
    assert_eq!(p.size, 2.0, "qty overwrite unchanged");
    assert_eq!(p.margin_mode, MarginMode::Isolated, "prior mode carried forward");
    assert_eq!(p.isolated_margin, Some(40.0), "prior wallet carried forward");
}

/// A venue that reports Cross OVERWRITES a stale local Isolated — venue truth is the authority
/// (e.g. the operator switched the mode on the venue UI between passes).
#[test]
fn reported_cross_flips_stale_isolated_back() {
    let mut e = engine();
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Both),
        PositionEntry {
            size: 1.0,
            average_price: 90.0,
            margin_mode: MarginMode::Isolated,
            isolated_margin: Some(40.0),
            lot: None,
        },
    );
    let snap = ReconcileSnapshot {
        positions: vec![("BTCUSDT".to_string(), 1.0)],
        position_average_price: vec![("BTCUSDT".to_string(), 90.0)],
        position_margin: vec![("BTCUSDT".to_string(), MarginMode::Cross, None)],
        ..Default::default()
    };
    e.apply_snapshot(&snap);
    let p = pos(&e, PositionSide::Both);
    assert_eq!(p.margin_mode, MarginMode::Cross, "venue-reported cross wins");
    assert_eq!(p.isolated_margin, None);
}

/// Hedge-mode index alignment: each (LONG/SHORT) row gets ITS OWN reported mode, same `sides.get(i)`
/// law as `position_sides`/`position_average_price`.
#[test]
fn hedge_rows_get_their_own_modes() {
    let mut e = engine();
    let snap = ReconcileSnapshot {
        positions: vec![("BTCUSDT".to_string(), 0.5), ("BTCUSDT".to_string(), -0.25)],
        position_average_price: vec![
            ("BTCUSDT".to_string(), 100.0),
            ("BTCUSDT".to_string(), 110.0),
        ],
        position_sides: vec![
            ("BTCUSDT".to_string(), PositionSide::Long),
            ("BTCUSDT".to_string(), PositionSide::Short),
        ],
        position_margin: vec![
            ("BTCUSDT".to_string(), MarginMode::Cross, None),
            ("BTCUSDT".to_string(), MarginMode::Isolated, Some(30.0)),
        ],
        ..Default::default()
    };
    e.apply_snapshot(&snap);
    assert_eq!(pos(&e, PositionSide::Long).margin_mode, MarginMode::Cross);
    assert_eq!(pos(&e, PositionSide::Short).margin_mode, MarginMode::Isolated);
    assert_eq!(pos(&e, PositionSide::Short).isolated_margin, Some(30.0));
}
