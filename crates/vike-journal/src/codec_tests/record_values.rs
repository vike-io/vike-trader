//! Builders of whole records: an engine snapshot, a `Snapshot`, a take, an execution report, one of every kind.

use vike_execution::engine_snapshot::{EngineSnapshotCoin, EngineSnapshotFx, EngineSnapshotFxRate};
use vike_execution::{EngineSnapshot, EngineSnapshotAccount, FundingClock, PositionEntry};
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::CancelCause;
use vike_model::orders::client_id::{OrderClientIdAccountCode, OrderClientIdStrategyCode};
use vike_model::orders::{
    ExecutionReport, ExecutionReportCommissionCorrection, ExecutionReportFill, ExecutionReportOrder,
};
use vike_model::{
    AccountVenuePosition, Asset, InstrumentKey, SeriesKey, TradeClosedOpenLot, TradeClosedRow,
    Venue,
};

use super::errors::error_0319;
use super::values::{
    INGEST_CODES, child_ref, contract_value, cursor, ingest_of, intent, kind_terms, law, limits,
    order_record, order_type, request,
};
use super::{
    BALANCE_MODE, CANCEL_CAUSE, CONTINGENCY, Gen, LIQUIDITY, MARGIN_MODE, MOMENT_CAUSE,
    ORDER_STATUS, OWNERSHIP, POSITION_SIDE, TIER, TRADING_STATE, TRIGGER_BY, cancel_cause,
};
use crate::record::{
    JournalDeniedRepeat, JournalOrderTakeClose, JournalPositionSnapshotAccount, JournalRecord,
    JournalSnapshotBarClock, JournalSnapshotClosedTrades, JournalSnapshotContingency,
    JournalSnapshotMountAttribution, JournalSnapshotOrderEmulation,
    JournalSnapshotOrderEmulationArm, JournalSnapshotOrderModify, JournalSnapshotRebalance,
    JournalStrategyFile, OrderEmulationRecord, OrderHeldRelease, PortfolioSample,
    PortfolioSampleVenue,
};

pub(super) fn engine(g: &mut Gen) -> EngineSnapshot {
    // a route word no account key reads is the no-account placeholder, a stand-in (format 40): no draw of its own, so
    // every draw after it is the one a build before format 40 made
    let mut stand_in = false;
    EngineSnapshot {
        venue: g.event_venue(),
        symbol: g.sym(),
        quote_asset: Asset::from_word(&g.asset_word()).expect("asset"),
        reduce_only_on_close: g.b(),
        extra_symbols: g.list(Gen::sym),
        trading_state: g.code(&TRADING_STATE),
        limits: limits(g),
        gate_order_times: g.list(Gen::i),
        registry: g.list(|g| (g.oid(), order_record(g))),
        account: EngineSnapshotAccount {
            venue: g.event_venue(),
            mult: g.list(|g| (g.sym(), g.f())),
            inverse: g.list(|g| (g.sym(), g.f())),
            fx: g.opt(|g| EngineSnapshotFx {
                account_currency: Asset::from_word(&g.asset_word()).expect("asset"),
                symbols: g.list(|g| (g.sym(), Asset::from_word(&g.asset_word()).expect("asset"))),
                rates: g.list(|g| EngineSnapshotFxRate {
                    currency: Asset::from_word(&g.asset_word()).expect("asset"),
                    rate: g.f(),
                    as_of_ms: g.i(),
                    pending: g.opt(Gen::f),
                    pending_as_of_ms: g.opt(Gen::i),
                }),
            }),
            admitted_margin_modes: g.list(|g| (g.sym(), g.code(&MARGIN_MODE))),
            mult_default: g.f(),
            balance_mode: g.code(&BALANCE_MODE),
            positions: g.list(|g| {
                (
                    (g.event_venue(), g.sym(), g.code(&POSITION_SIDE)),
                    PositionEntry {
                        size: g.f(),
                        average_price: g.f(),
                        margin_mode: g.code(&MARGIN_MODE),
                        isolated_margin: g.opt(Gen::f),
                        lot: None,
                    },
                )
            }),
            realized_pnl: g.f(),
            closed_pnls: g.list(Gen::f),
            balance: g.f(),
            balances_by_asset: g
                .list(|g| (Asset::from_word(&g.asset_word()).expect("asset"), g.f())),
            marks: g.list(|g| ((g.event_venue(), g.sym()), g.f())),
            funding_paid: g.f(),
            commissions_paid: g.f(),
            commissions_by_asset: g
                .list(|g| (Asset::from_word(&g.asset_word()).expect("asset"), g.f())),
            commission_corrected: g
                .list(|g| (g.trade_text(), g.f(), g.of(&["USDT", ""]).to_owned(), g.f())),
            coin: g.opt(|g| EngineSnapshotCoin {
                symbol: g.sym(),
                balance_mode: g.code(&BALANCE_MODE),
                balance: g.f(),
                realized_pnl: g.f(),
                closed_pnls: g.list(Gen::f),
                funding_paid: g.f(),
                commissions_paid: g.f(),
                last_price: g.f(),
            }),
            // no draw: the golden bytes stand (`a_snapshots_paid_cost_round_trips_at_position_18` writes one)
            paid_at_balance_sync: 0.0,
            // no draw, likewise (`a_snapshots_paid_shortfall_round_trips_at_position_19` writes one)
            paid_shortfall: Vec::new(),
            // no draw, likewise (`a_snapshots_collateral_rates_round_trip_at_position_20` writes one)
            collateral_rates: Vec::new(),
        },
        seen_trade_ids: g.list(Gen::trade_id_of_text),
        fsm_only_trade_ids: g.list(Gen::trade_id_of_text),
        account_only_trade_ids: g.list(Gen::trade_id_of_text),
        seen_liquidation_ids: g.list(Gen::trade_id_of_text),
        dropped_terminal_on_live: g.u(),
        equity_seed: g.f(),
        collect_applied_fills: g.b(),
        now_ms: g.i(),
        route_key: g.opt(Gen::route_word).map(|word| {
            AccountRef::from_word(&word).unwrap_or_else(|_| {
                stand_in = true;
                AccountRef::sole_account_of(Venue::User)
            })
        }),
        stand_in,
        account_currency_set: g.b(),
        tier: g.opt(|g| g.code(&TIER)),
        funding_clocks: g.list(|g| FundingClock {
            symbol: g.symbol().into(),
            next_timestamp: g.i(),
            rate: g.f(),
            price: g.opt(Gen::f),
            settled_timestamp: g.i(),
            armed: false,
        }),
        native_time_release: g.b(),
        account_code: g.opt(|g| OrderClientIdAccountCode::of_id(g.u() as i64 % 1296)),
        broker_code_len: g.opt(|g| g.u() as u8),
        seen_trade_days: g.list(|g| g.u() as u32),
        fsm_only_trade_days: g.list(|g| g.u() as u32),
        fill_window_days: g.opt(|g| g.u() as u32),
        fill_floor_ms: g.opt(Gen::i),
        ended_orders_left_out: g.u(),
        // no draw, so every pin after it keeps its sample: its round trip is
        // `a_snapshot_with_chain_members_round_trips`, which draws them after the record
        chain_members: Vec::new(),
    }
}

pub(super) fn emulation_record(g: &mut Gen) -> OrderEmulationRecord {
    OrderEmulationRecord {
        venue: g.event_venue(),
        symbol: g.sym(),
        side: g.i32(),
        qty: g.f(),
        price: g.opt(Gen::f),
        trail: g.opt(Gen::f),
        extreme: g.opt(Gen::f),
        trigger_by: g.opt(|g| g.code(&TRIGGER_BY)),
        reduce_only: g.b(),
        kind_terms: g.opt(kind_terms),
        order_client_id: g.opt(Gen::key),
    }
}

fn strategy_file(g: &mut Gen) -> JournalStrategyFile {
    JournalStrategyFile {
        path: g.of(&["strategies/trend/ma_cross.rs", "C:\\Users\\me\\s.rhai", ""]).to_owned(),
        sha256: g
            .of(&[
                "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
                "NOT-HEX",
                "",
            ])
            .to_owned(),
        sdk: g.opt(|g| g.u() as u32),
    }
}

/// A law end's cancel (format 41): any cause of the table (`Unstated` too, which no producer writes), an error or none.
pub(super) fn law_end_cause(g: &mut Gen) -> (CancelCause, Option<vike_errors::NestedError>) {
    (g.code(&CANCEL_CAUSE), g.opt(|_| vike_errors::NestedError::new(error_0319())))
}

fn venue_position(g: &mut Gen) -> AccountVenuePosition {
    AccountVenuePosition {
        venue: g.event_venue(),
        symbol: g.sym(),
        position_side: g.code(&POSITION_SIDE),
        size: g.f(),
        average_price: g.f(),
    }
}

pub(super) fn snapshot(g: &mut Gen) -> JournalRecord {
    JournalRecord::Snapshot {
        sequence: g.u(),
        now_ms: g.i(),
        engines: g.list(engine),
        order_client_id_session: g.of(&["deadbeef", "Wk3x9q2m7d1p4", ""]).to_owned(),
        order_client_id_sequence: g.u(),
        arm_sequence: Some(g.u()),
        order_emulation_arms: g.list(|g| JournalSnapshotOrderEmulationArm {
            arm_id: g.key(),
            terms: emulation_record(g),
            route_key: g.opt(Gen::account),
            mount_id: g.opt(Gen::mount),
        }),
        contingencies: g.list(|g| JournalSnapshotContingency {
            order_client_id: g.key(),
            parent: g.opt(Gen::key),
            linked: g.list(Gen::key),
            active: g.b(),
            held_request: g.opt(request),
            contingency_type: g.opt(|g| g.code(&CONTINGENCY)),
        }),
        mount_attribution: g.list(|g| JournalSnapshotMountAttribution {
            mount_id: g.mount(),
            size: g.f(),
            average_price: g.f(),
            realized_pnl: g.f(),
            commissions_paid: g.f(),
            latched: g.b(),
            loss_base: g.f(),
            stopped: g.b(),
            venue: g.opt(Gen::event_venue),
            symbol: g.opt(Gen::sym),
            account: g.opt(Gen::account_label),
            order_client_id_code: g
                .opt(|g| OrderClientIdStrategyCode::new(g.u() as i64 % 1000).expect("code")),
            strategy_file: g.opt(strategy_file),
            // no draw: the golden values stand (`a_snapshot_mount_rows_unmounted_round_trips_at_position_13`)
            unmounted: false,
            // likewise (`a_snapshot_mount_rows_parked_round_trips_at_position_14`)
            parked: false,
        }),
        gateway_cursors: g.list(|g| (g.route(), cursor(g))),
        held_releases: g.list(|g| OrderHeldRelease { route_key: g.account(), request: request(g) }),
        recent_order_client_ids: g.list(|g| (g.key(), g.i())),
        emulated: g.list(|g| JournalSnapshotOrderEmulation {
            route_key: g.account(),
            mount_id: g.opt(Gen::mount),
            request: request(g),
            child: g.opt(Gen::key),
            child_id: g.opt(Gen::strategy_id),
            children: g.list(Gen::key),
            filled: g.f(),
            average_price: g.f(),
            child_qty: g.f(),
            child_filled: g.f(),
            law: law(g),
        }),
        closed_trades: g.list(|g| JournalSnapshotClosedTrades {
            mount_id: g.mount(),
            archived: g.u(),
            rows: g.list(|g| TradeClosedRow {
                symbol: g.sym(),
                tag: g.word().into(),
                side: g.i32(),
                entry_timestamp: g.i(),
                entry_bar: g.u() as usize,
                entry_price: g.f(),
                exit_timestamp: g.i(),
                exit_bar: g.u() as usize,
                exit_price: g.f(),
                qty: g.f(),
                pnl: g.f(),
                commission: g.f(),
                net: g.f(),
            }),
            lots: g.list(|g| TradeClosedOpenLot {
                symbol: g.sym(),
                tag: g.word(),
                side: g.i32(),
                entry_timestamp: g.i(),
                entry_bar: g.u() as usize,
                price: g.f(),
                qty: g.f(),
                commission_per_unit: g.f(),
                value: contract_value(g),
            }),
            bar_clock: g.opt(|g| {
                let (timestamp, index, bar_ms) = (g.i(), g.u() as usize, g.i());
                // a count mount's width where the clock states no bar length (drawn from no new value, so every other
                // value of the sample stays the one it was)
                let last_bar_width_ms = (bar_ms <= 0).then_some(1 - bar_ms);
                JournalSnapshotBarClock { timestamp, index, bar_ms, last_bar_width_ms }
            }),
        }),
        awaiting_engines: g.list(engine),
        order_client_id_mounts: g.list(|g| (g.key(), g.mount())),
        order_client_id_past_sessions: g
            .list(|g| (g.of(&["deadbeef", "Wk3x9q2m7d1p4"]).to_owned(), g.u())),
        rebalances: g.list(|g| JournalSnapshotRebalance {
            mount_id: g.mount(),
            label: g.word(),
            id: g.opt(Gen::strategy_id),
            law: law(g),
            children: g.list(child_ref),
        }),
        mount_pnl_peaks: g.list(|g| (g.mount(), g.f())),
        modifies: g.list(|g| JournalSnapshotOrderModify {
            route_key: g.account(),
            mount_id: g.opt(Gen::mount),
            root: g.key(),
            old: g.key(),
            request: request(g),
            since_ms: g.i(),
            filled_at_plan: g.f(),
        }),
        hash: g.u(),
        // drawn last (format 48), so every value before it stays the one it was
        takes: g.list(close_take),
    }
}

fn close_take(g: &mut Gen) -> JournalOrderTakeClose {
    JournalOrderTakeClose {
        venue: g.event_venue(),
        symbol: g.sym(),
        side: g.i32(),
        route_key: g.account(),
        order: g.opt(Gen::key),
        after: g.f(),
        kept: g.f(),
        venue_orders: g.list(Gen::key),
        cuts: g.list(|g| (g.key(), g.f())),
        parked: g.list(Gen::key),
        arms: g.list(|g| JournalSnapshotOrderEmulationArm {
            arm_id: g.key(),
            terms: emulation_record(g),
            route_key: g.opt(Gen::account),
            mount_id: g.opt(Gen::mount),
        }),
        ended: g.list(Gen::key),
        // no draw, so `record 19`'s other bytes stay what they were: an owner's, a kept stop's and a watched
        // move's round trip is `format_tests`'
        owner: None,
        kept_stops: 0.0,
        watched: Vec::new(),
    }
}

pub(super) fn execution_report(g: &mut Gen) -> ExecutionReport {
    ExecutionReport {
        caused_by_sequence: g.u(),
        at_ms: g.i(),
        ownership: g.code(&OWNERSHIP),
        account: g.opt(Gen::account_label),
        // [`Gen::venue`]'s draw: a roster word writes the code it wrote as text, `None` is absent as `""` was.
        venue: Venue::from_word(&g.venue()),
        symbol: g.sym(),
        order_client_id: g.key(),
        venue_order_id: g.opt(|g| g.word().into()),
        mount_id: g.opt(Gen::mount),
        strategy_code: g
            .opt(|g| OrderClientIdStrategyCode::new(g.u() as i64 % 1000).expect("code")),
        order: g.opt(|g| ExecutionReportOrder {
            side: g.i32(),
            qty: g.f(),
            order_type: order_type(g),
            status: g.code(&ORDER_STATUS),
            price: g.opt(Gen::f),
            trigger_price: g.opt(Gen::f),
            filled_qty: g.f(),
            average_fill_price: g.f(),
        }),
        fill: g.opt(|g| ExecutionReportFill {
            trade_id: g.trade_id_of_text(),
            side: g.i32(),
            qty: g.f(),
            price: g.f(),
            commission: g.f(),
            commission_asset: g.asset(),
            liquidity_side: g.code(&LIQUIDITY),
            mark_price: g.opt(Gen::f),
            position_side: g.code(&POSITION_SIDE),
            // drawn from nothing: a draw here would shift every later golden (the stamp's own pin is
            // `a_report_fill_states_its_booked_rate_only_when_stamped`)
            quote_currency: None,
            account_per_quote: None,
        }),
        commission_correction: g.opt(|g| ExecutionReportCommissionCorrection {
            corrects_trade_id: g.trade_id_of_text(),
            commission: g.f(),
            commission_asset: g.asset(),
            price: g.f(),
        }),
        error: None,
        cancel_cause: g.opt(cancel_cause),
    }
}

pub(super) fn record_of(g: &mut Gen, code: u8) -> JournalRecord {
    let (sequence, now_ms) = (g.u(), g.i());
    match code {
        0 => {
            let code = g.of(&INGEST_CODES);
            JournalRecord::Command { sequence, now_ms, message: ingest_of(g, code) }
        }
        1 => snapshot(g),
        2 => JournalRecord::StrategySubmit {
            sequence,
            now_ms,
            mount_id: g.mount(),
            intent: intent(g),
            route_key: g.opt(Gen::account),
        },
        3 => JournalRecord::MintedSubmit {
            sequence,
            now_ms,
            request: request(g),
            route_key: g.opt(Gen::account),
            replaces: g.opt(Gen::key),
        },
        4 => JournalRecord::PortfolioSnapshot {
            sequence,
            now_ms,
            sample: PortfolioSample {
                timestamp: g.i(),
                venues: g.list(|g| PortfolioSampleVenue {
                    venue: g.event_venue(),
                    equity: g.f(),
                    balance: g.f(),
                    realized_pnl: g.f(),
                }),
                positions: g.list(venue_position),
            },
        },
        5 => JournalRecord::OrderEmulationArmed {
            sequence,
            now_ms,
            arm_id: g.key(),
            resolved: emulation_record(g),
        },
        6 => JournalRecord::OrderEmulationFire {
            sequence,
            now_ms,
            arm_id: g.key(),
            trigger_price: g.f(),
            request: request(g),
            route_key: g.opt(Gen::account),
        },
        7 => JournalRecord::OrderEmulationDisarmed { sequence, now_ms, arm_id: g.key() },
        8 => JournalRecord::MarginCallLiquidate {
            sequence,
            now_ms,
            request: request(g),
            mount_id: g.opt(Gen::mount),
            route_key: g.opt(Gen::account),
        },
        9 => JournalRecord::GtdExpire {
            sequence,
            now_ms,
            order_client_id: g.key(),
            engine: g.u() as usize,
        },
        10 => JournalRecord::ScheduleFire { sequence, now_ms, mount_id: g.mount(), tag: g.word() },
        12 => JournalRecord::MomentTimeout {
            sequence,
            now_ms,
            venue: g.event_venue(),
            close_ms: g.i(),
            series: g.list(|g| SeriesKey {
                instrument: InstrumentKey { venue: g.event_venue(), symbol: g.sym() },
                interval: BarInterval::from_word(g.of(&["1m", "5m", "60t"]))
                    .expect("an interval word"),
            }),
            inputs: g.list(|g| (g.mount(), g.of(&["", "vix", "user-mine:USDT-USD"]).into())),
            cause: g.code(&MOMENT_CAUSE),
        },
        13 => JournalRecord::StrategyFileMounted {
            sequence,
            now_ms,
            mount_id: g.mount(),
            strategy_file: strategy_file(g),
        },
        14 => JournalRecord::Forecast {
            sequence,
            now_ms,
            mount_id: g.mount(),
            venue: g.event_venue(),
            symbol: g.sym(),
            forecast: vike_model::Forecast::new(0.75, 60_000, g.opt(|_| 0.5)).expect("a forecast"),
        },
        15 => JournalRecord::ExecutionReport { sequence, now_ms, report: execution_report(g) },
        16 => JournalRecord::ExecutionReportsUnverified {
            sequence,
            now_ms,
            journal_id: g
                .of(&[
                    "0123456789abcdef0123456789abcdef",
                    "0123456789ABCDEF0123456789ABCDEF",
                    "j-1",
                ])
                .to_owned(),
            after_sequence: g.u(),
            through_sequence: g.u(),
            from_ms: g.opt(Gen::i),
            to_ms: g.opt(Gen::i),
            order_client_ids: g.list(Gen::key),
            // one draw, as the words it replaced (format 44): every other value of the sample stays the one it was
            causes: vec![
                crate::JournalReportsUnverifiedCause::RefoldedNothing { why: g.word() }
                    .error_code(),
            ],
        },
        17 => JournalRecord::PositionSnapshot {
            sequence,
            now_ms,
            accounts: g.list(|g| JournalPositionSnapshotAccount {
                venue: g.event_venue(),
                account: g.account_label(),
                positions: g.list(venue_position),
                unknown: g.opt(|g| {
                    crate::JournalPositionUnknownCause::NotRunning { reason: g.word() }.error_code()
                }),
            }),
        },
        19 => JournalRecord::OrderTakeClose { sequence, now_ms, take: close_take(g) },
        _ => JournalRecord::DeniedRepeat {
            sequence,
            now_ms,
            repeat: JournalDeniedRepeat {
                mount_id: g.mount(),
                venue: g.event_venue(),
                symbol: g.sym(),
                side: g.i32(),
                count: g.u(),
                first_ms: g.i(),
                last_ms: g.i(),
                order_client_id_session: g.of(&["deadbeef", "Wk3x9q2m7d1p4"]).to_owned(),
                reserved_from: g.u(),
                reserved_to: g.u(),
                error: None,
            },
        },
    }
}
