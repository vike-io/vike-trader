//! Builders: one value of every type a record holds, every field drawn from the source (`Gen`).

use vike_execution::rebalance::RebalanceEnd;
use vike_execution::recon::{ReconcileBalanceTolerance, ReconcilePolicy};
use vike_execution::{
    Command, EmulatedEnd, EmulatedStep, EmulatedVerb, GatewayEvent, Ingest, MarginUpdate,
    ParamsUpdate, RebalanceChildRef, RebalanceStep, RebalanceVerb, ReconcileReports, RoutedOrder,
    RoutedOrderRoute, SymbolAdmission,
};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::events::{
    AccountState, CommissionCorrectionEvent, Event, FillEvent, FundingEvent, OrderAccepted,
    OrderCancelRejected, OrderCanceled, OrderDenied, OrderExpired, OrderFilled, OrderLiquidated,
    OrderModified, OrderModifyRejected, OrderPartiallyFilled, OrderRejected, OrderSubmitted,
    OrderTriggered, PositionChanged, PositionClosed, PositionLiquidated, PositionOpened,
};
use vike_model::{
    Asset, ConditionalAdjust, ConditionalIntent, ConditionalKindTerms, ContractValue,
    EventRingCursor, ExerciseSpec, FillReport, OrderAttributes, OrderBracket, OrderClientIdOrigin,
    OrderCombo, OrderComboLeg, OrderIntent, OrderList, OrderListLeg, OrderPeg, OrderRecord,
    OrderRelease, OrderReleasePrice, OrderRequest, OrderStatusReport, OrderStopAdjust,
    OrderStopAdjustTo, OrderType, PositionStatusReport, PriceCollar, RebalanceLeg,
    RebalanceOptions, RebalanceRequest, RefusalOrderDenial, RiskLimits, StreamDelay, SymbolGrid,
    SymbolRows,
};
use vike_order_sessions::test_support::key;

use super::record_values::law_end_cause;
use super::{
    CONTINGENCY, DENIAL, DIVERGENCE, Gen, LIQUIDITY, MARGIN_MODE, NOTIONAL, ORDER_STATUS,
    ORDER_TYPE, PEG_ANCHOR, POSITION_SIDE, RECONCILE_MODE, REJECT_CAUSE, RELEASE_SIDE,
    TIME_IN_FORCE, TRADING_STATE, TRIGGER_BY, cancel_cause, denial_of,
};

// ---- builders: one value of every type, every field from the source -----------------------------------------------

pub(super) fn request(g: &mut Gen) -> OrderRequest {
    OrderRequest {
        order_client_id: g.key(),
        venue: g.event_venue(),
        symbol: g.sym(),
        side: g.i32(),
        qty: g.f(),
        order_type: order_type(g),
        price: g.opt(Gen::f),
        trigger_price: g.opt(Gen::f),
        reduce_only: g.b(),
        time_in_force: g.code(&TIME_IN_FORCE),
        gtd_expiry: g.opt(Gen::i),
        timestamp: g.i(),
        parent_order_id: g.opt(Gen::key),
        linked_order_ids: g.list(Gen::key),
        order_list_id: g.opt(Gen::key),
        contingency_type: g.opt(|g| g.code(&CONTINGENCY)),
        weight: g.f(),
        stop: g.opt(Gen::f),
        trail: g.opt(Gen::f),
        extreme: g.opt(Gen::f),
        on_close: g.b(),
        combo_legs: g.list(|g| OrderComboLeg {
            symbol: g.sym(),
            ratio: g.i32(),
            limit: g.opt(Gen::f),
        }),
        margin_mode: g.opt(|g| g.code(&MARGIN_MODE)),
        trigger_by: g.opt(|g| g.code(&TRIGGER_BY)),
        account: g.opt(Gen::label),
        data_delay: g.opt(delay),
        display_quantity: g.opt(Gen::f),
        release: g.opt(|g| OrderRelease {
            at: g.i(),
            price: g.opt(|g| OrderReleasePrice {
                symbol: g.sym(),
                level: g.f(),
                side: g.code(&RELEASE_SIDE),
                venue: g.opt(Gen::event_venue),
            }),
        }),
        limit_offset: g.opt(Gen::f),
        peg: g.opt(|g| OrderPeg { anchor: g.code(&PEG_ANCHOR), offset: g.f() }),
        attributes: g.opt(|g| OrderAttributes {
            all_or_none: g.b(),
            sweep_to_fill: g.b(),
            discretionary_amount: g.opt(Gen::f),
        }),
        trail_percent: g.opt(Gen::f),
        adjust: g.opt(|g| OrderStopAdjust { at: g.f(), to: adjust_to(g) }),
    }
}

pub(super) fn order_type(g: &mut Gen) -> OrderType {
    if g.pick(8) == 0 { OrderType::Unrecognized("iceberg_v9".into()) } else { g.code(&ORDER_TYPE) }
}

fn delay(g: &mut Gen) -> StreamDelay {
    match g.pick(3) {
        0 => StreamDelay::RealTime,
        1 => StreamDelay::Delayed { lag_ms: g.opt(Gen::u) },
        _ => StreamDelay::Frozen,
    }
}

fn adjust_to(g: &mut Gen) -> OrderStopAdjustTo {
    match g.pick(3) {
        0 => OrderStopAdjustTo::Stop { stop: g.f() },
        1 => OrderStopAdjustTo::StopLimit { stop: g.f(), limit: g.f() },
        _ => OrderStopAdjustTo::Trailing {
            stop: g.f(),
            trail: g.opt(Gen::f),
            trail_percent: g.opt(Gen::f),
        },
    }
}

pub(super) fn kind_terms(g: &mut Gen) -> ConditionalKindTerms {
    ConditionalKindTerms {
        kind: order_type(g),
        price: g.opt(Gen::f),
        trail: g.opt(Gen::f),
        extreme: g.opt(Gen::f),
        limit: g.opt(Gen::f),
        limit_offset: g.opt(Gen::f),
        activation: g.opt(Gen::f),
        trail_percent: g.opt(Gen::f),
        adjust: g.opt(|g| ConditionalAdjust {
            price: g.opt(Gen::f),
            limit: g.opt(Gen::f),
            at: g.f(),
            to: adjust_to(g),
        }),
    }
}

fn fill(g: &mut Gen) -> FillEvent {
    FillEvent {
        trade_id: g.trade_id(),
        order_client_id: g.key(),
        venue: g.event_venue(),
        symbol: g.sym(),
        side: g.i32(),
        last_qty: g.f(),
        last_price: g.f(),
        commission: g.f(),
        commission_asset: g.asset(),
        liquidity_side: g.code(&LIQUIDITY),
        timestamp: g.i(),
        mark_price: g.opt(Gen::f),
        position_side: g.code(&POSITION_SIDE),
    }
}

fn denial(g: &mut Gen) -> Option<RefusalOrderDenial> {
    g.opt(|g| denial_of(g.code(&DENIAL)))
}

/// The error a drawn denial (no error of its own) reads back with: its denial's own code, which is what an elided plain
/// denial's row holds (the owner's Q6, SPEC_NO_TEXT §3.1 G1). So the draw states it, and the round trip stays exact.
fn plain_read(denial: Option<RefusalOrderDenial>) -> Option<vike_errors::NestedError> {
    denial.map(|d| vike_errors::NestedError::new(d.error_code()))
}

/// Every `Event`, by its code.
pub(super) const EVENT_CODES: u64 = 22;
pub(super) fn event_of(g: &mut Gen, code: u64) -> Event {
    match code {
        0 => Event::Fill(fill(g)),
        1 => Event::OrderSubmitted(OrderSubmitted { order_client_id: g.key(), timestamp: g.i() }),
        2 => Event::OrderAccepted(OrderAccepted {
            order_client_id: g.key(),
            venue_order_id: g.opt(|g| g.word().into()),
            timestamp: g.i(),
        }),
        3 => Event::OrderRejected(OrderRejected {
            order_client_id: g.key(),
            timestamp: g.i(),
            cause: g.opt(|g| g.code(&REJECT_CAUSE)),
            error: None,
        }),
        4 => {
            let (order_client_id, timestamp, denial) = (g.key(), g.i(), denial(g));
            Event::OrderDenied(OrderDenied {
                order_client_id,
                timestamp,
                denial,
                error: plain_read(denial),
            })
        }
        5 => Event::OrderTriggered(OrderTriggered { order_client_id: g.key(), timestamp: g.i() }),
        6 => Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: g.key(),
            fill: fill(g),
            timestamp: g.i(),
        }),
        7 => Event::OrderFilled(OrderFilled {
            order_client_id: g.key(),
            fill: fill(g),
            timestamp: g.i(),
        }),
        8 => Event::OrderCanceled(OrderCanceled {
            order_client_id: g.key(),
            timestamp: g.i(),
            error: None,
            cause: cancel_cause(g),
            filled_qty: None,
        }),
        9 => Event::OrderExpired(OrderExpired { order_client_id: g.key(), timestamp: g.i() }),
        10 => Event::OrderLiquidated(OrderLiquidated {
            order_client_id: g.key(),
            liquidation_price: g.f(),
            timestamp: g.i(),
        }),
        11 => Event::OrderModified(OrderModified {
            order_client_id: g.key(),
            venue_order_id: g.opt(|g| g.word().into()),
            new_qty: g.opt(Gen::f),
            new_price: g.opt(Gen::f),
            new_trigger_price: g.opt(Gen::f),
            timestamp: g.i(),
        }),
        12 => Event::PositionOpened(PositionOpened {
            venue: g.event_venue(),
            symbol: g.sym(),
            position_side: g.code(&POSITION_SIDE),
            qty: g.f(),
            average_price: g.f(),
            timestamp: g.i(),
            mark_price: g.opt(Gen::f),
        }),
        13 => Event::PositionChanged(PositionChanged {
            venue: g.event_venue(),
            symbol: g.sym(),
            position_side: g.code(&POSITION_SIDE),
            qty: g.f(),
            average_price: g.f(),
            realized_pnl: g.f(),
            timestamp: g.i(),
            mark_price: g.opt(Gen::f),
        }),
        14 => Event::PositionClosed(PositionClosed {
            venue: g.event_venue(),
            symbol: g.sym(),
            position_side: g.code(&POSITION_SIDE),
            realized_pnl: g.f(),
            timestamp: g.i(),
        }),
        15 => Event::AccountState(AccountState {
            venue: g.event_venue(),
            balances: g
                .list(|g| (Asset::from_word(&g.asset_word()).expect("an asset word"), g.f())),
            timestamp: g.i(),
            route_key: g.opt(Gen::account),
        }),
        16 => Event::Funding(FundingEvent {
            venue: g.event_venue(),
            symbol: g.sym(),
            position_side: g.code(&POSITION_SIDE),
            funding_rate: g.f(),
            amount: g.f(),
            mark_price: g.opt(Gen::f),
            timestamp: g.i(),
            route_key: g.opt(Gen::account),
            currency: g.asset(),
        }),
        17 => Event::PositionLiquidated(PositionLiquidated {
            venue: g.event_venue(),
            symbol: g.sym(),
            position_side: g.code(&POSITION_SIDE),
            qty: g.f(),
            liquidation_price: g.f(),
            fee: g.f(),
            timestamp: g.i(),
            trade_id: g.opt(Gen::trade_id),
            route_key: g.opt(Gen::account),
            fee_currency: g.asset(),
        }),
        18 => Event::OrderCancelRejected(OrderCancelRejected {
            order_client_id: g.key(),
            timestamp: g.i(),
            error: None,
        }),
        19 => {
            let (order_client_id, timestamp, denial) = (g.key(), g.i(), denial(g));
            Event::OrderModifyRejected(OrderModifyRejected {
                order_client_id,
                timestamp,
                denial,
                error: plain_read(denial),
            })
        }
        20 => Event::CommissionCorrection(CommissionCorrectionEvent {
            trade_id: g.trade_id(),
            order_client_id: g.key(),
            venue: g.event_venue(),
            symbol: g.sym(),
            last_price: g.f(),
            extra_commission: g.f(),
            commission_asset: g.asset(),
            timestamp: g.i(),
        }),
        _ => Event::OrderResized(vike_model::events::OrderResized {
            order_client_id: g.key(),
            asked: g.f(),
            sent: g.f(),
            timestamp: g.i(),
        }),
    }
}

fn combo(g: &mut Gen) -> OrderCombo {
    let leg_limits = g.b();
    let leg = |g: &mut Gen, symbol: &str| OrderComboLeg {
        symbol: symbol.into(),
        ratio: if g.b() { 1 } else { -2 },
        limit: leg_limits.then_some(101.5),
    };
    OrderCombo {
        venue: g.event_venue(),
        side: if g.b() { 1 } else { -1 },
        qty: 3.0,
        legs: vec![leg(g, "SPY"), leg(g, "QQQ")],
        net_limit: (!leg_limits).then_some(0.25).filter(|_| g.b()),
        time_in_force: g.code(&TIME_IN_FORCE),
        account: g.opt(Gen::label),
        order_client_id: g.opt(Gen::key),
    }
}

/// Every `OrderIntent`, by its code.
pub(super) const INTENT_CODES: u64 = 16;
pub(super) fn intent_of(g: &mut Gen, code: u64) -> OrderIntent {
    match code {
        0 => OrderIntent::Submit(Box::new(request(g))),
        1 => OrderIntent::SubmitBatch(g.list(request)),
        2 => OrderIntent::Cancel(g.key()),
        3 => OrderIntent::CancelBatch(g.list(Gen::key)),
        4 => OrderIntent::Modify {
            order_client_id: g.key(),
            new_qty: g.opt(Gen::f),
            new_price: g.opt(Gen::f),
            new_trigger_price: g.opt(Gen::f),
        },
        5 => OrderIntent::Confirm(g.key()),
        6 => OrderIntent::MassCancel {
            venue: g.opt(Gen::venue_typed),
            symbol: g.opt(Gen::sym),
            account: g.opt(Gen::label),
        },
        7 => OrderIntent::Flatten {
            venue: g.venue_typed(),
            symbol: g.sym(),
            account: g.opt(Gen::label),
        },
        8 => OrderIntent::MarketExit { venue: g.opt(Gen::venue_typed), account: g.opt(Gen::label) },
        9 => OrderIntent::Bracket(Box::new(OrderBracket {
            venue: g.event_venue(),
            symbol: g.sym(),
            side: g.i32(),
            qty: g.f(),
            entry_price: g.opt(Gen::f),
            stop_loss: g.f(),
            take_profit: g.f(),
            account: g.opt(Gen::label),
            order_client_id: g.opt(Gen::key),
        })),
        10 => OrderIntent::ArmConditional(ConditionalIntent {
            venue: g.venue_typed(),
            symbol: g.sym(),
            side: g.i32(),
            qty: g.f(),
            price: g.opt(Gen::f),
            trail: g.opt(Gen::f),
            trigger_by: g.opt(|g| g.code(&TRIGGER_BY)),
            kind_terms: g.opt(|g| Box::new(kind_terms(g))),
            account: g.opt(Gen::label),
        }),
        11 => OrderIntent::DisarmConditional { arm_id: g.key() },
        12 => OrderIntent::Combo(Box::new(combo(g))),
        13 => OrderIntent::OrderList(Box::new(OrderList {
            venue: g.event_venue(),
            symbol: g.sym(),
            legs: g.list(|g| OrderListLeg {
                side: g.i32(),
                qty: g.f(),
                order_type: order_type(g),
                price: g.opt(Gen::f),
                trigger_price: g.opt(Gen::f),
                trail: g.opt(Gen::f),
                reduce_only: g.b(),
                time_in_force: g.code(&TIME_IN_FORCE),
                parent: g.opt(|g| g.u() as usize),
                contingency: g.opt(|g| g.code(&CONTINGENCY)),
                linked: g.list(|g| g.u() as usize),
                order_client_id: g.opt(Gen::key),
            }),
            account: g.opt(Gen::label),
        })),
        14 => OrderIntent::Exercise(Box::new(ExerciseSpec {
            venue: g.event_venue(),
            symbol: g.sym(),
            qty: g.f(),
            account: g.opt(Gen::label),
        })),
        _ => OrderIntent::Rebalance(Box::new(RebalanceRequest {
            label: g.word(),
            legs: g.list(|g| RebalanceLeg { leg: g.sym(), weight: g.f() }),
            options: RebalanceOptions { buffer: g.opt(Gen::f), min_order: g.f() },
            id: g.opt(Gen::strategy_id),
        })),
    }
}

pub(super) fn intent(g: &mut Gen) -> OrderIntent {
    let code = g.pick(INTENT_CODES as usize) as u64;
    intent_of(g, code)
}

pub(super) fn child_ref(g: &mut Gen) -> RebalanceChildRef {
    RebalanceChildRef {
        label: g.word(),
        reduce_only: g.b(),
        order_client_id: g.key(),
        id: g.opt(Gen::strategy_id),
    }
}

pub(super) fn law(g: &mut Gen) -> serde_json::Value {
    if g.b() {
        serde_json::json!({"slot": g.u(), "progress": 0.5, "child": g.oid_text(), "steps": [1, -2, "x"]})
    } else {
        serde_json::Value::Null
    }
}

pub(super) fn reports(g: &mut Gen) -> ReconcileReports {
    ReconcileReports {
        venue: g.event_venue(),
        since: g.i(),
        orders: g.list(|g| OrderStatusReport {
            venue: g.event_venue(),
            symbol: g.sym(),
            venue_order_id: g.word().into(),
            order_client_id: g.opt(|g| key(g.oid().as_str())),
            side: g.i32(),
            order_type: order_type(g),
            qty: g.f(),
            filled_qty: g.f(),
            average_price: g.f(),
            status: g.code(&ORDER_STATUS),
            timestamp: g.i(),
            price: g.opt(Gen::f),
            trigger_price: g.opt(Gen::f),
            trail: g.opt(Gen::f),
            trail_percent: g.opt(Gen::f),
        }),
        fills: g.list(|g| FillReport {
            venue: g.event_venue(),
            symbol: g.sym(),
            trade_id: g.trade_id(),
            venue_order_id: g.word().into(),
            order_client_id: g.opt(|g| key(g.oid().as_str())),
            side: g.i32(),
            last_qty: g.f(),
            last_price: g.f(),
            commission: g.f(),
            commission_asset: g.asset(),
            liquidity_side: g.code(&LIQUIDITY),
            timestamp: g.i(),
        }),
        positions: g.list(|g| PositionStatusReport {
            venue: g.event_venue(),
            symbol: g.sym(),
            position_side: g.code(&POSITION_SIDE),
            qty: g.f(),
            average_price: g.f(),
            timestamp: g.i(),
            margin_mode: g.code(&MARGIN_MODE),
            isolated_margin: g.opt(Gen::f),
            delta: g.opt(Gen::f),
            // no draw: the golden bytes stand (`a_position_rows_collateral_rate_round_trips_at_position_9` writes one)
            collateral_rate: None,
        }),
        policy: ReconcilePolicy {
            default: g.code(&RECONCILE_MODE),
            per_kind: g
                .list(|g| (g.code(&DIVERGENCE), g.code(&RECONCILE_MODE)))
                .into_iter()
                .collect(),
            hold_external_instances: g.b(),
            local_instance_origin: g.opt(|_| OrderClientIdOrigin::parse("west").expect("origin")),
            adopt_balance_increase: g.b(),
            order_terms: g.opt(|g| g.code(&RECONCILE_MODE)),
        },
        balance: g.opt(Gen::f),
        generate_missing_orders: g.b(),
        reconcile_balance: g.b(),
        balance_tol: ReconcileBalanceTolerance { abs_floor: g.f(), rel_frac: g.f() },
        route_key: g.opt(Gen::account),
        admitted_symbols: g.opt(|g| g.list(Gen::symbol)),
        lists_trigger_orders: g.b(),
        fetch_started_ms: g.opt(Gen::i),
        balance_failed: g.b(),
        balance_read_ms: g.opt(Gen::i),
    }
}

/// Every `Command` the core journals, by its code.
pub(super) const COMMAND_CODES: [u64; 13] = [0, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 18];
pub(super) fn command_of(g: &mut Gen, code: u64) -> Command {
    match code {
        0 => Command::Order(intent(g)),
        1 => {
            // the word's route, as its sender types it: a word no account key reads is a mount's id
            let word = g.route_word();
            let route_key = match vike_model::accounts::account_keys::AccountRef::from_word(&word) {
                Ok(account) => RoutedOrderRoute::Account(account),
                Err(_) => RoutedOrderRoute::Mount(vike_model::MountId::new(&word)),
            };
            Command::OrderOn(Box::new(RoutedOrder { route_key, intent: intent(g) }))
        }
        2 => Command::Emulated(Box::new(EmulatedStep {
            parent: g.key(),
            mount_id: g.opt(Gen::mount),
            verb: match g.pick(3) {
                0 => EmulatedVerb::Child(intent(g)),
                1 => EmulatedVerb::End(EmulatedEnd::Filled),
                _ => {
                    let (cause, error) = law_end_cause(g);
                    EmulatedVerb::End(EmulatedEnd::Canceled { cause, error })
                }
            },
        })),
        3 => Command::Rebalance(Box::new(RebalanceStep {
            mount_id: g.mount(),
            label: g.word(),
            verb: match g.pick(3) {
                0 => RebalanceVerb::State(law(g)),
                1 => RebalanceVerb::Children(g.list(child_ref)),
                _ => RebalanceVerb::End(match g.opt(law_end_cause) {
                    None => RebalanceEnd::Filled,
                    Some((cause, error)) => RebalanceEnd::Canceled { cause, error },
                }),
            },
            id: g.opt(Gen::strategy_id),
        })),
        4 => Command::UpdateParams(Box::new(ParamsUpdate {
            venue: g.event_venue(),
            symbol: g.symbol(),
            interval: BarInterval::from_word(g.of(&["1m", "5m", "60t"])).expect("an interval word"),
            mount_id: g.opt(Gen::mount),
            params: vike_model::StrategyParams::Params(Default::default()),
        })),
        5 => Command::SetTradingState(g.code(&TRADING_STATE)),
        6 => Command::SetAccountTradingState {
            route_key: g.account(),
            state: g.code(&TRADING_STATE),
        },
        7 => Command::HoldAccount { route_key: g.account(), hold: g.b() },
        9 => Command::SetMargin(Box::new(MarginUpdate {
            venue: g.event_venue(),
            symbol: g.symbol(),
            initial_margin_requirement: g.f(),
        })),
        10 => Command::AdmitSymbol(Box::new(SymbolAdmission {
            route_key: g.account(),
            symbol: g.symbol(),
            grid: grid(g),
            contract_value: g.opt(contract_value),
            initial_mark: g.opt(Gen::f),
            initial_mark_ms: g.opt(Gen::i),
            quote_currency: g.opt(|g| Asset::from_word(&g.asset_word()).expect("asset")),
            quote_rate: g.opt(Gen::f),
            rate_as_of_ms: g.opt(Gen::i),
            initial_margin_requirement: g.opt(Gen::f),
            release: g.b(),
            margin_mode: g.opt(|g| g.code(&MARGIN_MODE)),
        })),
        11 => Command::ReconcileReports(Box::new(reports(g))),
        12 => Command::ConfirmReconcile(g.u()),
        _ => Command::Shutdown,
    }
}

/// Every `Ingest` the core journals, by its code.
pub(super) const INGEST_CODES: [u64; 4] = [0, 1, 4, 11];
pub(super) fn ingest_of(g: &mut Gen, code: u64) -> Ingest {
    match code {
        0 => {
            let code = g.pick(EVENT_CODES as usize) as u64;
            Ingest::Event(event_of(g, code))
        }
        1 => {
            let code = g.pick(EVENT_CODES as usize) as u64;
            Ingest::GatewayEvent(Box::new(GatewayEvent {
                event: event_of(g, code),
                route_key: g.account(),
                cursor: cursor(g),
            }))
        }
        4 => {
            let code = g.of(&COMMAND_CODES);
            Ingest::Command(command_of(g, code))
        }
        _ => Ingest::Watchdog,
    }
}

pub(super) fn cursor(g: &mut Gen) -> EventRingCursor {
    EventRingCursor { gateway_epoch: g.u(), sequence: g.u(), timestamp_ms: g.i() }
}

fn grid(g: &mut Gen) -> SymbolGrid {
    SymbolGrid {
        tick_size: g.opt(Gen::f),
        lot_size: g.opt(Gen::f),
        min_notional: g.opt(Gen::f),
        min_qty: g.opt(Gen::f),
        on_demand: g.b(),
        tick_bands: None,
    }
}

pub(super) fn contract_value(g: &mut Gen) -> ContractValue {
    ContractValue { kind: g.code(&NOTIONAL), per_unit: g.f() }
}

fn collar(g: &mut Gen) -> PriceCollar {
    PriceCollar { percent: g.f(), abs_floor: g.f() }
}

/// Drawn in the limits' wire order (their serde shape's), each per-symbol map at its place there, then written into
/// the rows: an `IndexMap`'s `insert` and `set_*` agree on a repeated symbol (the value replaced, its place kept).
pub(super) fn limits(g: &mut Gen) -> RiskLimits {
    let (tick_size, lot_size, min_notional, min_qty) =
        (g.opt(Gen::f), g.opt(Gen::f), g.opt(Gen::f), g.opt(Gen::f));
    let (max_notional_per_order, max_total_exposure, max_account_exposure, max_sizing_equity) =
        (g.opt(Gen::f), g.opt(Gen::f), g.opt(Gen::f), g.opt(Gen::f));
    let (max_orders_per_window, window_ms, max_leverage) =
        (g.opt(|g| g.u() as usize), g.i(), g.opt(Gen::f));
    let (block_reduce_only_overshoot, initial_margin_requirement) = (g.b(), g.opt(Gen::f));
    let margins = g.list(|g| (g.symbol(), g.f()));
    let (required_free_buying_power_percent, max_slippage_bps, require_fillable, price_collar) =
        (g.f(), g.opt(Gen::f), g.b(), g.opt(collar));
    let collars = g.list(|g| (g.symbol(), collar(g)));
    let grids = g.list(|g| (g.symbol(), grid(g)));
    let mut symbol_rows = SymbolRows::default();
    for (symbol, rate) in margins {
        symbol_rows.set_initial_margin(Symbol::new(&symbol), rate);
    }
    for (symbol, row) in collars {
        symbol_rows.set_collar(Symbol::new(&symbol), row);
    }
    for (symbol, row) in grids {
        symbol_rows.set_grid(Symbol::new(&symbol), row);
    }
    RiskLimits {
        tick_size,
        lot_size,
        min_notional,
        min_qty,
        max_notional_per_order,
        max_total_exposure,
        max_account_exposure,
        max_sizing_equity,
        max_orders_per_window,
        window_ms,
        max_leverage,
        block_reduce_only_overshoot,
        initial_margin_requirement,
        symbol_rows,
        required_free_buying_power_percent,
        max_slippage_bps,
        require_fillable,
        price_collar,
        deny_unadmitted_symbols: g.b(),
        // not drawn: a draw would move every golden `Snapshot` and every draw after it; the three positions have their
        // own round trip (`golden.rs`' `a_risk_limits_row_without_the_open_position_fields_reads_as_none`)
        open_positions_max: None,
        open_long_max: None,
        open_short_max: None,
        tick_bands: None,
    }
}

pub(super) fn order_record(g: &mut Gen) -> OrderRecord {
    OrderRecord {
        request: request(g),
        status: g.code(&ORDER_STATUS),
        venue_order_id: g.opt(|g| g.word().into()),
        filled_qty: g.f(),
        average_fill_price: g.f(),
        created_ms: g.opt(Gen::i),
        deferred_events: g.list(|g| {
            let code = g.pick(EVENT_CODES as usize) as u64;
            event_of(g, code)
        }),
        replaces: g.opt(Gen::key),
        lifetime_unknown: g.b(),
        combo_leg_fills: g.list(|g| [g.f(), g.f()]),
    }
}
