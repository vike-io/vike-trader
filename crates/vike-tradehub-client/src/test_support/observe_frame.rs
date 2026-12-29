//! The one fully populated observe frame the decode suites build on: this crate's `observe_decode_tests.rs` and
//! the desktop's Trade-window and portfolio tests in `vike-app-core`, which fold it through `wire_to_core` as the
//! desktop receives one.

use crate::wire::{
    BarSeriesWire, BarWire, CoreSnapshotWire, OrderHeldViewWire, OrderViewWire, PositionViewWire,
    VenueBlockWire,
};
use vike_model::TradingState;
use vike_order_sessions::test_support::key;

/// A fully-populated two-venue wire snapshot: venue "binance" is the PRIMARY (scalar mirror),
/// venue "bybit" exists to prove the summed-vs-mirrored split and the `equity <= 0` ratio arm.
pub fn full_wire_snapshot() -> CoreSnapshotWire {
    let pos = PositionViewWire {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        position_side: "BOTH".into(),
        size: 0.5,
        average_price: 60_000.0,
        unrealized: 2_345.67,
        leverage: 5.0,
        liquidation_price: 48_000.0,
        mark_source: None,
        shares: Vec::new(),
        lot: None,
    };
    CoreSnapshotWire {
        sequence: 42,
        accounts_epoch: 0,
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        trading_state: TradingState::Reducing,
        balance: 10_000.0,
        equity_total: 12_400.0,
        venues: vec![
            VenueBlockWire {
                account_code: None,
                order_client_id_shape: None,
                trading_status: None,
                venue: "binance".into(),
                balance: 10_000.0,
                realized_pnl: 250.5,
                commissions_paid: 3.25,
                funding_paid: -1.5,
                equity: 12_345.67,
                unrealized: 2_345.67,
                missing_prices: 1,
                margin_used: 500.0,
                free_buying_power: 11_845.67,
                trading_state: TradingState::Reducing,
                positions: vec![pos.clone()],
                account: None,
                route_key: Some("binance".into()),
                symbols: Vec::new(),
                tier: None,
                contract_values: Vec::new(),
                admits_symbols: false,
                quote_rates: Vec::new(),
                quote_rates_in: None,
                ledger_currency: None,
                currency_assumed: false,
                balance_is_own_book: false,
            },
            VenueBlockWire {
                account_code: None,
                order_client_id_shape: None,
                trading_status: None,
                venue: "bybit".into(),
                balance: 100.0,
                realized_pnl: -20.0,
                commissions_paid: 1.0,
                funding_paid: 0.5,
                equity: 0.0, // exercises the `equity <= 0 -> margin_ratio 0.0` arm
                unrealized: 0.0,
                missing_prices: 2,
                margin_used: 400.0,
                free_buying_power: 0.0,
                trading_state: TradingState::Halted,
                positions: Vec::new(),
                account: None,
                route_key: Some("bybit".into()),
                symbols: Vec::new(),
                tier: None,
                contract_values: Vec::new(),
                admits_symbols: false,
                quote_rates: Vec::new(),
                quote_rates_in: None,
                ledger_currency: None,
                currency_assumed: false,
                balance_is_own_book: false,
            },
        ],
        orders: vec![OrderViewWire {
            data_delay: None,
            order_client_id: key("c-1"),
            venue: "binance".into(),
            account: None,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 0.5,
            order_type: vike_model::OrderType::Limit,
            price: Some(59_000.0),
            trigger_price: None,
            status: "ACCEPTED".into(),
            venue_order_id: Some("v-9".into()),
            filled_qty: 0.25,
            average_fill_price: 59_100.0,
            age_ms: None,
            trail: None,
            limit_offset: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
            release: None,
            display_quantity: None,
            error: None,
            reduce_only: false,
            mount: None,
        }],
        positions: vec![pos],
        held_exits: vec![OrderHeldViewWire {
            order_client_id: key("c-2"),
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 0.5,
            order_type: vike_model::OrderType::Stop,
            price: None,
            trigger_price: Some(55_000.0),
            parent_order_id: Some(key("c-1")),
            account: None,
            release: None,
            waiting_says: None,
            release_venue: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
            display_quantity: None,
            reduce_only: false,
            mount: None,
        }],
        error: Some(fault()),
        bars: vec![BarSeriesWire {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            closed: vec![BarWire {
                timestamp: 1_000,
                o: 60_000.0,
                h: 60_100.0,
                l: 59_900.0,
                c: 60_050.0,
                v: 12.5,
            }],
            forming: Some(BarWire {
                timestamp: 61_000,
                o: 60_050.0,
                h: 60_080.0,
                l: 60_020.0,
                c: 60_070.0,
                v: 3.2,
            }),
        }],
        identity: None,
        not_running: Vec::new(),
        key_changed: Vec::new(),
        balance_withheld: Vec::new(),
        venue_link_down: Vec::new(),
        venue_path_up: Vec::new(),
        trade_link_down: Vec::new(),
        price_link_down: Vec::new(),
        price_dials_up: None,
        core_held_stops: Vec::new(),
        emulated_orders: Vec::new(),
        reconcile: Vec::new(),
        uptime_ms: None,
        halt_sentinel: None,
        primary_currency: None,
        published_ms: 0,
        counters: Some(distinct_counters()),
        log_lines: Some(vec![crate::wire::LogLinesWire {
            target: "vike_tradehub::publish".into(),
            errors: 2,
            warnings: 5,
            latest_error_ms: 1_700_000_000_000,
        }]),
        alert_deliveries_failed: Some(3),
        journal: Some(crate::wire::JournalWire {
            total_bytes: 134_217_728,
            segments: 2,
            bytes_per_hour: Some(67_108_864),
            over: false,
        }),
        group_notes: Some(vec![group_note()]),
        recent_notes: Some(vec![recent_note()]),
    }
}

/// The core's fault as it travels: a handler's panic (`core.fault.handler_panic`, its words `boom`).
pub fn fault() -> vike_errors::KeptError {
    fault_saying("boom")
}

/// A handler's panic (`core.fault.handler_panic`) whose words are `panic`, as the core halts with it.
pub fn fault_saying(panic: &str) -> vike_errors::KeptError {
    let id = vike_errors_table::entry_of_word("core.fault.handler_panic")
        .expect("the table knows it")
        .id;
    vike_errors::ErrorCode::of(id, [vike_errors::ParamValue::text(panic)]).into()
}

/// The typed twin of an `OrderRejected c-2` line, carrying the refusal's code (catalog id 7, one param).
pub fn recent_note() -> crate::wire::RecentNoteWire {
    crate::wire::RecentNoteWire {
        sequence: 5,
        kind: Some(vike_model::events::EventKind::OrderRejected.into()),
        order_client_id: Some(key("c-2")),
        error: Some(
            vike_errors::ErrorCode::of(vike_errors::ErrorId(7), [vike_errors::ParamValue::Uint(3)])
                .into(),
        ),
        ..Default::default()
    }
}

/// The typed twin of a line the core said itself: what it says alone (catalog id 9, two figures), no event, no order.
pub fn runtime_note() -> crate::wire::RecentNoteWire {
    crate::wire::RecentNoteWire {
        sequence: 6,
        says: Some(
            vike_errors::ErrorCode::of(
                vike_errors::ErrorId(9),
                [vike_errors::ParamValue::float(12000.0), vike_errors::ParamValue::float(20.4)],
            )
            .into(),
        ),
        ..Default::default()
    }
}

/// The core's note on a bracket an IG account refused whole (its leg 1, the stop-loss), as `vike-core`'s
/// `lower_bracket` writes it.
pub fn group_note() -> vike_model::OrderGroupNote {
    vike_model::OrderGroupNote {
        sequence: 3,
        group: vike_model::OrderGroupKind::Bracket,
        verdict: vike_model::OrderGroupVerdict::RefusedWhole {
            refusal: vike_model::RefusalOrderGroup::LegRefused {
                leg: 1,
                reason: "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig".into(),
            },
        },
        venue: vike_model::Venue::Ig,
        legs: vec!["e1".into(), "s1".into(), "t1".into()],
    }
}

/// A counters block with a different value in every field, so a decode that swaps two fields is seen.
pub fn distinct_counters() -> crate::wire::CoreCountersWire {
    crate::wire::CoreCountersWire {
        market_updates_dropped_conflated: 1,
        commands_rejected_queue_full: 2,
        events_dropped_order_already_closed: 3,
        closing_events_dropped_order_still_live: 4,
        events_dropped_order_unknown: 5,
        events_dropped_number_not_finite: 6,
        restored_orders_adopted: 7,
        restored_orders_gone: 8,
        restored_orders_filled_while_down: 9,
        long_asset_words_held: 11,
    }
}
