//! The typed payload's tests (journal format 39, decision 0316):
//! - every record kind, generated, round-trips: the value reads back equal (its named msgpack, the format-34 bytes,
//!   is byte-identical) and writes back byte for byte;
//! - golden bytes pin one record of every kind and every code table;
//! - each fallback (a venue off the roster, a route word that does not re-render, both trade-id shapes, a digest
//!   that is not hex, an order type this build does not know, an order client id we did not mint) reads back exact;
//! - a dictionary that disagrees is refused, never guessed: an undefined id, a rebind, a gap, a wrong kind, a
//!   `Snapshot`'s own id against the segment's;
//! - the codec writes exactly what the core journals, and a row a later build widened still reads.

use proptest::prelude::*;
use vike_execution::engine_snapshot::{EngineSnapshotCoin, EngineSnapshotFx, EngineSnapshotFxRate};
use vike_execution::rebalance::{RebalanceEnd, RebalanceEnded};
use vike_execution::recon::{ReconcileBalanceTolerance, ReconcileMode, ReconcilePolicy};
use vike_execution::{
    BalanceMode, Command, EmulatedEnd, EmulatedStep, EmulatedVerb, EngineSnapshot,
    EngineSnapshotAccount, FundingClock, GatewayEvent, Ingest, MarginUpdate, ParamsUpdate,
    PositionEntry, RebalanceChildRef, RebalanceStep, RebalanceVerb, ReconcileReports, RoutedOrder,
    SymbolAdmission,
};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef, parse_wire_account};
use vike_model::events::{
    AccountState, CancelCause, CommissionCorrectionEvent, Event, FillEvent, FundingEvent,
    LiquiditySide, OrderAccepted, OrderCancelRejected, OrderCanceled, OrderDenied, OrderExpired,
    OrderFilled, OrderLiquidated, OrderModified, OrderModifyRejected, OrderPartiallyFilled,
    OrderRejected, OrderSubmitted, OrderTriggered, PositionChanged, PositionClosed,
    PositionLiquidated, PositionOpened, PositionSide, RejectCause, TradeId,
};
use vike_model::orders::client_id::{
    OrderClientIdAccountCode, OrderClientIdStrategyCode, OrderIdKey, OrderIdKeyParts,
    OrderSessions, with_order_table,
};
use vike_model::orders::{
    ExecutionOwnership, ExecutionReport, ExecutionReportCommissionCorrection, ExecutionReportFill,
    ExecutionReportOrder,
};
use vike_model::test_support::{key, table};
use vike_model::{
    AccountTier, AccountVenuePosition, Asset, ConditionalAdjust, ConditionalIntent,
    ConditionalKindTerms, ContingencyType, ContractValue, EventRingCursor, ExerciseSpec,
    FillReport, InstrumentKey, MarginMode, MountId, NotionalKind, OrderAttributes, OrderBracket,
    OrderClientId, OrderClientIdOrigin, OrderCombo, OrderComboLeg, OrderIntent, OrderList,
    OrderListLeg, OrderPeg, OrderPegAnchor, OrderRecord, OrderRelease, OrderReleasePrice,
    OrderReleasePriceSide, OrderRequest, OrderStatus, OrderStatusReport, OrderStopAdjust,
    OrderStopAdjustTo, OrderStrategyId, OrderType, PositionStatusReport, PriceCollar, RebalanceLeg,
    RebalanceOptions, RebalanceRequest, ReconcileDivergenceKind, RefusalOrderDenial, RiskLimits,
    SeriesKey, StreamDelay, SymbolGrid, SymbolRows, TimeInForce, TradeClosedOpenLot,
    TradeClosedRow, TradingState, TriggerBy, Venue,
};

use super::dictionary::{DictKind, SegmentDictionary};
use super::fields::{
    A, AssetStated, F, Get, I, JournalCodec, List, O, Opt, Put, R, S, T, Ty, V, X,
};
use super::records::{
    apply_dictionary_frame, decode_frame, decode_record, encode_dictionary_frame, encode_record,
    record_head,
};
use super::wire::{CodecError, CodecResult, Dec, Enc};
use crate::record::{
    JournalDeniedRepeat, JournalOrderTakeClose, JournalPositionSnapshotAccount, JournalRecord,
    JournalSnapshotBarClock, JournalSnapshotClosedTrades, JournalSnapshotContingency,
    JournalSnapshotMountAttribution, JournalSnapshotOrderEmulation,
    JournalSnapshotOrderEmulationArm, JournalSnapshotOrderModify, JournalSnapshotRebalance,
    JournalStrategyFile, MomentTimeoutCause, OrderEmulationRecord, OrderHeldRelease,
    PortfolioSample, PortfolioSampleVenue,
};

// ---- the code tables, each pinned: (value, code) -----------------------------------------------------------------

const TIME_IN_FORCE: [(TimeInForce, u64); 8] = [
    (TimeInForce::Gtc, 0),
    (TimeInForce::Ioc, 1),
    (TimeInForce::Fok, 2),
    (TimeInForce::Gtd, 3),
    (TimeInForce::Day, 4),
    (TimeInForce::PostOnly, 5),
    (TimeInForce::AtOpen, 6),
    (TimeInForce::AtClose, 7),
];
const ORDER_STATUS: [(OrderStatus, u64); 14] = [
    (OrderStatus::Initialized, 0),
    (OrderStatus::Submitted, 1),
    (OrderStatus::Accepted, 2),
    (OrderStatus::Triggered, 3),
    (OrderStatus::PartiallyFilled, 4),
    (OrderStatus::Filled, 5),
    (OrderStatus::Canceled, 6),
    (OrderStatus::Rejected, 7),
    (OrderStatus::Denied, 8),
    (OrderStatus::Expired, 9),
    (OrderStatus::PendingCancel, 10),
    (OrderStatus::Liquidated, 11),
    (OrderStatus::Emulated, 12),
    (OrderStatus::Released, 13),
];
const CONTINGENCY: [(ContingencyType, u64); 3] =
    [(ContingencyType::Oto, 0), (ContingencyType::Oco, 1), (ContingencyType::Ouo, 2)];
const TRIGGER_BY: [(TriggerBy, u64); 3] =
    [(TriggerBy::Last, 0), (TriggerBy::Mark, 1), (TriggerBy::Index, 2)];
const MARGIN_MODE: [(MarginMode, u64); 3] =
    [(MarginMode::Cash, 0), (MarginMode::Cross, 1), (MarginMode::Isolated, 2)];
const LIQUIDITY: [(LiquiditySide, u64); 3] =
    [(LiquiditySide::Maker, 0), (LiquiditySide::Taker, 1), (LiquiditySide::Unknown, 2)];
const POSITION_SIDE: [(PositionSide, u64); 3] =
    [(PositionSide::Both, 0), (PositionSide::Long, 1), (PositionSide::Short, 2)];
const NOTIONAL: [(NotionalKind, u64); 2] = [(NotionalKind::Linear, 0), (NotionalKind::Inverse, 1)];
const TIER: [(AccountTier, u64); 3] =
    [(AccountTier::Paper, 0), (AccountTier::Demo, 1), (AccountTier::Live, 2)];
const BALANCE_MODE: [(BalanceMode, u64); 2] =
    [(BalanceMode::Delta, 0), (BalanceMode::Authoritative, 1)];
const TRADING_STATE: [(TradingState, u64); 3] =
    [(TradingState::Active, 0), (TradingState::Reducing, 1), (TradingState::Halted, 2)];
const PEG_ANCHOR: [(OrderPegAnchor, u64); 4] = [
    (OrderPegAnchor::Best, 0),
    (OrderPegAnchor::Mid, 1),
    (OrderPegAnchor::Market, 2),
    (OrderPegAnchor::Primary, 3),
];
const RELEASE_SIDE: [(OrderReleasePriceSide, u64); 2] =
    [(OrderReleasePriceSide::Above, 0), (OrderReleasePriceSide::Below, 1)];
const REJECT_CAUSE: [(RejectCause, u64); 2] =
    [(RejectCause::NothingToReduce, 0), (RejectCause::PostOnlyWouldCross, 1)];
/// `CancelCause`, every code but `VenueUnknown`'s (24, which [`cancel_cause`] draws on its own): `golden_code_tables`
/// pins each.
const CANCEL_CAUSE: [(CancelCause, u64); 26] = [
    (CancelCause::Unstated, 0),
    (CancelCause::User, 1),
    (CancelCause::Acked, 2),
    (CancelCause::Venue, 3),
    (CancelCause::Oco, 4),
    (CancelCause::Ouo, 5),
    (CancelCause::ParentEnded, 6),
    (CancelCause::Expired, 7),
    (CancelCause::PostOnly, 8),
    (CancelCause::ReduceOnly, 9),
    (CancelCause::Margin, 10),
    (CancelCause::SelfTrade, 11),
    (CancelCause::Disconnect, 12),
    (CancelCause::MarketMakerProtection, 13),
    (CancelCause::Settled, 14),
    (CancelCause::ClosedDuringGap, 15),
    (CancelCause::Reconciled, 16),
    (CancelCause::GoneAtRestart, 17),
    (CancelCause::PaperLostAtRestart, 18),
    (CancelCause::ReleaseRefused, 19),
    (CancelCause::VolumeCap, 20),
    (CancelCause::SimulationEnded, 21),
    (CancelCause::Refused, 22),
    (CancelCause::Node, 23),
    (CancelCause::MarketHalted, 25),
    (CancelCause::VenueAdmin, 26),
];
/// A cancel's cause as a producer sets it: any code, `VenueUnknown` (the venue's words in a WARN line alone) as often
/// as all the others.
fn cancel_cause(g: &mut Gen) -> CancelCause {
    if g.b() { CancelCause::VenueUnknown } else { g.code(&CANCEL_CAUSE) }
}
const OWNERSHIP: [(ExecutionOwnership, u64); 2] =
    [(ExecutionOwnership::Ours, 0), (ExecutionOwnership::Foreign, 1)];
const RECONCILE_MODE: [(ReconcileMode, u64); 3] =
    [(ReconcileMode::Synthesize, 0), (ReconcileMode::Quarantine, 1), (ReconcileMode::Hybrid, 2)];
const DIVERGENCE: [(ReconcileDivergenceKind, u64); 10] = [
    (ReconcileDivergenceKind::MissingFill, 0),
    (ReconcileDivergenceKind::MissingTerminal, 1),
    (ReconcileDivergenceKind::OrphanLocalOrder, 2),
    (ReconcileDivergenceKind::UnknownOrder, 3),
    (ReconcileDivergenceKind::PositionDrift, 4),
    (ReconcileDivergenceKind::PositionOnlyExternal, 5),
    (ReconcileDivergenceKind::OrphanLocalPosition, 6),
    (ReconcileDivergenceKind::BalanceDrift, 7),
    (ReconcileDivergenceKind::JournalDivergence, 8),
    (ReconcileDivergenceKind::OrderTermsDrift, 9),
];
const MOMENT_CAUSE: [(MomentTimeoutCause, u64); 3] = [
    (MomentTimeoutCause::Deadline, 0),
    (MomentTimeoutCause::Superseded, 1),
    (MomentTimeoutCause::Shutdown, 2),
];
const ORDER_TYPE: [(OrderType, u64); 10] = [
    (OrderType::Market, 0),
    (OrderType::Limit, 1),
    (OrderType::Stop, 2),
    (OrderType::StopLimit, 3),
    (OrderType::TakeProfit, 4),
    (OrderType::MarketToLimit, 5),
    (OrderType::Trailing, 6),
    (OrderType::TrailingLimit, 7),
    (OrderType::Pegged, 8),
    (OrderType::TrailingTakeProfit, 9),
];
/// `RefusalOrderDenial`, its catalog order: the denial's id word beside its code.
const DENIAL: [(&str, u64); 53] = [
    ("order.risk.invalid_side", 0),
    ("order.risk.halted", 1),
    ("order.halted", 2),
    ("order.risk.reduce_only", 3),
    ("order.risk.reduce_only_overshoot", 4),
    ("order.risk.non_positive_size", 5),
    ("order.risk.quote_rate_stale", 6),
    ("order.risk.no_mark_for_mounted_symbol", 7),
    ("order.risk.price_collar", 8),
    ("order.risk.below_min_qty", 9),
    ("order.risk.no_reference_price", 10),
    ("order.risk.below_min_notional", 11),
    ("order.risk.over_max_notional", 12),
    ("order.risk.over_max_exposure", 13),
    ("order.risk.account_exposure_unpriced", 14),
    ("order.risk.over_account_exposure", 15),
    ("order.risk.insufficient_margin", 16),
    ("order.risk.impact_over_slippage_budget", 17),
    ("order.risk.impact_not_fillable", 18),
    ("order.risk.rate_limited", 19),
    ("order.risk.not_a_combo", 20),
    ("order.risk.repeated_leg_symbol", 21),
    ("order.risk.leg_zero_ratio", 22),
    ("order.risk.leg_no_mark", 23),
    ("order.risk.leg_off_grid_qty", 24),
    ("order.risk.symbol_not_admitted", 25),
    ("order.risk.cash_oversell", 26),
    ("order.risk.cash_overbuy", 27),
    ("order.risk.over_mount_leverage", 28),
    ("order.risk.account_not_running", 29),
    ("order.orders_held", 30),
    ("order.account_stopped", 31),
    ("order.risk.gateway_link_down", 32),
    ("order.risk.venue_link_down", 33),
    ("order.risk.mount_budget_latch", 34),
    ("order.risk.awaiting_first_balance", 35),
    ("order.risk.awaiting_reconcile", 36),
    ("order.risk.strategy_refused", 37),
    ("order.risk.tag_busy", 38),
    ("order.risk.broken_terms", 39),
    ("order.risk.input_hold", 40),
    ("order.risk.mount_stopped", 41),
    ("order.risk.restored_tag", 42),
    ("order.risk.undeclared_symbol", 43),
    ("order.risk.broken_list", 44),
    ("order.risk.broken_combo", 45),
    ("order.rebalance.broken", 46),
    ("order.rebalance.child", 47),
    ("order.risk.no_such_order", 48),
    ("order.risk.unstated", 49),
    ("order.backtest.volume_cap", 50),
    ("order.backtest.latency_reject", 51),
    ("order.risk.open_risk_full", 52),
];

fn denial_of(word: &str) -> RefusalOrderDenial {
    RefusalOrderDenial::of_id(
        vike_model::RefusalOrderDenialId::from_word(word).expect("a catalog id"),
    )
}

// ---- a deterministic value source a strategy fills ---------------------------------------------------------------

/// Every value a generated record holds comes from these lists, in turn, so one strategy varies every field.
#[derive(Debug, Clone)]
struct Gen {
    words: Vec<String>,
    nums: Vec<f64>,
    ints: Vec<i64>,
    bits: Vec<bool>,
    at: usize,
}

const SYMBOLS: [&str; 5] =
    ["BTCUSDT.P", "ETHUSDT", "EURUSD", "0xa1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718", ""];
const VENUE_WORDS: [&str; 6] = ["binance", "bybit", "sim", "hyperliquid", "nosuchvenue", "Bybit"];
const ROUTE_WORDS: [&str; 6] =
    ["binance", "bybit#ALT", "binance#lower", "nosuchvenue", "sim#DEFAULT", "okx#B2"];
const ASSETS: [&str; 5] = ["USDT", "BTC", "usdt", "FDUSD", "USDC"];
const ORDER_IDS: [&str; 10] = [
    "deadbeef17",
    "deadbeef0",
    "westVdeadbeef123",
    "E000000k3x9q2m7d1p4OL",
    "E000007k3x9q2m7d1p5OL",
    "0x3fa9c1d2e3f40516",
    "EXT-ORD-12",
    "deadbeef017",
    "sess12345",
    "",
];

impl Gen {
    fn fixed() -> Gen {
        Gen {
            words: vec!["alpha".into(), "β-label".into()],
            nums: vec![1.5, -0.0, 2.25, 100.0],
            ints: vec![4, -3, 1, 7, 2],
            bits: vec![true, false, true, true, false],
            at: 0,
        }
    }
    fn next(&mut self) -> usize {
        self.at += 1;
        self.at
    }
    fn b(&mut self) -> bool {
        let i = self.next();
        self.bits[i % self.bits.len()]
    }
    fn f(&mut self) -> f64 {
        let i = self.next();
        self.nums[i % self.nums.len()]
    }
    fn i(&mut self) -> i64 {
        let i = self.next();
        self.ints[i % self.ints.len()]
    }
    fn u(&mut self) -> u64 {
        self.i().unsigned_abs()
    }
    fn i32(&mut self) -> i32 {
        self.i() as i32
    }
    fn pick(&mut self, n: usize) -> usize {
        (self.u() % n as u64) as usize
    }
    fn of<X: Clone>(&mut self, all: &[X]) -> X {
        all[self.pick(all.len())].clone()
    }
    fn code<X: Clone>(&mut self, table: &[(X, u64)]) -> X {
        self.of(table).0
    }
    fn opt<X>(&mut self, f: impl FnOnce(&mut Gen) -> X) -> Option<X> {
        if self.b() { Some(f(self)) } else { None }
    }
    fn list<X>(&mut self, mut f: impl FnMut(&mut Gen) -> X) -> Vec<X> {
        let n = self.pick(3);
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(f(self));
        }
        out
    }
    fn word(&mut self) -> String {
        let i = self.next();
        self.words[i % self.words.len()].clone()
    }
    fn symbol(&mut self) -> String {
        if self.b() { self.of(&SYMBOLS).to_owned() } else { self.word() }
    }
    fn sym(&mut self) -> Symbol {
        Symbol::new(&self.symbol())
    }
    fn venue(&mut self) -> String {
        self.of(&VENUE_WORDS).to_owned()
    }
    fn venue_typed(&mut self) -> Venue {
        self.of(&Venue::ALL)
    }
    /// An event's, an order request's or an order group's venue (typed): [`Self::venue`]'s draw, so a roster word writes the same code
    /// it wrote as text; a word off the roster, which neither can name, is drawn as the user's.
    fn event_venue(&mut self) -> Venue {
        Venue::from_word(&self.venue()).unwrap_or(Venue::User)
    }
    fn asset_word(&mut self) -> String {
        self.of(&ASSETS).to_owned()
    }
    fn asset(&mut self) -> Option<Asset> {
        let word = self.asset_word();
        self.opt(|_| Asset::from_word(&word).expect("an asset word"))
    }
    fn label(&mut self) -> AccountLabel {
        match self.pick(3) {
            0 => AccountLabel::Default,
            1 => AccountLabel::parse("ALT").expect("a label"),
            _ => AccountLabel::parse("B2").expect("a label"),
        }
    }
    fn account(&mut self) -> AccountRef {
        AccountRef { venue: self.venue_typed(), label: self.label() }
    }
    fn account_word(&mut self) -> String {
        self.of(&["DEFAULT", "ALT", "", "B2"]).to_owned()
    }
    /// [`Self::account_word`]'s draw as a label (format 41's step typed the fields it was drawn for): `DEFAULT` and the
    /// empty word are the default account.
    fn account_label(&mut self) -> AccountLabel {
        parse_wire_account(&self.account_word()).unwrap_or(AccountLabel::Default)
    }
    fn route_word(&mut self) -> String {
        self.of(&ROUTE_WORDS).to_owned()
    }
    /// [`Self::route_word`]'s draw as an account (format 41's step typed the keys it was drawn for): a word no account
    /// key reads (off the roster, a lower-case or `DEFAULT` label) is the placeholder's, `Venue::User`'s default
    /// account.
    fn route(&mut self) -> AccountRef {
        AccountRef::from_word(&self.route_word())
            .unwrap_or_else(|_| AccountRef::sole_account_of(Venue::User))
    }
    fn oid(&mut self) -> OrderClientId {
        if self.b() {
            OrderClientId::new(self.of(&ORDER_IDS))
        } else {
            OrderClientId::new(&self.word())
        }
    }
    fn oid_text(&mut self) -> String {
        self.oid().as_str().to_owned()
    }
    /// An id's key in the test table, the one every round trip here reads and writes through.
    fn key(&mut self) -> OrderIdKey {
        vike_model::test_support::key(self.oid().as_str())
    }
    fn trade_id(&mut self) -> TradeId {
        match self.pick(3) {
            0 => TradeId::paper(self.key(), self.u()),
            1 => TradeId::new("T-8812-x").expect("text"),
            _ => TradeId::new(format!("venue{}", self.u())).expect("text"),
        }
    }
    fn trade_text(&mut self) -> String {
        if self.b() { self.trade_id().text_in(&table()).to_string() } else { self.word() }
    }
    /// The id [`Self::trade_text`] draws, held as an id: the same draws, so a record that held that text as a `String`
    /// holds this id and writes its bytes (an empty word, which no id holds, draws an id instead).
    fn trade_id_of_text(&mut self) -> TradeId {
        if self.b() {
            self.trade_id()
        } else {
            TradeId::new(self.word()).unwrap_or_else(|_| self.trade_id())
        }
    }
    fn mount(&mut self) -> MountId {
        MountId::new(self.of(&["sm-btc-1", "", "trend.rs#2"]))
    }
    fn strategy_id(&mut self) -> OrderStrategyId {
        OrderStrategyId::new(self.u().max(1)).expect("non-zero")
    }
}

prop_compose! {
    fn source()(
        words in prop::collection::vec("[a-zA-Z0-9 é._-]{0,10}", 1..6),
        nums in prop::collection::vec(prop_oneof![
            Just(f64::NAN), Just(-0.0), Just(0.0), Just(f64::INFINITY), any::<f64>(), -1.0e6..1.0e6f64,
        ], 1..12),
        ints in prop::collection::vec(any::<i64>(), 1..12),
        bits in prop::collection::vec(any::<bool>(), 1..40),
    ) -> Gen {
        Gen { words, nums, ints, bits, at: 0 }
    }
}

// ---- builders: one value of every type, every field from the source -----------------------------------------------

fn request(g: &mut Gen) -> OrderRequest {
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

fn order_type(g: &mut Gen) -> OrderType {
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

fn kind_terms(g: &mut Gen) -> ConditionalKindTerms {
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
const EVENT_CODES: u64 = 22;
fn event_of(g: &mut Gen, code: u64) -> Event {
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
const INTENT_CODES: u64 = 16;
fn intent_of(g: &mut Gen, code: u64) -> OrderIntent {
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

fn intent(g: &mut Gen) -> OrderIntent {
    let code = g.pick(INTENT_CODES as usize) as u64;
    intent_of(g, code)
}

fn child_ref(g: &mut Gen) -> RebalanceChildRef {
    RebalanceChildRef {
        label: g.word(),
        reduce_only: g.b(),
        order_client_id: g.key(),
        id: g.opt(Gen::strategy_id),
    }
}

fn law(g: &mut Gen) -> serde_json::Value {
    if g.b() {
        serde_json::json!({"slot": g.u(), "progress": 0.5, "child": g.oid_text(), "steps": [1, -2, "x"]})
    } else {
        serde_json::Value::Null
    }
}

fn reports(g: &mut Gen) -> ReconcileReports {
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
const COMMAND_CODES: [u64; 13] = [0, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 18];
fn command_of(g: &mut Gen, code: u64) -> Command {
    match code {
        0 => Command::Order(intent(g)),
        1 => {
            Command::OrderOn(Box::new(RoutedOrder { route_key: g.route_word(), intent: intent(g) }))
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
const INGEST_CODES: [u64; 4] = [0, 1, 4, 11];
fn ingest_of(g: &mut Gen, code: u64) -> Ingest {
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

fn cursor(g: &mut Gen) -> EventRingCursor {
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

fn contract_value(g: &mut Gen) -> ContractValue {
    ContractValue { kind: g.code(&NOTIONAL), per_unit: g.f() }
}

fn collar(g: &mut Gen) -> PriceCollar {
    PriceCollar { percent: g.f(), abs_floor: g.f() }
}

/// Drawn in the limits' wire order (their serde shape's), each per-symbol map at its place there, then written into
/// the rows: an `IndexMap`'s `insert` and `set_*` agree on a repeated symbol (the value replaced, its place kept).
fn limits(g: &mut Gen) -> RiskLimits {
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
        tick_bands: None,
    }
}

fn order_record(g: &mut Gen) -> OrderRecord {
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

fn engine(g: &mut Gen) -> EngineSnapshot {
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

fn emulation_record(g: &mut Gen) -> OrderEmulationRecord {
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
fn law_end_cause(g: &mut Gen) -> (CancelCause, Option<vike_errors::NestedError>) {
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

fn snapshot(g: &mut Gen) -> JournalRecord {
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
            order_client_id: g.oid(),
            parent: g.opt(Gen::oid),
            linked: g.list(Gen::oid),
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
        }),
        gateway_cursors: g.list(|g| (g.route(), cursor(g))),
        held_releases: g.list(|g| OrderHeldRelease { route_key: g.account(), request: request(g) }),
        recent_order_client_ids: g.list(|g| (g.oid(), g.i())),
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
                fee_per_unit: g.f(),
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
        order_client_id_mounts: g.list(|g| (g.oid(), g.mount())),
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

fn execution_report(g: &mut Gen) -> ExecutionReport {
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

/// The record kinds a typed segment holds, by code (11, `SharedCloseTimeout`, is retired).
const RECORD_CODES: [u8; 19] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19];
fn record_of(g: &mut Gen, code: u8) -> JournalRecord {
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

// ---- the checks ----------------------------------------------------------------------------------------------------

/// The named msgpack payload (format 34..=38) of `record`: two records are the same value when these are equal.
fn named(record: &JournalRecord) -> Vec<u8> {
    let mut buffer = Vec::new();
    with_order_table(&table(), || crate::frame::encode_into(&mut buffer, record));
    buffer
}

/// `record` written into a segment whose table is `dict`: the dictionary frame its first words need (empty when
/// none), then its payload.
fn write(record: &JournalRecord, dict: &mut SegmentDictionary) -> (Vec<u8>, Vec<u8>) {
    let mut payload = Vec::new();
    encode_record(&mut payload, &record.as_record_ref(), dict, Some(&table()))
        .expect("the record encodes");
    let mut frame = Vec::new();
    encode_dictionary_frame(&mut frame, dict);
    (frame, payload)
}

/// The round trip: the record reads back the same value, through a reader that met the dictionary frame first, and
/// writes back byte for byte.
fn round_trip(record: &JournalRecord) {
    let mut writer = SegmentDictionary::default();
    let (frame, payload) = write(record, &mut writer);
    let mut reader = SegmentDictionary::default();
    if !frame.is_empty() {
        assert!(
            matches!(decode_frame(&frame, &mut reader, &table()), Ok(None)),
            "the dictionary frame reads as no record"
        );
    }
    let back = decode_frame(&payload, &mut reader, &table())
        .expect("the record decodes")
        .expect("a record");
    assert_eq!(named(&back), named(record), "the value reads back: {record:?}");
    let mut again = SegmentDictionary::default();
    let (frame_again, payload_again) = write(&back, &mut again);
    assert_eq!(
        (&frame_again, &payload_again),
        (&frame, &payload),
        "the value writes back byte for byte"
    );
    let head = record_head(&payload).expect("a head").expect("a record");
    assert_eq!(
        head,
        (crate::record_sequence(record), record_now_ms(record)),
        "the head is the record's"
    );
}

fn record_now_ms(record: &JournalRecord) -> i64 {
    vike_model::test_support::in_table(|| serde_json::to_value(record))
        .expect("json")
        .as_object()
        .and_then(|o| o.values().next())
        .and_then(|v| v.get("now_ms"))
        .and_then(serde_json::Value::as_i64)
        .expect("every record has now_ms")
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_command_round_trips(mut g in source()) {
        for code in INGEST_CODES {
            round_trip(&JournalRecord::Command { sequence: g.u(), now_ms: g.i(), message: ingest_of(&mut g, code) });
        }
    }

    #[test]
    fn every_event_command_and_intent_round_trips(mut g in source()) {
        for code in 0..EVENT_CODES {
            round_trip(&JournalRecord::Command { sequence: 1, now_ms: 2, message: Ingest::Event(event_of(&mut g, code)) });
        }
        for code in COMMAND_CODES {
            round_trip(&JournalRecord::Command { sequence: 1, now_ms: 2, message: Ingest::Command(command_of(&mut g, code)) });
        }
        for code in 0..INTENT_CODES {
            round_trip(&JournalRecord::Command {
                sequence: 1,
                now_ms: 2,
                message: Ingest::Command(Command::Order(intent_of(&mut g, code))),
            });
        }
    }

    #[test]
    fn a_snapshot_round_trips(mut g in source()) {
        round_trip(&snapshot(&mut g));
    }

    /// A `Snapshot` whose engines, live and waiting, carry modify-chain rows (format 49's position 31), which `engine`
    /// leaves empty so every pin keeps its sample: drawn after the record, several to an engine.
    #[test]
    fn a_snapshot_with_chain_members_round_trips(mut g in source()) {
        let mut record = snapshot(&mut g);
        if let JournalRecord::Snapshot { engines, awaiting_engines, .. } = &mut record {
            for e in engines.iter_mut().chain(awaiting_engines.iter_mut()) {
                e.chain_members = g.list(|g| (g.oid(), g.oid()));
            }
        }
        round_trip(&record);
    }

    #[test]
    fn every_other_record_kind_round_trips(mut g in source()) {
        for code in RECORD_CODES {
            round_trip(&record_of(&mut g, code));
        }
    }

    /// Bytes nobody wrote never panic the reader: every strict prefix of a record is refused, and a record with one
    /// byte changed reads as a value or is refused.
    #[test]
    fn a_damaged_payload_is_refused_never_a_panic(mut g in source(), at in any::<prop::sample::Index>(), byte in any::<u8>()) {
        let record = record_of(&mut g, 15);
        let mut writer = SegmentDictionary::default();
        let (frame, payload) = write(&record, &mut writer);
        let mut reader = SegmentDictionary::default();
        apply_dictionary_frame(&frame, &mut reader).expect("the frame applies");
        for end in 0..payload.len() {
            prop_assert!(decode_record(&payload[..end], &reader, Some(&table())).is_err(), "a prefix of {end} bytes read as a record");
        }
        let mut damaged = payload.clone();
        let i = at.index(damaged.len());
        damaged[i] = byte;
        let _ = decode_record(&damaged, &reader, Some(&table()));
    }
}

// ---- golden bytes ----------------------------------------------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One record of every kind, built from [`Gen::fixed`] into a fresh segment: `(code, its dictionary frame, its
/// payload)`. ⚠ A change here is a FORMAT change: these bytes are what format 39 is.
///
/// `record 4` and `record 5` moved with their SAMPLE, not their format, when their venue fields became `Venue`: the
/// draw's off-roster `nosuchvenue` (a `0` and a `Name` word) is `Venue::User` now (its code), so the word left the
/// frame and the ids after it moved down one. What the codec writes for a typed field is `TYPED_FIELD_PINS`'.
///
/// `record 1` moved with format 40 (B6b) and with its sample: its engine row's `n` is 31 (position 30, the stand-in
/// flag), and the draw's route word `nosuchvenue`, no account key, is a stand-in on `Venue::User`'s default account now
/// (its code at position 18, the flag's bitmap bit set), so the word left the record's dictionary and the ids after it
/// moved down one.
///
/// `record 1` moved again with journal format 41's typed accounts, and with its sample only: the draw's empty account
/// word is not a label, so it draws `AccountLabel::Default` now, the null word (id 0); the `""` entry left the
/// record's dictionary and `ALT` after it moved down one. A label writes the bytes its word wrote
/// (`the_addendum_fields_write_the_rows_their_words_wrote`).
///
/// `record 1` (its engine's deferred `OrderRejected`), `record 15` (the `ExecutionReport`), `record 18` (the
/// `DeniedRepeat`) and `command gateway event` moved with journal format 42 (SPEC_NO_TEXT §5): a refusal record writes
/// no words, so its words left the dictionary and the draws after them moved (`a_refusal_record_journals_no_words`
/// pins one row of each, before and after).
///
/// `record 1`, `record 16` and `record 17` moved with journal format 44 (`codec_format_44_tests`): a `Snapshot`'s
/// emulated and rebalance rows have one more trailing position (their law's row, absent for these documents), the
/// unverified window writes its causes and no words (its sample draws the words as a cause), and an unknown account
/// writes its cause beside the words a build before the step reads.
///
/// `record 1` and `snapshot count clock` moved with journal format 48 (D6) by one byte: a `Snapshot` row has one more
/// trailing position (`takes`, 18, absent for these documents then), so its count is `13` where it was `12`.
/// `record 19` is the `OrderTakeClose` a flatten's take writes; its take row's count is `0f` since the row's trailing
/// `owner` (12), `kept_stops` (13) and `watched` (14), all absent here, joined it. `record 1`'s take (its `Snapshot`'s
/// 18) moved by that count byte alone when `watched` joined: not a format step.
/// `record 1` moved with journal format 49: its engine row's `n` is 32 (position 31, the modify-chain members, absent
/// here: no byte, the bitmap's size unmoved), one byte.
/// `record 1` and every typed `Snapshot` pin moved with #4668's `modifies` (position 19, after D6's 18): the row's
/// count is `14`; `record 1`'s sample draws both lists now, a take at 18 and a modify at 19 (bitmap `ffab0f`), so its
/// `takes` is no longer absent; the pins' documents hold neither (their count byte alone moved).
///
/// `record 1` moved by its engine account row's `n` byte alone (19) when what a venue balance paid for took position
/// 18 (`EngineSnapshotAccount::paid_at_balance_sync`, absent at 0.0: no byte, the bitmap's size unmoved). Not a format
/// step: a build before it skips the trailing position, and a row without it reads 0.0. It moved by that byte alone
/// again (20) when what the venue holds less of a paid long took position 19 (`EngineSnapshotAccount::paid_shortfall`,
/// absent while empty), likewise. A different row from the `Snapshot`'s own 18 and 19 above: the two moves are each
/// one byte of their own row and touch no byte of the other's.
const GOLDEN: &[(&str, &str, &str)] = &[
    // GOLDEN-TABLE
    ("record 0", "", "c10003020301010b"),
    (
        "record 1",
        "",
        "c10107040f01010645555255534402020475736474010308ceb22d6c6162656c05040d77657374566465616462656566050507453030303030300506024f4c010705616c706861010832307861316232633364346535663630373138323933613462356336643765386639306131623263336434653566363037313802090455534443020a03425443050b086465616462656566030c024232040d08736d2d6274632d31030e03414c54040f0a7472656e642e72732332851114ffab0f018a0520efef7f6f0e010201900115b7ff1b0000000000000240000000000000f83f00000000000002400000000000000080000000000000594000000000000002400704000000000000594000000000000002400103000000000000024000000000000059400000000000000080120203000000000000f83f000000000000008001011a051b00000000000059400000000000000080000000000000f83f020805010104007b00da010adf01a20121bfeb55ff0101050cd8d1d1c9fdb6d0dd2406020108000000000000594007000000000000f83f0708010104007b000208ceb22d6c6162656c020000000000000240000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0208ceb22d6c6162656c000000000000f83f0000000000000080010311060d020b646561646265656630313704010104007b00bf0114f7f70102010700000000000059400101000000000000594001010100000000000000800101ff010801130407000000000000f83f000000000000008001000000000000f83f0100000000000002400000000000005940010207000000000000008000000000000002400000000000005940020900000000000002400a000000000000f83f0200020b6465616462656566303137020000000000005940000000000000000080010676656e7565340000000000000080000000000000005940010108ceb22d6c6162656c010105616c70686101010676656e75653403000000000000008004fe0100020115051f030e000000000000008000000000000059400203010702040307040b0107028b01040b01050cd8d1d1c9fdb6d0dd24067a0bdf06020108000000000000f83f000000000000024000000000000000800153096f0101000000000000008000000000000059400000000000000080000000000000f83f000000000000024026040e0000000000005940000000000000f83f01120203000000000000024000000000000059400205616c706861007b040f0208ceb22d6c6162656c6b0baf030e0104000000000000f83f0000000000005940005309b501040000000000000080000000000000f83f000000000000024000000000000000802e040f000000000000f83f000000000000024000000000000059400112020300000000000000800000000000000240080c0d01c10106170104007b000205616c706861010208ceb22d6c6162656ca601217fbf57ff010104007b00fe01070e0000000000000240030000000000000240030e040208ceb22d6c6162656c010205616c706861010000000000000240000000000000f83f000000000000024001000102010000000000000059400302010e000000000000f83f0b02030300000000000059400a0306000000000000f83f00000000000002401e0203000000000000f83f021203050000000000000240000000000000008001490ddf1e0d000000000000008000000000000002400000000000005940000000000000f83f000000000000024003003030303316030512433a5c55736572735c6d655c732e726861690301020e0c03070200000000000000040501a8010203080ca20121bfeb55ff0101050cd8d1d1c9fdb6d0dd2406020108000000000000594007000000000000f83f0708010104007b000208ceb22d6c6162656c020000000000000240000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0201050cd8d1d1c9fdb6d0dd2406020104007b0008018001051e0201420dff1f0708ceb22d6c6162656c04080300000000000059400e0200000000000002400000000000005940000000000000f83f00000000000000800000000000000240013109ff010305616c70686104080300000000000002400000000000005940000000000000f83f0b02030000000000000002400504070e0208010104007b00000140060e08ceb22d6c6162656c033384a56368696c64a8ceb22d6c6162656ca870726f6772657373cb3fe0000000000000a4736c6f7407a573746570739301fea17803000000000000000100000000000000008001d9020fef0f020705020e0000000000005940000000000000f83f010104007b00010205616c70686100000000000059400201050cd8d1d1c9fdb6d0dd2406020b6465616462656566303137028b01040b01050cd8d1d1c9fdb6d0dd24067a0bdf06020108000000000000f83f000000000000024000000000000000800153096f0101000000000000008000000000000059400000000000000080000000000000f83f000000000000024026040e0000000000005940000000000000f83f01120203000000000000024000000000000059400205616c706861007b040f0208ceb22d6c6162656c6b0baf030e0104000000000000f83f0000000000005940005309b501040000000000000080000000000000f83f000000000000024000000000000000802e040f000000000000f83f000000000000024000000000000059400112020300000000000000800000000000000240080c0d010104007b0001cb01077f040e0f01050cd8d1d1c9fdb6d0dd2406020b6465616462656566303137a10121ffeb55ff010205616c7068610e0104000000000000008001000000000000008000000000000059400708010104007b000205616c706861020000000000000080000000000000f83f01000102010000000000000000800302010e00000000000002400b02030300000000000000800a03060000000000000240000000000000f83f1e0203000000000000024002120305000000000000f83f0000000000005940040000000000000080",
    ),
    (
        "record 2",
        "c1ff03050107453030303030300502024f4c0303024232",
        "c10203021203060201010cd8d1d1c9fdb6d0dd24020803",
    ),
    (
        "record 3",
        "c1ff0205010d77657374566465616462656566010208ceb22d6c6162656c",
        "c1030302b1010305a601217fbf57ff010101007b00fe01020e0000000000000080030000000000000080030e040205616c706861010208ceb22d6c6162656c0100000000000000800000000000005940000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0205616c706861",
    ),
    (
        "record 4",
        "c1ff010101323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138",
        "c10403025901015603070e021c040ffe0100000000000002400000000000005940000000000000f83f1c040fff0100000000000002400000000000005940000000000000f83f0116051fff01010100000000000002400000000000005940",
    ),
    (
        "record 5",
        "c1ff0205010d77657374566465616462656566010208ceb22d6c6162656c",
        "c10503027c02030101007b00740bbf03fe01020e000000000000008000000000000059400000000000000080005309b5010400000000000059400000000000000240000000000000f83f00000000000059402e040f0000000000000240000000000000f83f0000000000000080011202030000000000005940000000000000f83f",
    ),
    (
        "record 6",
        "c1ff0205010d77657374566465616462656566010205616c706861",
        "c1060302c60104070101007b000000000000000080b50121ffdaeff6010208ceb22d6c6162656c020205000000000000f83f02000000000000f83f000000000000024004020208ceb22d6c6162656c0101007b0000000000000000f83f0000000000000240000000000000f83f000000000000024001040303020e0001000000000000000080000000000000f83f0b02030300000000000059400a0306000000000000f83f00000000000002401e0203000000000000f83f0212030500000000000002400000000000000080",
    ),
    ("record 7", "c1ff0105010d77657374566465616462656566", "c10703020701010101007b00"),
    (
        "record 8",
        "c1ff0305010d77657374566465616462656566010208ceb22d6c6162656c030303414c54",
        "c1080302ac010305a601217fbf57ff010101007b00fe01020e0000000000000080030000000000000080030e040205616c706861010208ceb22d6c6162656c0100000000000000800000000000005940000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0403",
    ),
    ("record 9", "c1ff0105010d77657374566465616462656566", "c10903020802030101007b0004"),
    ("record 10", "", "c10a030208020205616c706861"),
    // B8 (spec B, 2026-12-12): `n` 6, position 2 (`missing`) absent, 4 the series `hyperliquid:EURUSD:60t` (`0e 01
    // 02`: a code, a Symbol id, a Name id), 5 the input `(sm-btc-1, vix)` (`03 04`: a Mount id, a Name id); the row
    // before it is `MOMENT_BEFORE_B8`
    (
        "record 12",
        "c1ff04010106455552555344050203363074040308736d2d6274632d31050403766978",
        "c10c03020c063b020401010e0102010304",
    ),
    ("record 13", "", "c10d03020e02020b030201074e4f542d484558"),
    (
        "record 14",
        "c1ff010101323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138",
        "c10e03021b040eff0101150307000000000000e83fc0a907000000000000e03f",
    ),
    (
        "record 15",
        "c1ff04010106455552555344050207453030303030300503024f4c02040475736474",
        "c10f03026f01016c10f796070400020101020cd8d1d1c9fdb6d0dd240308ceb22d6c6162656c303030332d08ff0e00000000000059400301000000000000f83f00000000000002400000000000005940000000000000f83f1a040f0105616c706861000000000000008004000000000000f83f18",
    ),
    (
        "record 16",
        "c1ff02050107453030303030300502024f4c",
        "c11003025608b70120303132333435363738394142434445463031323334353637383941424344454602040e0201010cd8d1d1c9fdb6d0dd2402020b646561646265656630313701120203fc946adeaeff08d5010405616c706861",
    ),
    (
        "record 17",
        "",
        "c1110302530101014f051bff0100366e6f74206b6e6f776e3a2061206e65776572206275696c64206a6f75726e616c656420776879206173206120636175736520636f646512020343456f6e05eb91f6010405616c706861",
    ),
    (
        "record 18",
        "c1ff02010132307861316232633364346535663630373138323933613462356336643765386639306131623263336434653566363037313805020d576b33783971326d3764317034",
        "c11203021001010d0dce0fff010102070408020107",
    ),
    (
        "record 19",
        "c1ff08010108ceb22d6c6162656c030203414c5405030d77657374566465616462656566050407453030303030300505024f4c0106064555525553440307024232040808736d2d6274632d31",
        "c1130302e0020101dc020fef0f020105020200000000000002400000000000005940010103007b00010208ceb22d6c6162656c00000000000002400201040cd8d1d1c9fdb6d0dd2405020b6465616462656566303137028e01040b01040cd8d1d1c9fdb6d0dd24057d0bdf0602060800000000000059400000000000000080000000000000f83f0153096f0101000000000000f83f0000000000000240000000000000f83f0000000000005940000000000000008026040e0000000000000240000000000000594001120203000000000000008000000000000002400208ceb22d6c6162656c0078040f0205616c7068616b0baf030e060400000000000059400000000000000240005309b50104000000000000f83f00000000000059400000000000000080000000000000f83f2e040f00000000000059400000000000000080000000000000024001120203000000000000f83f0000000000000080080708010103007b00",
    ),
    (
        "command fill",
        "c1ff04050107453030303030300502024f4c01030645555255534402040475736474",
        "c100298080dfc5db664b01010000460dff1f00020b64656164626565663031370201010cd8d1d1c9fdb6d0dd24020203080000000000005940000000000000f83f0000000000000080040002000000000000594001",
    ),
    (
        "command gateway event",
        "c1ff01030103414c54",
        "c100298080dfc5db66280101012403070311060d020b6465616462656566303137040102010c030702000000000000000405",
    ),
    (
        "command submit",
        "c1ff02010108ceb22d6c6162656c05020d77657374566465616462656566",
        "c100298080dfc5db66b6010101040000af0121ffdaeff6010205616c7068610201050000000000005940020000000000005940000000000000008004020205616c7068610102007b0000000000000000594000000000000000800000000000005940000000000000008001040303010e000100000000000000f83f00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f",
    ),
    // `bar_clock`'s position 3 (the owner's «да», 2026-12-02): `07 04 0b c427 01 8425` is the clock row, n 4, bitmap
    // positions 0, 1 and 3 (`bar_ms` 0 is absent), the width 2 370 last
    (
        "snapshot count clock",
        "",
        "c101298080dfc5db660205010864656164626565660402016d1c140e0801010900010b05110207040bc4270184250700000000000000",
    ),
    // an arm id as numbers (§5.6.1, the owner's «A да» of 2026-12-02): `Wk3x9q2m7d1p4a42` is the name word
    // `Wk3x9q2m7d1p4a` (id 1, defined once per segment) and `01 01 00 2a 00` (ours, prefix 1, decimal, 42, no suffix),
    // where its text was `02 10` and 16 bytes
    ("arm id", "c1ff0105010e576b33783971326d376431703461", "c107298080dfc5db660701010101002a00"),
    // every intent naming an order by its id, pinned from the build whose ids were TEXT; a key writes
    // these same bytes (a foreign id as its text, ours as numbers), so they hold across the type change
    ("intent cancel", "", "c100298080dfc5db660c010104000202054558542d39"),
    (
        "intent cancel batch",
        "c1ff0105010e576b33783971326d376431703461",
        "c100298080dfc5db661201010400030202054558542d390101002a00",
    ),
    (
        "intent modify",
        "c1ff0105010e576b33783971326d376431703461",
        "c100298080dfc5db661d010104000417040b0101002a0000000000000000400000000000e05740",
    ),
    ("intent confirm", "", "c100298080dfc5db660c010104000502054558542d39"),
    (
        "intent disarm",
        "c1ff0105010e576b33783971326d376431703461",
        "c100298080dfc5db660d010104000b0701010101002a00",
    ),
    (
        "intent bracket stem",
        "c1ff0101010742544355534454",
        "c100298080dfc5db663b010104000935097f01ff010102000000000000004000000000000059400000000000c057400000000000805b40020c627261636b65742d7374656d",
    ),
    (
        "intent order list",
        "c1ff020101074254435553445405020e576b33783971326d376431703461",
        "c100298080dfc5db666c010104000d660407ff0101031d0c8f080200000000000000400100000000000059400002054558542d391f0cd70f010000000000000040020000000000c0574000000201020102002a00210ccf0f010000000000000040010000000000405a40000002010102056c65672d32",
    ),
    (
        "intent combo",
        "c1ff020101014101020142",
        "c100298080dfc5db662f010104000c2908bf0402000000000000f03f02040303010204030302017b14ae47e17a843f0002076331636f6d626f",
    ),
    // format 41's law ends (SPEC_NO_TEXT §3.4): an emulated end's code 2 and its row (the cause's code, no error), and
    // a rebalance End row's positions 1 and 2 (the cause's code, the error's id and its two text params), 0 absent
    (
        "command emulated end",
        "c1ff0205010e576b33783971326d376431703461040208736d2d6274632d31",
        "c100298080dfc5db6613010104020e03070101002a0002010203020101",
    ),
    (
        "command rebalance end",
        "c1ff01040108736d2d6274632d31",
        "c100298080dfc5db664c0101040347040f01027262023e0306173a02035fdf49948795ae6f020410726562616c616e636520372028726229041b726573746172743a20696e63726561736573206e6f742073656e7407",
    ),
];

/// The pinned records: one of every kind by its code, and a `Command` of each venue-event door and of an order.
fn golden_samples() -> Vec<(String, JournalRecord)> {
    let mut samples: Vec<(String, JournalRecord)> = RECORD_CODES
        .iter()
        .map(|&code| (format!("record {code}"), record_of(&mut Gen::fixed(), code)))
        .collect();
    let command =
        |message| JournalRecord::Command { sequence: 41, now_ms: 1_764_633_600_000, message };
    samples.push(("command fill".into(), command(Ingest::Event(event_of(&mut Gen::fixed(), 0)))));
    samples.push(("command gateway event".into(), command(ingest_of(&mut Gen::fixed(), 1))));
    samples.push((
        "command submit".into(),
        command(Ingest::Command(Command::Order(intent_of(&mut Gen::fixed(), 0)))),
    ));
    samples.push(("snapshot count clock".into(), count_clock_snapshot()));
    for (label, command) in law_end_samples() {
        samples.push((
            label.into(),
            JournalRecord::Command {
                sequence: 41,
                now_ms: 1_764_633_600_000,
                message: Ingest::Command(command),
            },
        ));
    }
    samples.push((
        "arm id".into(),
        JournalRecord::OrderEmulationDisarmed {
            sequence: 41,
            now_ms: 1_764_633_600_000,
            arm_id: key("Wk3x9q2m7d1p4a42"),
        },
    ));
    samples.extend(id_samples());
    samples
}

/// One intent of each kind that names an order by its id, as a `Command` record: a foreign id and one of
/// ours (written as numbers), a batch of both, an arm, a bracket's stem, a list's legs and a combo's. Their bytes were
/// pinned while the ids were text (`OrderClientId`, `String`): a key writes the bytes its text wrote.
fn id_samples() -> Vec<(String, JournalRecord)> {
    let id = key;
    let (foreign, ours) = ("EXT-9", "Wk3x9q2m7d1p4a42");
    let command = |intent| JournalRecord::Command {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        message: Ingest::Command(Command::Order(intent)),
    };
    let mut list = vike_model::build_ladder(&vike_model::LadderSpec {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        targets: vec![vike_model::LadderTarget { price: 105.0, qty: 2.0 }],
        account: None,
    })
    .expect("a ladder");
    for (leg, text) in list.legs.iter_mut().zip([foreign, ours, "leg-2"]) {
        leg.order_client_id = Some(id(text));
    }
    let bracket = OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: Some(id("bracket-stem")),
    };
    let combo_leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
        symbol: symbol.into(),
        ratio,
        limit: None,
    };
    let combo = OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: vec![combo_leg("A", 1), combo_leg("B", -1)],
        net_limit: Some(0.01),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: Some(id("c1combo")),
    };
    let modify = OrderIntent::Modify {
        order_client_id: id(ours),
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: Some(95.5),
    };
    [
        ("intent cancel", OrderIntent::Cancel(id(foreign))),
        ("intent cancel batch", OrderIntent::CancelBatch(vec![id(foreign), id(ours)])),
        ("intent modify", modify),
        ("intent confirm", OrderIntent::Confirm(id(foreign))),
        ("intent disarm", OrderIntent::DisarmConditional { arm_id: id(ours) }),
        ("intent bracket stem", OrderIntent::Bracket(Box::new(bracket))),
        ("intent order list", OrderIntent::OrderList(Box::new(list))),
        ("intent combo", OrderIntent::Combo(Box::new(combo))),
    ]
    .into_iter()
    .map(|(label, intent)| (label.to_string(), command(intent)))
    .collect()
}

/// Format 41's law ends (SPEC_NO_TEXT §3.4), canceled: an emulated parent's by its user (code 2, the cause alone) and a
/// rebalance's by the node with its error (the End row's positions 1 and 2), each under its own id.
fn law_end_samples() -> Vec<(&'static str, Command)> {
    let ended = RebalanceEnded::Stopped {
        name: "rebalance 7 (rb)".into(),
        why: "restart: increases not sent".into(),
    };
    vec![
        (
            "command emulated end",
            Command::Emulated(Box::new(EmulatedStep {
                parent: key("Wk3x9q2m7d1p4a42"),
                mount_id: Some("sm-btc-1".into()),
                verb: EmulatedVerb::End(EmulatedEnd::Canceled {
                    cause: CancelCause::User,
                    error: None,
                }),
            })),
        ),
        (
            "command rebalance end",
            Command::Rebalance(Box::new(RebalanceStep {
                mount_id: "sm-btc-1".into(),
                label: "rb".into(),
                verb: RebalanceVerb::End(RebalanceEnd::by_node(&ended)),
                id: OrderStrategyId::new(7),
            })),
        ),
    ]
}

/// A `Snapshot` holding one trade-count mount's ledger whose clock states its last bar's width: `bar_clock`'s position
/// 3 (`last_bar_width_ms`, the owner's «да» of 2026-12-02), pinned on its own.
fn count_clock_snapshot() -> JournalRecord {
    let clock = JournalSnapshotBarClock {
        timestamp: 2_530,
        index: 1,
        bar_ms: 0,
        last_bar_width_ms: Some(2_370),
    };
    JournalRecord::Snapshot {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        engines: Vec::new(),
        order_client_id_session: "deadbeef".into(),
        order_client_id_sequence: 9,
        arm_sequence: Some(0),
        order_emulation_arms: Vec::new(),
        contingencies: Vec::new(),
        mount_attribution: Vec::new(),
        gateway_cursors: Vec::new(),
        held_releases: Vec::new(),
        recent_order_client_ids: Vec::new(),
        emulated: Vec::new(),
        closed_trades: vec![JournalSnapshotClosedTrades {
            mount_id: "m".into(),
            bar_clock: Some(clock),
            ..Default::default()
        }],
        awaiting_engines: Vec::new(),
        order_client_id_mounts: Vec::new(),
        order_client_id_past_sessions: Vec::new(),
        rebalances: Vec::new(),
        mount_pnl_peaks: Vec::new(),
        takes: Vec::new(),
        modifies: Vec::new(),
        hash: 7,
    }
}

/// `EngineSnapshotAccount::paid_at_balance_sync`, the account row's position 18 (what a venue balance paid for), reads
/// back as written; a record without it (every golden one: `0.0` is absent) reads `0.0`.
#[test]
fn a_snapshots_paid_cost_round_trips_at_position_18() {
    let mut engine = engine(&mut Gen::fixed());
    engine.account.paid_at_balance_sync = 9_250.5;
    let record = JournalRecord::Snapshot {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        engines: vec![engine],
        order_client_id_session: "deadbeef".into(),
        order_client_id_sequence: 9,
        arm_sequence: Some(0),
        order_emulation_arms: Vec::new(),
        contingencies: Vec::new(),
        mount_attribution: Vec::new(),
        gateway_cursors: Vec::new(),
        held_releases: Vec::new(),
        recent_order_client_ids: Vec::new(),
        emulated: Vec::new(),
        closed_trades: Vec::new(),
        awaiting_engines: Vec::new(),
        order_client_id_mounts: Vec::new(),
        order_client_id_past_sessions: Vec::new(),
        rebalances: Vec::new(),
        mount_pnl_peaks: Vec::new(),
        takes: Vec::new(),
        modifies: Vec::new(),
        hash: 7,
    };
    round_trip(&record);
}

/// **Position 18 is the account row's last, and a build before it skips it** (`crates/vike-journal/CLAUDE.md`'s
/// fourteenth counter-example, typed): written only when not zero, as the row's last bytes, so a reader of fewer
/// positions (a build before it reads 18) skips it to the row's `len` (`RowR::end`), and a row without it reads 0.0.
#[test]
fn an_engine_account_rows_paid_cost_is_its_last_position_and_a_shorter_reader_skips_it() {
    use super::wire::get_row;
    let mut account = engine(&mut Gen::fixed()).account;
    account.paid_at_balance_sync = 9_250.5;
    let (paid, back) = through::<Ty, EngineSnapshotAccount>(&account);
    assert_eq!(back.paid_at_balance_sync.to_bits(), 9_250.5_f64.to_bits());
    assert!(paid.ends_with(&9_250.5_f64.to_le_bytes()), "position 18 is the row's last bytes");
    let dict = SegmentDictionary::default();
    let shorter = |r: &mut Dec<'_>| -> CodecResult<(Venue,)> { Ok(get_row!(r; V)) };
    let mut r = Dec::new(&paid, &dict);
    assert_eq!(shorter(&mut r), Ok((account.venue,)));
    assert_eq!(
        r.at,
        paid.len(),
        "a reader of fewer positions skips the rest, position 18 with them"
    );
    account.paid_at_balance_sync = 0.0;
    let (unpaid, back) = through::<Ty, EngineSnapshotAccount>(&account);
    assert_eq!(back.paid_at_balance_sync.to_bits(), 0.0_f64.to_bits());
    assert!(unpaid.len() < paid.len(), "a row without position 18 writes none of its bytes");
}

/// `EngineSnapshotAccount::paid_shortfall`, the account row's position 19 (what the venue holds less of a paid long than
/// the book), reads back as written, after position 18; a row without it (every golden one: empty is absent) reads none
/// and writes none of its bytes (`crates/vike-journal/CLAUDE.md`'s fifteenth counter-example, typed).
#[test]
fn a_snapshots_paid_shortfall_round_trips_at_position_19() {
    let mut account = engine(&mut Gen::fixed()).account;
    account.paid_at_balance_sync = 9_250.5;
    let (without, _) = through::<Ty, EngineSnapshotAccount>(&account);
    account.paid_shortfall = vec![(Symbol::new("BTCUSDT"), 0.1), (Symbol::new("ETHUSDT"), -0.25)];
    let (with, back) = through::<Ty, EngineSnapshotAccount>(&account);
    let read: Vec<(String, u64)> =
        back.paid_shortfall.iter().map(|(s, q)| (s.to_string(), q.to_bits())).collect();
    assert_eq!(
        read,
        [("BTCUSDT".to_owned(), 0.1_f64.to_bits()), ("ETHUSDT".to_owned(), (-0.25_f64).to_bits())]
    );
    assert_eq!(back.paid_at_balance_sync.to_bits(), 9_250.5_f64.to_bits(), "position 18 unmoved");
    assert!(with.len() > without.len(), "an empty position 19 writes none of its bytes");
}

#[test]
fn golden_bytes_pin_one_record_of_every_kind() {
    let mut drift = Vec::new();
    for (label, record) in golden_samples() {
        let mut dict = SegmentDictionary::default();
        let (frame, payload) = write(&record, &mut dict);
        let pinned = GOLDEN.iter().find(|(l, _, _)| *l == label);
        if pinned.is_none_or(|(_, f, p)| *f != hex(&frame) || *p != hex(&payload)) {
            drift.push(format!("    (\"{label}\", \"{}\", \"{}\"),", hex(&frame), hex(&payload)));
        }
        round_trip(&record);
    }
    assert!(
        drift.is_empty(),
        "format 39's bytes moved; the table they are now:\n{}",
        drift.join("\n")
    );
}

/// **A take row's `kept_stops` is a trailing position** (D6, round 7): the row written before it (`record 19` with its
/// take row's count `0d`) reads it 0, and a take that kept a stop writes it and reads it back. A build before it
/// skips the position, as `a_row_a_later_build_widened_reads_its_known_positions` reads any widened row.
#[test]
fn a_take_row_from_before_kept_stops_reads_it_zero_and_a_kept_stop_round_trips() {
    let (_, frame, payload) =
        GOLDEN.iter().find(|(l, _, _)| *l == "record 19").expect("record 19 is pinned");
    let before = payload.replacen("dc020fef0f", "dc020def0f", 1);
    assert_ne!(before, *payload, "PREMISE: the take row's count");
    let mut reader = SegmentDictionary::default();
    assert!(matches!(decode_frame(&unhex(frame), &mut reader, &table()), Ok(None)));
    let back = decode_frame(&unhex(&before), &mut reader, &table()).expect("it reads");
    let Some(JournalRecord::OrderTakeClose { sequence, now_ms, take }) = back else {
        panic!("a take: {back:?}")
    };
    assert_eq!(take.kept_stops, 0.0);
    let take = JournalOrderTakeClose { kept_stops: 4.0, ..take };
    round_trip(&JournalRecord::OrderTakeClose { sequence, now_ms, take });
}

/// **A take row's `watched` is a trailing position** (S3's 4c): the row written before it (`record 19` with its take
/// row's count `0e`) reads it empty, and a take watching a kept move of each kind writes it and reads it back: a
/// cancel-first move's old order whose replacement is still to place (`(old, old)`) and a replace-first pair (`(old,
/// new)`). A build before it skips the position, as `a_row_a_later_build_widened_reads_its_known_positions` reads any
/// widened row.
#[test]
fn a_take_row_from_before_watched_reads_it_empty_and_a_watched_pair_round_trips() {
    let (_, frame, payload) =
        GOLDEN.iter().find(|(l, _, _)| *l == "record 19").expect("record 19 is pinned");
    let before = payload.replacen("dc020fef0f", "dc020eef0f", 1);
    assert_ne!(before, *payload, "PREMISE: the take row's count");
    let mut reader = SegmentDictionary::default();
    assert!(matches!(decode_frame(&unhex(frame), &mut reader, &table()), Ok(None)));
    let back = decode_frame(&unhex(&before), &mut reader, &table()).expect("it reads");
    let Some(JournalRecord::OrderTakeClose { sequence, now_ms, take }) = back else {
        panic!("a take: {back:?}")
    };
    assert!(take.watched.is_empty(), "{:?}", take.watched);
    let key = vike_model::test_support::key;
    let watched = vec![(key("c8"), key("c8")), (key("c9"), key("c10"))];
    let take = JournalOrderTakeClose { watched, ..take };
    round_trip(&JournalRecord::OrderTakeClose { sequence, now_ms, take });
}

/// The VENUE of the journaled commands that carry one as their own field (`ReconcileReports`, `ParamsUpdate`,
/// `MarginUpdate`) and of a `Snapshot`'s engine and its account, each a roster venue: `(label, dictionary frame,
/// typed payload, named payload)`. Pinned while the fields were `String` and unchanged since they are
/// `vike_model::Venue`: a roster venue writes its code in the row (format 39) and its word in the named payload
/// (34..=38), whichever type holds it.
///
/// `snapshot engine` moved with format 40 (B6b) and its sample, as `GOLDEN`'s `record 1` did: the engine row's `n` is
/// 31, the draw's `nosuchvenue` route word is a stand-in on `Venue::User`'s default account (typed at position 18, the
/// flag's bit set, the word gone from the dictionary), and the named payload says `stand_in` and `user`. It moved
/// again with format 42, as `record 1` did: its deferred `OrderRejected` writes no words, and the draws after them moved.
/// It moved with format 48 by its count byte alone (`takes`, absent here), as `record 1`'s count did then.
/// And with format 49, as `record 1` did: the engine row's `n` is 32 (the modify-chain members, absent), one byte. And
/// with #4668's `modifies` by its count byte alone again (position 19, absent here).
/// It moved again by its account row's `n` byte alone, as `record 1` did, when that row took position 18, and again
/// when it took position 19.
/// `reconcile reports` moved by its row's `n` byte alone (15 to 16) when the row took its trailing `balance_read_ms`,
/// which the draw leaves absent.
/// `snapshot engine`'s NAMED payload moved with format 50 alone (its account's keys say «commission»; its frame and
/// typed payload did not move): [`a_named_payload_from_before_format_50_reads_its_charge_in_this_builds_words`] reads
/// the payload it was.
const VENUE_PINS: &[(&str, &str, &str, &str)] = &[
    // VENUE-PIN-TABLE
    (
        "reconcile reports",
        "c1ff06010132307861316232633364346535663630373138323933613462356336643765386639306131623263336434653566363037313801020645555255534405030d776573745664656164626565660204047573647405050477657374030603414c54",
        "c100298080dfc5db66cf010101040bc901107f77020201420fff37ff010108ceb22d6c6162656c0205616c706861050700000000000002400000000000005940000000000000f83f010e0000000000000080000000000000594001370cff0f0e02010676656e75653408ceb22d6c6162656c0103007b0008000000000000f83f00000000000000800000000000000240040002012109ff00ff010101000000000000f83f00000000000000800800000000000000008005062d010500000000000000594012020300000000000002400000000000005940030604",
        "81a7436f6d6d616e6483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a76d65737361676581a7436f6d6d616e6481b05265636f6e63696c655265706f7274738ea576656e7565a56279626974a573696e636501a66f7264657273918da576656e7565a373696da673796d626f6cd9323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138ae76656e75655f6f726465725f6964a8ceb22d6c6162656caf6f726465725f636c69656e745f6964a5616c706861a473696465fdaa6f726465725f74797065ae747261696c696e675f6c696d6974a3717479cb4002000000000000aa66696c6c65645f717479cb4059000000000000ad617665726167655f7072696365cb3ff8000000000000a6737461747573a95355424d4954544544a974696d657374616d7007ad747269676765725f7072696365cb8000000000000000a5747261696ccb4059000000000000a566696c6c73918ca576656e7565ab68797065726c6971756964a673796d626f6ca6455552555344a874726164655f6964a676656e756534ae76656e75655f6f726465725f6964a8ceb22d6c6162656caf6f726465725f636c69656e745f6964b077657374566465616462656566313233a47369646504a86c6173745f717479cb3ff8000000000000aa6c6173745f7072696365cb8000000000000000aa636f6d6d697373696f6ecb4002000000000000b0636f6d6d697373696f6e5f6173736574a475736474ae6c69717569646974795f73696465a56d616b6572a974696d657374616d7001a9706f736974696f6e739188a576656e7565a373696da673796d626f6cd9323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138ad706f736974696f6e5f73696465a44c4f4e47a3717479cb3ff8000000000000ad617665726167655f7072696365cb8000000000000000a974696d657374616d7004ab6d617267696e5f6d6f6465a443617368af69736f6c617465645f6d617267696ecb8000000000000000a6706f6c69637985a764656661756c74aa51756172616e74696e65a87065725f6b696e6480b7686f6c645f65787465726e616c5f696e7374616e636573c3b56c6f63616c5f696e7374616e63655f6f726967696ea477657374ab6f726465725f7465726d73aa53796e74686573697a65a762616c616e6365cb4059000000000000b767656e65726174655f6d697373696e675f6f7264657273c2b17265636f6e63696c655f62616c616e6365c3ab62616c616e63655f746f6c82a96162735f666c6f6f72cb4002000000000000a872656c5f66726163cb4059000000000000a9726f7574655f6b6579a76f6b7823414c54b46c697374735f747269676765725f6f7264657273c3b066657463685f737461727465645f6d7302ae62616c616e63655f6661696c6564c3",
    ),
    (
        "update params",
        "c1ff0201010742544355534454050202316d",
        "c100298080dfc5db6614010104040f05170101020981a6506172616d7380",
        "81a7436f6d6d616e6483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a76d65737361676581a7436f6d6d616e6481ac557064617465506172616d7384a576656e7565a762696e616e6365a673796d626f6ca742544355534454a8696e74657276616ca2316da6706172616d7381a6506172616d7380",
    ),
    (
        "set margin",
        "c1ff01010103425443",
        "c100298080dfc5db6611010104090c03070e019a9999999999b93f",
        "81a7436f6d6d616e6483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a76d65737361676581a7436f6d6d616e6481a95365744d617267696e83a576656e7565ab68797065726c6971756964a673796d626f6ca3425443ba696e697469616c5f6d617267696e5f726571756972656d656e74cb3fb999999999999a",
    ),
    (
        "snapshot engine",
        "",
        "c101298080dfc5db660c01010645555255534402020475736474010305616c70686105040d77657374566465616462656566050507453030303030300506024f4c010708ceb22d6c6162656c010832307861316232633364346535663630373138323933613462356336643765386639306131623263336434653566363037313802090455534443020a03425443050b086465616462656566040c016da305140f080101840520efef7f6f03010201900115b7ff1b000000000000008000000000000059400000000000000080000000000000f83f00000000000002400000000000000080070400000000000002400000000000000080010300000000000000800000000000000240000000000000f83f1202030000000000005940000000000000f83f01011a051b0000000000000240000000000000f83f0000000000005940020805010104007b00d4010adf019f0121bfeb55ff0101050cd8d1d1c9fdb6d0dd240602010800000000000002400700000000000059400708010104007b000205616c706861020000000000000080000000000000f83f01000102010000000000000000800302010e00000000000002400b02030300000000000000800a03060000000000000240000000000000f83f1e0203000000000000024002120305000000000000f83f00000000000059400205616c7068610000000000005940000000000000f83f010311060d020b646561646265656630313704010104007b00bf0114f7f701030107000000000000024001010000000000000240010101000000000000f83f0101ff0108011304070000000000005940000000000000f83f0100000000000059400100000000000000800000000000000240010207000000000000f83f00000000000000800000000000000240020900000000000000800a00000000000059400200020b646561646265656630313702000000000000024000000000000000f83f010676656e756534000000000000f83f000000000000000240010105616c706861010108ceb22d6c6162656c01010676656e75653403000000000000f83f04fe0100020115051f030e000000000000f83f00000000000002400203010702040307040b0900010b05110c07040bc4270184250700000000000000",
        "81a8536e617073686f748ca873657175656e636529a66e6f775f6d73cf0000019adc5be000a7656e67696e657391de001ca576656e7565a36f6b78a673796d626f6ca6455552555344ab71756f74655f6173736574a475736474b47265647563655f6f6e6c795f6f6e5f636c6f7365c3ad65787472615f73796d626f6c7390ad74726164696e675f7374617465a85265647563696e67a66c696d697473de0013a97469636b5f73697a65cb8000000000000000a86c6f745f73697a65cb4059000000000000ac6d696e5f6e6f74696f6e616ccb8000000000000000a76d696e5f717479c0b66d61785f6e6f74696f6e616c5f7065725f6f72646572cb3ff8000000000000b26d61785f746f74616c5f6578706f73757265cb4002000000000000b16d61785f73697a696e675f657175697479cb8000000000000000b56d61785f6f72646572735f7065725f77696e646f7707a977696e646f775f6d7302ac6d61785f6c65766572616765cb4002000000000000bb626c6f636b5f7265647563655f6f6e6c795f6f76657273686f6f74c3ba696e697469616c5f6d617267696e5f726571756972656d656e74cb8000000000000000b8696e697469616c5f6d617267696e5f62795f73796d626f6c81a5616c706861cb8000000000000000d92272657175697265645f667265655f627579696e675f706f7765725f70657263656e74cb4002000000000000b06d61785f736c6970706167655f627073cb3ff8000000000000b0726571756972655f66696c6c61626c65c3ac70726963655f636f6c6c617282a770657263656e74cb4059000000000000a96162735f666c6f6f72cb3ff8000000000000ae677269645f62795f73796d626f6c81a645555255534484a97469636b5f73697a65cb4002000000000000a86c6f745f73697a65cb3ff8000000000000a76d696e5f717479cb4059000000000000a96f6e5f64656d616e64c3b764656e795f756e61646d69747465645f73796d626f6c73c3b0676174655f6f726465725f74696d65739204fda872656769737472799192b07765737456646561646265656631323389a772657175657374de001faf6f726465725f636c69656e745f6964b5453030303030306b33783971326d37643170344f4ca576656e7565a56279626974a673796d626f6ca6455552555344a47369646504a3717479cb4002000000000000aa6f726465725f74797065ae747261696c696e675f6c696d6974a57072696365c0ad747269676765725f7072696365cb4059000000000000ab7265647563655f6f6e6c79c3ad74696d655f696e5f666f726365a841545f434c4f5345aa6774645f657870697279c0a974696d657374616d7004af706172656e745f6f726465725f6964c0b06c696e6b65645f6f726465725f69647391b077657374566465616462656566313233ad6f726465725f6c6973745f6964a5616c706861b0636f6e74696e67656e63795f74797065a34f554fa6776569676874cb8000000000000000a473746f70c0a5747261696ccb3ff8000000000000a765787472656d65c0a86f6e5f636c6f7365c3ab6d617267696e5f6d6f6465a543726f7373a76163636f756e74a744454641554c54aa646174615f64656c617981a744656c6179656481a66c61675f6d73c0b0646973706c61795f7175616e74697479cb8000000000000000a772656c6561736581a2617407ac6c696d69745f6f6666736574cb4002000000000000a370656782a6616e63686f72a77072696d617279a66f6666736574cb8000000000000000aa6174747269627574657382ad73776565705f746f5f66696c6cc3b464697363726574696f6e6172795f616d6f756e74cb4002000000000000ad747261696c5f70657263656e74cb3ff8000000000000a661646a75737482a26174cb4002000000000000a2746f81a8747261696c696e6782a473746f70cb3ff8000000000000ad747261696c5f70657263656e74cb4059000000000000a6737461747573a84163636570746564ae76656e75655f6f726465725f6964a5616c706861aa66696c6c65645f717479cb4059000000000000b2617665726167655f66696c6c5f7072696365cb3ff8000000000000aa637265617465645f6d73c0af64656665727265645f6576656e74739184a474797065ad4f7264657252656a6563746564af6f726465725f636c69656e745f6964ab6465616462656566303137a974696d657374616d7002a56361757365b5706f73745f6f6e6c795f776f756c645f63726f7373a87265706c61636573b077657374566465616462656566313233b06c69666574696d655f756e6b6e6f776ec3a76163636f756e74de0010a576656e7565a36f6b78a46d756c749192a8ceb22d6c6162656ccb4002000000000000a7696e76657273659192a6455552555344cb4002000000000000b561646d69747465645f6d617267696e5f6d6f6465739192a6455552555344a543726f7373ac6d756c745f64656661756c74cb3ff8000000000000ac62616c616e63655f6d6f6465ad617574686f7269746174697665a9706f736974696f6e73919293a373696dd9323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138a44c4f4e4782a473697a65cb4059000000000000ad617665726167655f7072696365cb3ff8000000000000ac7265616c697a65645f706e6ccb4059000000000000ab636c6f7365645f706e6c7391cb8000000000000000a762616c616e6365cb4002000000000000b162616c616e6365735f62795f617373657490a56d61726b73919292a56279626974a8ceb22d6c6162656ccb3ff8000000000000ac66756e64696e675f70616964cb8000000000000000b0636f6d6d697373696f6e735f70616964cb4002000000000000b4636f6d6d697373696f6e735f62795f61737365749292a455534443cb800000000000000092a3425443cb4059000000000000b4636f6d6d697373696f6e5f636f727265637465649294b370617065722d64656164626565663031372d32cb4002000000000000a0cb3ff800000000000094a676656e756534cb3ff8000000000000a0cb4002000000000000ae7365656e5f74726164655f69647391a5616c706861b266736d5f6f6e6c795f74726164655f69647391a8ceb22d6c6162656cb47365656e5f6c69717569646174696f6e5f69647391a676656e756534b864726f707065645f7465726d696e616c5f6f6e5f6c69766503ab6571756974795f73656564cb3ff8000000000000b5636f6c6c6563745f6170706c6965645f66696c6c73c3a66e6f775f6d7302a87374616e645f696ec3a9726f7574655f6b6579a475736572b46163636f756e745f63757272656e63795f736574c3a474696572a46c697665ae66756e64696e675f636c6f636b739185a673796d626f6ca5616c706861ae6e6578745f74696d657374616d7007a472617465cb3ff8000000000000a57072696365cb4002000000000000b1736574746c65645f74696d657374616d7001b36e61746976655f74696d655f72656c65617365c3af62726f6b65725f636f64655f6c656e03af7365656e5f74726164655f646179739107b366736d5f6f6e6c795f74726164655f64617973920403b066696c6c5f77696e646f775f6461797307b5656e6465645f6f72646572735f6c6566745f6f757404b76f726465725f636c69656e745f69645f73657373696f6ea86465616462656566b86f726465725f636c69656e745f69645f73657175656e636509ac61726d5f73657175656e636500b46f726465725f656d756c6174696f6e5f61726d7390ad636f6e74696e67656e6369657390b16d6f756e745f6174747269627574696f6e90af676174657761795f637572736f727390ad636c6f7365645f7472616465739182a86d6f756e745f6964a16da96261725f636c6f636b84a974696d657374616d70cd09e2a5696e64657801a66261725f6d7300b16c6173745f6261725f77696474685f6d73cd0942a46861736807",
    ),
];

fn venue_pin_samples() -> Vec<(&'static str, JournalRecord)> {
    let command = |command| JournalRecord::Command {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        message: Ingest::Command(command),
    };
    let reports = ReconcileReports { venue: Venue::Bybit, ..reports(&mut Gen::fixed()) };
    let params = ParamsUpdate {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        interval: BarInterval::from_word("1m").expect("an interval word"),
        mount_id: None,
        params: vike_model::StrategyParams::Params(Default::default()),
    };
    let margin = MarginUpdate {
        venue: Venue::Hyperliquid,
        symbol: "BTC".into(),
        initial_margin_requirement: 0.1,
    };
    let engine = engine(&mut Gen::fixed());
    let engine = EngineSnapshot {
        venue: Venue::Okx,
        account: EngineSnapshotAccount { venue: Venue::Okx, ..engine.account.clone() },
        ..engine
    };
    let mut snapshot = count_clock_snapshot();
    if let JournalRecord::Snapshot { engines, .. } = &mut snapshot {
        *engines = vec![engine];
    }
    vec![
        ("reconcile reports", command(Command::ReconcileReports(Box::new(reports)))),
        ("update params", command(Command::UpdateParams(Box::new(params)))),
        ("set margin", command(Command::SetMargin(Box::new(margin)))),
        ("snapshot engine", snapshot),
    ]
}

#[test]
fn a_journaled_venue_writes_the_bytes_its_word_wrote() {
    let mut drift = Vec::new();
    for (label, record) in venue_pin_samples() {
        let (frame, payload) = write(&record, &mut SegmentDictionary::default());
        let named = named(&record);
        let now = (hex(&frame), hex(&payload), hex(&named));
        let pinned = (now.0.as_str(), now.1.as_str(), now.2.as_str());
        if !VENUE_PINS.iter().any(|(l, f, p, n)| *l == label && (*f, *p, *n) == pinned) {
            drift.push(format!("    (\"{label}\", \"{}\", \"{}\", \"{}\"),", now.0, now.1, now.2));
        }
        round_trip(&record);
    }
    assert!(
        drift.is_empty(),
        "a journaled venue's bytes moved; they are now:\n{}",
        drift.join("\n")
    );
}

/// The NAMED payloads (34..=38) a build before journal format 50 wrote for two pinned samples, `MOUNT_PINS`'
/// `execution report` (its `fee_correction`) and `VENUE_PINS`' `snapshot engine` (its account's `fees_paid`,
/// `fees_by_asset` and `fee_adjusted`), as their rows were pinned then.
const NAMED_BEFORE_FORMAT_50: [(&str, &str); 2] = [
    (
        "execution report",
        "81af457865637574696f6e5265706f727483a873657175656e636503a66e6f775f6d7301a67265706f72748cb26361757365645f62795f73657175656e636507a561745f6d7302a96f776e657273686970a44f757273a576656e7565a56279626974a673796d626f6ca6455552555344af6f726465725f636c69656e745f6964b5453030303030306b33783971326d37643170344f4cae76656e75655f6f726465725f6964a8ceb22d6c6162656ca86d6f756e745f6964a8736d2d6274632d31ad73747261746567795f636f6465a430303033a56f7264657288a47369646507a3717479cb4059000000000000aa6f726465725f74797065aa73746f705f6c696d6974a6737461747573a95375626d6974746564a57072696365cb3ff8000000000000ad747269676765725f7072696365cb4002000000000000aa66696c6c65645f717479cb4059000000000000b2617665726167655f66696c6c5f7072696365cb3ff8000000000000ae6665655f636f7272656374696f6e84b1636f7272656374735f74726164655f6964a5616c706861aa636f6d6d697373696f6ecb8000000000000000b0636f6d6d697373696f6e5f6173736574a475736474a57072696365cb3ff8000000000000ac63616e63656c5f6361757365ab76656e75655f776f726473",
    ),
    (
        "snapshot engine",
        "81a8536e617073686f748ca873657175656e636529a66e6f775f6d73cf0000019adc5be000a7656e67696e657391de001ca576656e7565a36f6b78a673796d626f6ca6455552555344ab71756f74655f6173736574a475736474b47265647563655f6f6e6c795f6f6e5f636c6f7365c3ad65787472615f73796d626f6c7390ad74726164696e675f7374617465a85265647563696e67a66c696d697473de0013a97469636b5f73697a65cb8000000000000000a86c6f745f73697a65cb4059000000000000ac6d696e5f6e6f74696f6e616ccb8000000000000000a76d696e5f717479c0b66d61785f6e6f74696f6e616c5f7065725f6f72646572cb3ff8000000000000b26d61785f746f74616c5f6578706f73757265cb4002000000000000b16d61785f73697a696e675f657175697479cb8000000000000000b56d61785f6f72646572735f7065725f77696e646f7707a977696e646f775f6d7302ac6d61785f6c65766572616765cb4002000000000000bb626c6f636b5f7265647563655f6f6e6c795f6f76657273686f6f74c3ba696e697469616c5f6d617267696e5f726571756972656d656e74cb8000000000000000b8696e697469616c5f6d617267696e5f62795f73796d626f6c81a5616c706861cb8000000000000000d92272657175697265645f667265655f627579696e675f706f7765725f70657263656e74cb4002000000000000b06d61785f736c6970706167655f627073cb3ff8000000000000b0726571756972655f66696c6c61626c65c3ac70726963655f636f6c6c617282a770657263656e74cb4059000000000000a96162735f666c6f6f72cb3ff8000000000000ae677269645f62795f73796d626f6c81a645555255534484a97469636b5f73697a65cb4002000000000000a86c6f745f73697a65cb3ff8000000000000a76d696e5f717479cb4059000000000000a96f6e5f64656d616e64c3b764656e795f756e61646d69747465645f73796d626f6c73c3b0676174655f6f726465725f74696d65739204fda872656769737472799192b07765737456646561646265656631323389a772657175657374de001faf6f726465725f636c69656e745f6964b5453030303030306b33783971326d37643170344f4ca576656e7565a56279626974a673796d626f6ca6455552555344a47369646504a3717479cb4002000000000000aa6f726465725f74797065ae747261696c696e675f6c696d6974a57072696365c0ad747269676765725f7072696365cb4059000000000000ab7265647563655f6f6e6c79c3ad74696d655f696e5f666f726365a841545f434c4f5345aa6774645f657870697279c0a974696d657374616d7004af706172656e745f6f726465725f6964c0b06c696e6b65645f6f726465725f69647391b077657374566465616462656566313233ad6f726465725f6c6973745f6964a5616c706861b0636f6e74696e67656e63795f74797065a34f554fa6776569676874cb8000000000000000a473746f70c0a5747261696ccb3ff8000000000000a765787472656d65c0a86f6e5f636c6f7365c3ab6d617267696e5f6d6f6465a543726f7373a76163636f756e74a744454641554c54aa646174615f64656c617981a744656c6179656481a66c61675f6d73c0b0646973706c61795f7175616e74697479cb8000000000000000a772656c6561736581a2617407ac6c696d69745f6f6666736574cb4002000000000000a370656782a6616e63686f72a77072696d617279a66f6666736574cb8000000000000000aa6174747269627574657382ad73776565705f746f5f66696c6cc3b464697363726574696f6e6172795f616d6f756e74cb4002000000000000ad747261696c5f70657263656e74cb3ff8000000000000a661646a75737482a26174cb4002000000000000a2746f81a8747261696c696e6782a473746f70cb3ff8000000000000ad747261696c5f70657263656e74cb4059000000000000a6737461747573a84163636570746564ae76656e75655f6f726465725f6964a5616c706861aa66696c6c65645f717479cb4059000000000000b2617665726167655f66696c6c5f7072696365cb3ff8000000000000aa637265617465645f6d73c0af64656665727265645f6576656e74739184a474797065ad4f7264657252656a6563746564af6f726465725f636c69656e745f6964ab6465616462656566303137a974696d657374616d7002a56361757365b5706f73745f6f6e6c795f776f756c645f63726f7373a87265706c61636573b077657374566465616462656566313233b06c69666574696d655f756e6b6e6f776ec3a76163636f756e74de0010a576656e7565a36f6b78a46d756c749192a8ceb22d6c6162656ccb4002000000000000a7696e76657273659192a6455552555344cb4002000000000000b561646d69747465645f6d617267696e5f6d6f6465739192a6455552555344a543726f7373ac6d756c745f64656661756c74cb3ff8000000000000ac62616c616e63655f6d6f6465ad617574686f7269746174697665a9706f736974696f6e73919293a373696dd9323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138a44c4f4e4782a473697a65cb4059000000000000ad617665726167655f7072696365cb3ff8000000000000ac7265616c697a65645f706e6ccb4059000000000000ab636c6f7365645f706e6c7391cb8000000000000000a762616c616e6365cb4002000000000000b162616c616e6365735f62795f617373657490a56d61726b73919292a56279626974a8ceb22d6c6162656ccb3ff8000000000000ac66756e64696e675f70616964cb8000000000000000a9666565735f70616964cb4002000000000000ad666565735f62795f61737365749292a455534443cb800000000000000092a3425443cb4059000000000000ac6665655f61646a75737465649294b370617065722d64656164626565663031372d32cb4002000000000000a0cb3ff800000000000094a676656e756534cb3ff8000000000000a0cb4002000000000000ae7365656e5f74726164655f69647391a5616c706861b266736d5f6f6e6c795f74726164655f69647391a8ceb22d6c6162656cb47365656e5f6c69717569646174696f6e5f69647391a676656e756534b864726f707065645f7465726d696e616c5f6f6e5f6c69766503ab6571756974795f73656564cb3ff8000000000000b5636f6c6c6563745f6170706c6965645f66696c6c73c3a66e6f775f6d7302a87374616e645f696ec3a9726f7574655f6b6579a475736572b46163636f756e745f63757272656e63795f736574c3a474696572a46c697665ae66756e64696e675f636c6f636b739185a673796d626f6ca5616c706861ae6e6578745f74696d657374616d7007a472617465cb3ff8000000000000a57072696365cb4002000000000000b1736574746c65645f74696d657374616d7001b36e61746976655f74696d655f72656c65617365c3af62726f6b65725f636f64655f6c656e03af7365656e5f74726164655f646179739107b366736d5f6f6e6c795f74726164655f64617973920403b066696c6c5f77696e646f775f6461797307b5656e6465645f6f72646572735f6c6566745f6f757404b76f726465725f636c69656e745f69645f73657373696f6ea86465616462656566b86f726465725f636c69656e745f69645f73657175656e636509ac61726d5f73657175656e636500b46f726465725f656d756c6174696f6e5f61726d7390ad636f6e74696e67656e6369657390b16d6f756e745f6174747269627574696f6e90af676174657761795f637572736f727390ad636c6f7365645f7472616465739182a86d6f756e745f6964a16da96261725f636c6f636b84a974696d657374616d70cd09e2a5696e64657801a66261725f6d7300b16c6173745f6261725f77696474685f6d73cd0942a46861736807",
    ),
];

/// An xEMM maker's params a build before format 50 journaled (a `StrategyParams` blob in a typed row, or a named
/// payload's map, its commission keyed `total_fee`) read back as today's params, the commission kept; today's blob
/// reads as it always did.
#[test]
fn an_xemm_params_blob_from_before_format_50_keeps_its_commission() {
    let params = vike_model::StrategyParams::Xemm(vike_model::XemmParams {
        total_commission: 0.0007,
        ..Default::default()
    });
    let mut packed = Vec::new();
    let mut s = rmp_serde::Serializer::new(&mut packed).with_struct_map().with_human_readable();
    serde::Serialize::serialize(&params, &mut s).expect("the params encode");
    let (before, now) = (b"\xa9total_fee".as_slice(), b"\xb0total_commission".as_slice());
    let at = packed.windows(now.len()).position(|w| w == now).expect("today's key is written");
    let old = [&packed[..at], before, &packed[at + now.len()..]].concat();
    assert_eq!(super::fields::strategy_params_of(&old).expect("the old blob reads"), params);
    assert_eq!(super::fields::strategy_params_of(&packed).expect("today's blob reads"), params);

    // The same params in a named payload (31..=38): read under today's key too.
    let g = &mut Gen::fixed();
    let update = JournalRecord::Command {
        sequence: 3,
        now_ms: 1_000,
        message: Ingest::Command(Command::UpdateParams(Box::new(ParamsUpdate {
            venue: g.event_venue(),
            symbol: g.symbol(),
            interval: BarInterval::from_word("1m").expect("an interval word"),
            mount_id: None,
            params,
        }))),
    };
    let now_named = named(&update);
    let at = now_named.windows(now.len()).position(|w| w == now).expect("today's key is written");
    let before_named = [&now_named[..at], before, &now_named[at + now.len()..]].concat();
    let back = crate::frame::decode(&before_named, &table()).expect("the old named payload reads");
    assert_eq!(named(&back), now_named, "the update this build writes");
}

/// **A named payload from before journal format 50 reads its trade's charge in this build's words** (`crate::frame`'s
/// `decode`): each renamed key, and a commission correction's event tag (`FeeAdjustmentEvent`), read back as the
/// record this build writes. Read as written, the keys would be dropped as unknown and the tag refused.
#[test]
fn a_named_payload_from_before_format_50_reads_its_charge_in_this_builds_words() {
    let mut read = 0;
    for (label, record) in mount_pin_samples().into_iter().chain(venue_pin_samples()) {
        let Some((_, before)) = NAMED_BEFORE_FORMAT_50.iter().find(|(l, _)| *l == label) else {
            continue;
        };
        let before = unhex(before);
        assert_ne!(before, named(&record), "{label}: format 50 renamed its keys");
        let back = crate::frame::decode(&before, &table()).expect(label);
        assert_eq!(named(&back), named(&record), "{label}: the record this build writes");
        read += 1;
    }
    assert_eq!(read, NAMED_BEFORE_FORMAT_50.len(), "every old payload has its sample");

    let message = Ingest::Event(event_of(&mut Gen::fixed(), 20));
    assert!(matches!(message, Ingest::Event(Event::CommissionCorrection(_))), "{message:?}");
    let correction = JournalRecord::Command { sequence: 3, now_ms: 1_000, message };
    let now = named(&correction);
    let (tag_now, tag_before) =
        (&b"\xb9CommissionCorrectionEvent"[..], &b"\xb2FeeAdjustmentEvent"[..]);
    let at = now
        .windows(tag_now.len())
        .position(|w| w == tag_now)
        .expect("the event's tag, a msgpack fixstr");
    let before = [&now[..at], tag_before, &now[at + tag_now.len()..]].concat();
    let back =
        crate::frame::decode(&before, &table()).expect("the tag a build before format 50 wrote");
    assert_eq!(named(&back), now, "the correction this build writes");
}

/// Every journaled MOUNT ID, each one stated (a mount the golden draw leaves `""` writes no word): `(label, dictionary
/// frame, typed payload, named payload)`. Pinned while the fields were `String`, and unchanged since they are
/// `vike_model::MountId`: a mount id writes its name, a `Mount` word in the row (format 39) and the text in the named
/// payload (34..=38), whichever type holds it.
///
/// Two rows decision 0319 widened moved by their `n` byte alone (`execution report`, `denied repeat`: one more trailing
/// position, the `error`, absent here), as `GOLDEN` and `VENUE_PINS` did. `snapshot mounts` moved with its sample when
/// an arm's venue became `Venue`, as `GOLDEN`'s `record 5` did: its arm's `nosuchvenue` draw is `user` now. The same two
/// moved again with format 42, as `GOLDEN`'s `record 15` and `record 18` did: no words, and the draws after them moved.
/// `snapshot mounts` moved with format 44, as `GOLDEN`'s `record 1` did: its emulated rows' `n` byte. It moved with
/// format 48 by its count byte alone (`takes`, absent here), as `record 1`'s count did then, and with #4668's
/// `modifies` by it again (position 19, absent here). `execution report` and `snapshot mounts` moved their NAMED
/// payloads alone with format 50 (`commission_correction`, a mount attribution's `commissions_paid`).
const MOUNT_PINS: &[(&str, &str, &str, &str)] = &[
    // MOUNT-PIN-TABLE
    (
        "strategy submit",
        "c1ff04040108736d2d6274632d31050207453030303030300503024f4c0304024232",
        "c1020302130307010201020cd8d1d1c9fdb6d0dd24030804",
        "81ae53747261746567795375626d697485a873657175656e636503a66e6f775f6d7301a86d6f756e745f6964a8736d2d6274632d31a6696e74656e7481a643616e63656cb5453030303030306b33783971326d37643170344f4ca9726f7574655f6b6579ac64756b6173636f7079234232",
    ),
    (
        "margin call",
        "c1ff0405010d77657374566465616462656566010208ceb22d6c6162656c040308736d2d6274632d31030403414c54",
        "c1080302ad010307a601217fbf57ff010101007b00fe01020e0000000000000080030000000000000080030e040205616c706861010208ceb22d6c6162656c0100000000000000800000000000005940000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f030404",
        "81b34d617267696e43616c6c4c697175696461746585a873657175656e636503a66e6f775f6d7301a772657175657374de001faf6f726465725f636c69656e745f6964b077657374566465616462656566313233a576656e7565a475736572a673796d626f6ca8ceb22d6c6162656ca47369646507a3717479cb8000000000000000aa6f726465725f74797065aa73746f705f6c696d6974a57072696365cb8000000000000000ad747269676765725f7072696365c0ab7265647563655f6f6e6c79c3ad74696d655f696e5f666f726365a3475444aa6774645f65787069727907a974696d657374616d7002af706172656e745f6f726465725f6964a5616c706861b06c696e6b65645f6f726465725f69647391a8ceb22d6c6162656cad6f726465725f6c6973745f6964c0b0636f6e74696e67656e63795f74797065a34f434fa6776569676874cb8000000000000000a473746f70cb4059000000000000a5747261696ccb8000000000000000a765787472656d65c0a86f6e5f636c6f7365c3ab6d617267696e5f6d6f6465a543726f7373a76163636f756e74a744454641554c54aa646174615f64656c617981a744656c6179656481a66c61675f6d73c0b0646973706c61795f7175616e74697479cb4002000000000000a772656c6561736581a2617407ac6c696d69745f6f6666736574cb4059000000000000a370656782a6616e63686f72a77072696d617279a66f6666736574cb4002000000000000aa6174747269627574657382ad73776565705f746f5f66696c6cc3b464697363726574696f6e6172795f616d6f756e74cb4059000000000000ad747261696c5f70657263656e74cb8000000000000000a661646a75737482a26174cb4059000000000000a2746f81a8747261696c696e6782a473746f70cb8000000000000000ad747261696c5f70657263656e74cb3ff8000000000000a86d6f756e745f6964a8736d2d6274632d31a9726f7574655f6b6579ab6465726962697423414c54",
    ),
    (
        "schedule fire",
        "c1ff01040108736d2d6274632d31",
        "c10a03020902030105616c706861",
        "81ac5363686564756c654669726584a873657175656e636503a66e6f775f6d7301a86d6f756e745f6964a8736d2d6274632d31a3746167a5616c706861",
    ),
    (
        "strategy file",
        "c1ff01040108736d2d6274632d31",
        "c10d03020f0203010b030201074e4f542d484558",
        "81b3537472617465677946696c654d6f756e74656484a873657175656e636503a66e6f775f6d7301a86d6f756e745f6964a8736d2d6274632d31ad73747261746567795f66696c6582a470617468a0a6736861323536a74e4f542d484558",
    ),
    (
        "forecast",
        "c1ff02040108736d2d6274632d310102323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138",
        "c10e03021c040f01ff0102150307000000000000e83fc0a907000000000000e03f",
        "81a8466f72656361737486a873657175656e636503a66e6f775f6d7301a86d6f756e745f6964a8736d2d6274632d31a576656e7565a373696da673796d626f6cd9323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138a8666f72656361737483a576616c7565cb3fe8000000000000aa686f72697a6f6e5f6d73cdea60aa636f6e666964656e6365cb3fe0000000000000",
    ),
    (
        "execution report",
        "c1ff05010106455552555344050207453030303030300503024f4c040408736d2d6274632d3102050475736474",
        "c10f03027001016d10f797070400020101020cd8d1d1c9fdb6d0dd240308ceb22d6c6162656c04303030332d08ff0e00000000000059400301000000000000f83f00000000000002400000000000005940000000000000f83f1a040f0105616c706861000000000000008005000000000000f83f18",
        "81af457865637574696f6e5265706f727483a873657175656e636503a66e6f775f6d7301a67265706f72748cb26361757365645f62795f73657175656e636507a561745f6d7302a96f776e657273686970a44f757273a576656e7565a56279626974a673796d626f6ca6455552555344af6f726465725f636c69656e745f6964b5453030303030306b33783971326d37643170344f4cae76656e75655f6f726465725f6964a8ceb22d6c6162656ca86d6f756e745f6964a8736d2d6274632d31ad73747261746567795f636f6465a430303033a56f7264657288a47369646507a3717479cb4059000000000000aa6f726465725f74797065aa73746f705f6c696d6974a6737461747573a95375626d6974746564a57072696365cb3ff8000000000000ad747269676765725f7072696365cb4002000000000000aa66696c6c65645f717479cb4059000000000000b2617665726167655f66696c6c5f7072696365cb3ff8000000000000b5636f6d6d697373696f6e5f636f7272656374696f6e84b1636f7272656374735f74726164655f6964a5616c706861aa636f6d6d697373696f6ecb8000000000000000b0636f6d6d697373696f6e5f6173736574a475736474a57072696365cb3ff8000000000000ac63616e63656c5f6361757365ab76656e75655f776f726473",
    ),
    (
        "denied repeat",
        "c1ff03040108736d2d6274632d31010232307861316232633364346535663630373138323933613462356336643765386639306131623263336434653566363037313805030d576b33783971326d3764317034",
        "c11203021101010e0dcf0f01ff010202070408030107",
        "81ac44656e69656452657065617483a873657175656e636503a66e6f775f6d7301a67265706561748aa86d6f756e745f6964a8736d2d6274632d31a576656e7565a373696da673796d626f6cd9323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138a47369646501a5636f756e7407a866697273745f6d7302a76c6173745f6d7304b76f726465725f636c69656e745f69645f73657373696f6ead576b33783971326d3764317034ad72657365727665645f66726f6d01ab72657365727665645f746f07",
    ),
    (
        "emulated step",
        "c1ff01040108736d2d6274632d31",
        "c100298080dfc5db6611010104020c03070205616c706861010100",
        "81a7436f6d6d616e6483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a76d65737361676581a7436f6d6d616e6481a8456d756c6174656483a6706172656e74a5616c706861a86d6f756e745f6964a8736d2d6274632d31a47665726281a3456e64a646696c6c6564",
    ),
    (
        "rebalance step",
        "c1ff01040108736d2d6274632d31",
        "c100298080dfc5db660f010104030a04070102726202020100",
        "81a7436f6d6d616e6483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a76d65737361676581a7436f6d6d616e6481a9526562616c616e636583a86d6f756e745f6964a8736d2d6274632d31a3746167a27262a47665726281a3456e64c0",
    ),
    (
        "update params",
        "c1ff0301010742544355534454050202316d0403076d616b65722d61",
        "c100298080dfc5db66150101040410051f010102030981a6506172616d7380",
        "81a7436f6d6d616e6483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a76d65737361676581a7436f6d6d616e6481ac557064617465506172616d7385a576656e7565a762696e616e6365a673796d626f6ca742544355534454a8696e74657276616ca2316da86d6f756e745f6964a76d616b65722d61a6706172616d7381a6506172616d7380",
    ),
    (
        "snapshot mounts",
        "",
        "c101298080dfc5db6606050108646561646265656605020d77657374566465616462656566010308ceb22d6c6162656c040408736d2d6274632d3104050a7472656e642e727323320106323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138f102145eac01010900017d040b0102007b00740bbf03fe01030e000000000000008000000000000059400000000000000080005309b5010400000000000059400000000000000240000000000000f83f00000000000059402e040f0000000000000240000000000000f83f0000000000000080011202030000000000005940000000000000f83f04010c0d030005000000000000f83f01b6010c0700010004ae0121bfdaeff601020b6465616462656566303137ff010602000000000000f83f04000000000000008004020205616c7068610102007b0000000000000000594000000000000000800000000000005940000000000000008001040303030e000100000000000000f83f00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f010b05110407040bc4270184250101010011000401060603040272620700000000000000",
        "81a8536e617073686f748fa873657175656e636529a66e6f775f6d73cf0000019adc5be000a7656e67696e657390b76f726465725f636c69656e745f69645f73657373696f6ea86465616462656566b86f726465725f636c69656e745f69645f73657175656e636509ac61726d5f73657175656e636500b46f726465725f656d756c6174696f6e5f61726d739183a661726d5f6964b077657374566465616462656566313233a57465726d738aa576656e7565a475736572a673796d626f6ca8ceb22d6c6162656ca47369646507a3717479cb8000000000000000a57072696365cb4059000000000000a5747261696ccb8000000000000000a765787472656d65c0aa747269676765725f6279a44c617374ab7265647563655f6f6e6c79c3aa6b696e645f7465726d7386a46b696e64ab74616b655f70726f666974a5747261696ccb4059000000000000a56c696d6974cb4002000000000000ac6c696d69745f6f6666736574cb3ff8000000000000ad747261696c5f70657263656e74cb4059000000000000a661646a75737484a57072696365cb4002000000000000a56c696d6974cb3ff8000000000000a26174cb8000000000000000a2746f81aa73746f705f6c696d697482a473746f70cb4059000000000000a56c696d6974cb3ff8000000000000a86d6f756e745f6964a8736d2d6274632d31ad636f6e74696e67656e6369657390b16d6f756e745f6174747269627574696f6e9185a86d6f756e745f6964aa7472656e642e72732332a473697a65cb3ff8000000000000ad617665726167655f7072696365cb0000000000000000ac7265616c697a65645f706e6ccb0000000000000000b0636f6d6d697373696f6e735f70616964cb0000000000000000af676174657761795f637572736f727390a8656d756c617465649188a9726f7574655f6b6579a762696e616e6365a86d6f756e745f6964a8736d2d6274632d31a772657175657374de001faf6f726465725f636c69656e745f6964ab6465616462656566303137a576656e7565a373696da673796d626f6cd9323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138a47369646501a3717479cb3ff8000000000000aa6f726465725f74797065ab74616b655f70726f666974a57072696365c0ad747269676765725f7072696365cb8000000000000000ab7265647563655f6f6e6c79c2ad74696d655f696e5f666f726365a3444159aa6774645f657870697279c0a974696d657374616d7001af706172656e745f6f726465725f6964a5616c706861b06c696e6b65645f6f726465725f69647390ad6f726465725f6c6973745f6964b077657374566465616462656566313233b0636f6e74696e67656e63795f74797065a34f544fa6776569676874cb4059000000000000a473746f70cb8000000000000000a5747261696ccb4059000000000000a765787472656d65cb8000000000000000a86f6e5f636c6f7365c2aa636f6d626f5f6c6567739182a673796d626f6ca8ceb22d6c6162656ca5726174696f07ab6d617267696e5f6d6f6465a443617368aa747269676765725f6279a44d61726baa646174615f64656c6179a85265616c54696d65b0646973706c61795f7175616e74697479cb3ff8000000000000ac6c696d69745f6f6666736574cb4059000000000000a370656782a6616e63686f72a77072696d617279a66f6666736574cb4002000000000000aa6174747269627574657382ad73776565705f746f5f66696c6cc3b464697363726574696f6e6172795f616d6f756e74cb4059000000000000ad747261696c5f70657263656e74cb8000000000000000a661646a75737482a26174cb4059000000000000a2746f81a8747261696c696e6782a473746f70cb8000000000000000ad747261696c5f70657263656e74cb3ff8000000000000a666696c6c6564cb0000000000000000ad617665726167655f7072696365cb0000000000000000a96368696c645f717479cb0000000000000000ac6368696c645f66696c6c6564cb0000000000000000a36c6177c0ad636c6f7365645f7472616465739182a86d6f756e745f6964a8736d2d6274632d31a96261725f636c6f636b84a974696d657374616d70cd09e2a5696e64657801a66261725f6d7300b16c6173745f6261725f77696474685f6d73cd0942b66f726465725f636c69656e745f69645f6d6f756e74739192aa64656164626565663137a8736d2d6274632d31aa726562616c616e6365739183a86d6f756e745f6964a8736d2d6274632d31a3746167a27262a36c6177c0a46861736807",
    ),
];

fn mount_pin_samples() -> Vec<(&'static str, JournalRecord)> {
    let mount = "sm-btc-1";
    let mut samples = Vec::new();
    for (label, code) in [
        ("strategy submit", 2),
        ("margin call", 8),
        ("schedule fire", 10),
        ("strategy file", 13),
        ("forecast", 14),
        ("execution report", 15),
        ("denied repeat", 18),
    ] {
        let mut record = record_of(&mut Gen::fixed(), code);
        match &mut record {
            JournalRecord::StrategySubmit { mount_id, .. }
            | JournalRecord::ScheduleFire { mount_id, .. }
            | JournalRecord::StrategyFileMounted { mount_id, .. }
            | JournalRecord::Forecast { mount_id, .. } => *mount_id = mount.into(),
            JournalRecord::MarginCallLiquidate { mount_id, .. } => *mount_id = Some(mount.into()),
            JournalRecord::ExecutionReport { report, .. } => report.mount_id = Some(mount.into()),
            JournalRecord::DeniedRepeat { repeat, .. } => repeat.mount_id = mount.into(),
            other => panic!("record {code} names no mount: {other:?}"),
        }
        samples.push((label, record));
    }
    let command = |command| JournalRecord::Command {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        message: Ingest::Command(command),
    };
    let mut g = Gen::fixed();
    samples.push((
        "emulated step",
        command(Command::Emulated(Box::new(EmulatedStep {
            parent: g.key(),
            mount_id: Some(mount.into()),
            verb: EmulatedVerb::End(EmulatedEnd::Filled),
        }))),
    ));
    samples.push((
        "rebalance step",
        command(Command::Rebalance(Box::new(RebalanceStep {
            mount_id: mount.into(),
            label: "rb".into(),
            verb: RebalanceVerb::End(RebalanceEnd::Filled),
            id: None,
        }))),
    ));
    // an operator's text, unsanitized, as the control door hands it on
    samples.push((
        "update params",
        command(Command::UpdateParams(Box::new(ParamsUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            interval: BarInterval::from_word("1m").expect("an interval word"),
            mount_id: Some("maker-a".into()),
            params: vike_model::StrategyParams::Params(Default::default()),
        }))),
    ));
    let mut snapshot = count_clock_snapshot();
    if let JournalRecord::Snapshot {
        order_emulation_arms,
        mount_attribution,
        emulated,
        closed_trades,
        order_client_id_mounts,
        rebalances,
        ..
    } = &mut snapshot
    {
        closed_trades[0].mount_id = mount.into();
        *order_emulation_arms = vec![JournalSnapshotOrderEmulationArm {
            arm_id: g.key(),
            terms: emulation_record(&mut g),
            route_key: None,
            mount_id: Some(mount.into()),
        }];
        *mount_attribution = vec![JournalSnapshotMountAttribution {
            mount_id: "trend.rs#2".into(),
            size: 1.5,
            ..Default::default()
        }];
        *emulated = vec![JournalSnapshotOrderEmulation {
            route_key: AccountRef::sole_account_of(Venue::Binance),
            mount_id: Some(mount.into()),
            request: request(&mut g),
            child: None,
            child_id: None,
            children: Vec::new(),
            filled: 0.0,
            average_price: 0.0,
            child_qty: 0.0,
            child_filled: 0.0,
            law: serde_json::Value::Null,
        }];
        *order_client_id_mounts = vec![(OrderClientId::new("deadbeef17"), mount.into())];
        *rebalances = vec![JournalSnapshotRebalance {
            mount_id: mount.into(),
            label: "rb".into(),
            id: None,
            law: serde_json::Value::Null,
            children: Vec::new(),
        }];
    }
    samples.push(("snapshot mounts", snapshot));
    samples
}

#[test]
fn a_journaled_mount_id_writes_the_bytes_its_text_wrote() {
    let mut drift = Vec::new();
    for (label, record) in mount_pin_samples() {
        let (frame, payload) = write(&record, &mut SegmentDictionary::default());
        let now = (hex(&frame), hex(&payload), hex(&named(&record)));
        let pinned = (now.0.as_str(), now.1.as_str(), now.2.as_str());
        if !MOUNT_PINS.iter().any(|(l, f, p, n)| *l == label && (*f, *p, *n) == pinned) {
            drift.push(format!("    (\"{label}\", \"{}\", \"{}\", \"{}\"),", now.0, now.1, now.2));
        }
        round_trip(&record);
    }
    assert!(
        drift.is_empty(),
        "a journaled mount id's bytes moved; they are now:\n{}",
        drift.join("\n")
    );
}

/// This crate's own records' VENUE, SYMBOL and ARM ID fields, each a roster venue, a symbol and an arm id of ours:
/// `(label, dictionary frame, typed payload, named payload)`. Pinned while the fields were text, and unchanged since
/// they are typed (`vike_model::Venue`, `vike_marketdata::Symbol`, `vike_model::OrderClientId`): a roster venue writes
/// its code, a symbol its `Symbol` word and an arm id its parts in the row (format 39), and each its text in the named
/// payload (34..=38), whichever type holds it. `snapshot arms and legs` moved with format 48 by its count byte alone
/// (`takes`, absent here), as `GOLDEN`'s `record 1`'s count did then, and with #4668's `modifies` by it again
/// (position 19, absent here). It moved its NAMED payload alone with format 50 (a mount attribution's
/// `commissions_paid`).
const TYPED_FIELD_PINS: &[(&str, &str, &str, &str)] = &[
    // TYPED-FIELD-PIN-TABLE
    (
        "emulation armed",
        "c1ff02050109646561646265656661010209425443555344542e50",
        "c105298080dfc5db661e02030101000700160b1f00010202000000000000e03f00000000004ced40",
        "81b34f72646572456d756c6174696f6e41726d656484a873657175656e636529a66e6f775f6d73cf0000019adc5be000a661726d5f6964aa64656164626565666137a87265736f6c76656487a576656e7565a762696e616e6365a673796d626f6ca9425443555344542e50a47369646501a3717479cb3fe0000000000000a57072696365cb40ed4c0000000000a5747261696cc0a765787472656d65c0",
    ),
    (
        "emulation fire",
        "c1ff03050109646561646265656661010208ceb22d6c6162656c05030d77657374566465616462656566",
        "c106298080dfc5db66c0010407010100070000000000f04bed40af0121ffdaeff6010205616c7068610202050000000000005940020000000000005940000000000000008004020205616c7068610103007b0000000000000000594000000000000000800000000000005940000000000000008001040303020e000100000000000000f83f00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f",
        "81b24f72646572456d756c6174696f6e4669726586a873657175656e636529a66e6f775f6d73cf0000019adc5be000a661726d5f6964aa64656164626565666137ad747269676765725f7072696365cb40ed4bf000000000a772657175657374de001faf6f726465725f636c69656e745f6964a5616c706861a576656e7565a56279626974a673796d626f6ca8ceb22d6c6162656ca473696465fda3717479cb4059000000000000aa6f726465725f74797065a473746f70a57072696365cb4059000000000000ad747269676765725f7072696365cb8000000000000000ab7265647563655f6f6e6c79c2ad74696d655f696e5f666f726365a3444159aa6774645f657870697279c0a974696d657374616d7001af706172656e745f6f726465725f6964a5616c706861b06c696e6b65645f6f726465725f69647390ad6f726465725f6c6973745f6964b077657374566465616462656566313233b0636f6e74696e67656e63795f74797065a34f544fa6776569676874cb4059000000000000a473746f70cb8000000000000000a5747261696ccb4059000000000000a765787472656d65cb8000000000000000a86f6e5f636c6f7365c2aa636f6d626f5f6c6567739182a673796d626f6ca8ceb22d6c6162656ca5726174696f07ab6d617267696e5f6d6f6465a443617368aa747269676765725f6279a44d61726baa646174615f64656c6179a85265616c54696d65b0646973706c61795f7175616e74697479cb3ff8000000000000ac6c696d69745f6f6666736574cb4059000000000000a370656782a6616e63686f72a77072696d617279a66f6666736574cb4002000000000000aa6174747269627574657382ad73776565705f746f5f66696c6cc3b464697363726574696f6e6172795f616d6f756e74cb4059000000000000ad747261696c5f70657263656e74cb8000000000000000a661646a75737482a26174cb4059000000000000a2746f81a8747261696c696e6782a473746f70cb8000000000000000ad747261696c5f70657263656e74cb3ff8000000000000a9726f7574655f6b6579c0",
    ),
    (
        "emulation disarmed",
        "c1ff01050109646561646265656661",
        "c107298080dfc5db660701010101000700",
        "81b64f72646572456d756c6174696f6e44697361726d656483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a661726d5f6964aa64656164626565666137",
    ),
    (
        "portfolio",
        "",
        "c104298080dfc5db663d01013a03038080dfc5db66021b040f010000000000408f400000000000208c400000000000002940140407ff0100000000000024400000000000002440",
        "81b1506f7274666f6c696f536e617073686f7483a873657175656e636529a66e6f775f6d73cf0000019adc5be000a673616d706c6583a974696d657374616d70cf0000019adc5be000a676656e7565739284a576656e7565a762696e616e6365a6657175697479cb408f400000000000a762616c616e6365cb408c200000000000ac7265616c697a65645f706e6ccb402900000000000084a576656e7565a373696da6657175697479cb4024000000000000a762616c616e6365cb4024000000000000ac7265616c697a65645f706e6ccb0000000000000000a9706f736974696f6e7390",
    ),
    (
        "forecast",
        "c1ff02040108736d2d6274632d3101020745544855534454",
        "c10e298080dfc5db661b040f010202150307000000000000e83fc0a907000000000000e03f",
        "81a8466f72656361737486a873657175656e636529a66e6f775f6d73cf0000019adc5be000a86d6f756e745f6964a8736d2d6274632d31a576656e7565a56279626974a673796d626f6ca745544855534454a8666f72656361737483a576616c7565cb3fe8000000000000aa686f72697a6f6e5f6d73cdea60aa636f6e666964656e6365cb3fe0000000000000",
    ),
    (
        "snapshot arms and legs",
        "",
        "c101298080dfc5db66060501086465616462656566050209646561646265656661010309425443555344542e50040408736d2d6274632d31010507455448555344540406016d5a145e0801010900011f040b0102000700160b1f00010302000000000000e03f00000000004ced4004020e0d030304000000000000f83f02050c0d0300040000000000000440010b05110607040bc4270184250700000000000000",
        "81a8536e617073686f748ca873657175656e636529a66e6f775f6d73cf0000019adc5be000a7656e67696e657390b76f726465725f636c69656e745f69645f73657373696f6ea86465616462656566b86f726465725f636c69656e745f69645f73657175656e636509ac61726d5f73657175656e636500b46f726465725f656d756c6174696f6e5f61726d739183a661726d5f6964aa64656164626565666137a57465726d7387a576656e7565a762696e616e6365a673796d626f6ca9425443555344542e50a47369646501a3717479cb3fe0000000000000a57072696365cb40ed4c0000000000a5747261696cc0a765787472656d65c0a86d6f756e745f6964a8736d2d6274632d31ad636f6e74696e67656e6369657390b16d6f756e745f6174747269627574696f6e9287a86d6f756e745f6964a8736d2d6274632d31a473697a65cb3ff8000000000000ad617665726167655f7072696365cb0000000000000000ac7265616c697a65645f706e6ccb0000000000000000b0636f6d6d697373696f6e735f70616964cb0000000000000000a576656e7565a56279626974a673796d626f6ca74554485553445485a86d6f756e745f6964a8736d2d6274632d31a473697a65cb4004000000000000ad617665726167655f7072696365cb0000000000000000ac7265616c697a65645f706e6ccb0000000000000000b0636f6d6d697373696f6e735f70616964cb0000000000000000af676174657761795f637572736f727390ad636c6f7365645f7472616465739182a86d6f756e745f6964a16da96261725f636c6f636b84a974696d657374616d70cd09e2a5696e64657801a66261725f6d7300b16c6173745f6261725f77696474685f6d73cd0942a46861736807",
    ),
];

fn typed_field_pin_samples() -> Vec<(&'static str, JournalRecord)> {
    let (sequence, now_ms) = (41, 1_764_633_600_000);
    let arm = "deadbeefa7";
    let terms = OrderEmulationRecord {
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        qty: 0.5,
        price: Some(60_000.0),
        trail: None,
        extreme: None,
        trigger_by: None,
        reduce_only: false,
        kind_terms: None,
        order_client_id: None,
    };
    let mut snapshot = count_clock_snapshot();
    if let JournalRecord::Snapshot { order_emulation_arms, mount_attribution, .. } = &mut snapshot {
        *order_emulation_arms = vec![JournalSnapshotOrderEmulationArm {
            arm_id: key(arm),
            terms: terms.clone(),
            route_key: None,
            mount_id: Some("sm-btc-1".into()),
        }];
        // a leg's row (its key) before the mount's own (none)
        *mount_attribution = vec![
            JournalSnapshotMountAttribution {
                mount_id: "sm-btc-1".into(),
                size: 1.5,
                venue: Some(Venue::Bybit),
                symbol: Some("ETHUSDT".into()),
                ..Default::default()
            },
            JournalSnapshotMountAttribution {
                mount_id: "sm-btc-1".into(),
                size: 2.5,
                ..Default::default()
            },
        ];
    }
    vec![
        (
            "emulation armed",
            JournalRecord::OrderEmulationArmed {
                sequence,
                now_ms,
                arm_id: key(arm),
                resolved: terms,
            },
        ),
        (
            "emulation fire",
            JournalRecord::OrderEmulationFire {
                sequence,
                now_ms,
                arm_id: key(arm),
                trigger_price: 59_999.5,
                request: request(&mut Gen::fixed()),
                route_key: None,
            },
        ),
        (
            "emulation disarmed",
            JournalRecord::OrderEmulationDisarmed { sequence, now_ms, arm_id: key(arm) },
        ),
        (
            "portfolio",
            JournalRecord::PortfolioSnapshot {
                sequence,
                now_ms,
                sample: PortfolioSample {
                    timestamp: now_ms,
                    venues: vec![
                        PortfolioSampleVenue {
                            venue: Venue::Binance,
                            equity: 1_000.0,
                            balance: 900.0,
                            realized_pnl: 12.5,
                        },
                        PortfolioSampleVenue {
                            venue: Venue::Sim,
                            equity: 10.0,
                            balance: 10.0,
                            realized_pnl: 0.0,
                        },
                    ],
                    positions: Vec::new(),
                },
            },
        ),
        (
            "forecast",
            JournalRecord::Forecast {
                sequence,
                now_ms,
                mount_id: "sm-btc-1".into(),
                venue: Venue::Bybit,
                symbol: "ETHUSDT".into(),
                forecast: vike_model::Forecast::new(0.75, 60_000, Some(0.5)).expect("a forecast"),
            },
        ),
        ("snapshot arms and legs", snapshot),
    ]
}

#[test]
fn a_typed_journal_field_writes_the_bytes_its_text_wrote() {
    let mut drift = Vec::new();
    for (label, record) in typed_field_pin_samples() {
        let (frame, payload) = write(&record, &mut SegmentDictionary::default());
        let now = (hex(&frame), hex(&payload), hex(&named(&record)));
        let pinned = (now.0.as_str(), now.1.as_str(), now.2.as_str());
        if !TYPED_FIELD_PINS.iter().any(|(l, f, p, n)| *l == label && (*f, *p, *n) == pinned) {
            drift.push(format!("    (\"{label}\", \"{}\", \"{}\", \"{}\"),", now.0, now.1, now.2));
        }
        round_trip(&record);
    }
    assert!(
        drift.is_empty(),
        "a typed journal field's bytes moved; they are now:\n{}",
        drift.join("\n")
    );
}

/// The row of each journaled owner of a venue order id (`vike_model::OrderVenueId`), stating one and, where it may,
/// none: `(owner, its row)`. Pinned while the field was text (a `CompactString`, in `ExecutionReport` a `String`), and
/// unchanged since it is typed: the id is `Txt`, its text verbatim.
const VENUE_ORDER_ID_ROWS: &[(&str, &str)] = &[
    ("OrderAccepted", "1b03070202633113323130303030303030303132333435363738390e"),
    ("OrderAccepted, no id", "070305020263310e"),
    (
        "OrderModified",
        "2b062f020263311332313030303030303030313233343536373839000000000000004000000000006059400e",
    ),
    ("OrderModified, no id", "17062d02026331000000000000004000000000006059400e"),
    (
        "OrderRecord",
        "480a1f011f217f0200000002026331010101000000000000004001000000000060594000041332313030303030303030313233343536373839000000000000e03f0000000000005940",
    ),
    (
        "OrderRecord, no id",
        "340a1b011f217f020000000202633101010100000000000000400100000000006059400004000000000000e03f0000000000005940",
    ),
    ("ExecutionReport", "2010f700290e010101020263311332313030303030303030313233343536373839"),
    ("ExecutionReport, no id", "0c107700290e01010102026331"),
    (
        "OrderStatusReport",
        "410fff0f010113323130303030303030303132333435363738390202633101010000000000000040000000000000e03f0000000000005940040e0000000000605940",
    ),
    (
        "FillReport",
        "3e0cff0f01010102743113323130303030303030303132333435363738390202633102000000000000e03f00000000004cdd409a9999999999b93f0201f601",
    ),
];

/// One owner's row, read back to the value that wrote it.
fn venue_order_id_row<X: JournalCodec + PartialEq + std::fmt::Debug>(
    label: &'static str,
    value: &X,
) -> String {
    let keys = table();
    let (mut bytes, mut dict) = (Vec::new(), SegmentDictionary::default());
    value
        .put_coded(&mut Enc { out: &mut bytes, dict: &mut dict, sessions: Some(&*keys) })
        .expect("encodes");
    let mut r = Dec { sessions: Some(&*keys), ..Dec::new(&bytes, &dict) };
    assert_eq!(&X::get_coded(&mut r).expect("reads"), value, "{label}");
    assert_eq!(r.at, bytes.len(), "{label}: the read ends where the row does");
    format!("    ({label:?}, {:?}),", hex(&bytes))
}

#[test]
fn a_typed_venue_order_id_writes_the_row_its_text_wrote() {
    let (id, order_client_id) = ("2100000000123456789", key("c1"));
    let accepted = |id: Option<&str>| OrderAccepted {
        order_client_id,
        venue_order_id: id.map(Into::into),
        timestamp: 7,
    };
    let modified = |id: Option<&str>| OrderModified {
        order_client_id,
        venue_order_id: id.map(Into::into),
        new_qty: Some(2.0),
        new_price: Some(101.5),
        new_trigger_price: None,
        timestamp: 7,
    };
    let status_report = |id: &str| OrderStatusReport {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        venue_order_id: id.into(),
        order_client_id: Some(order_client_id),
        side: -1,
        order_type: OrderType::Limit,
        qty: 2.0,
        filled_qty: 0.5,
        average_price: 100.0,
        status: OrderStatus::PartiallyFilled,
        timestamp: 7,
        price: Some(101.5),
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    // an empty venue id is no id: the record of a report that names none holds `None`
    let record = |id: &str| OrderRecord::from_status_report(&status_report(id)).expect("named");
    let execution = |id: Option<&str>| ExecutionReport {
        caused_by_sequence: 41,
        at_ms: 7,
        ownership: ExecutionOwnership::Foreign,
        account: None,
        venue: Some(Venue::Binance),
        symbol: "BTCUSDT".into(),
        order_client_id,
        venue_order_id: id.map(Into::into),
        mount_id: None,
        strategy_code: None,
        order: None,
        fill: None,
        commission_correction: None,
        error: None,
        cancel_cause: None,
    };
    let fill_report = FillReport {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        trade_id: "t1".into(),
        venue_order_id: id.into(),
        order_client_id: Some(order_client_id),
        side: 1,
        last_qty: 0.5,
        last_price: 30000.0,
        commission: 0.1,
        commission_asset: Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 123,
    };
    let now = [
        venue_order_id_row("OrderAccepted", &accepted(Some(id))),
        venue_order_id_row("OrderAccepted, no id", &accepted(None)),
        venue_order_id_row("OrderModified", &modified(Some(id))),
        venue_order_id_row("OrderModified, no id", &modified(None)),
        venue_order_id_row("OrderRecord", &record(id)),
        venue_order_id_row("OrderRecord, no id", &record("")),
        venue_order_id_row("ExecutionReport", &execution(Some(id))),
        venue_order_id_row("ExecutionReport, no id", &execution(None)),
        venue_order_id_row("OrderStatusReport", &status_report(id)),
        venue_order_id_row("FillReport", &fill_report),
    ];
    let pinned: Vec<String> = VENUE_ORDER_ID_ROWS
        .iter()
        .map(|(label, row)| format!("    ({label:?}, {row:?}),"))
        .collect();
    assert!(
        now[..] == pinned[..],
        "a journaled venue order id's bytes moved; they are now:\n{}",
        now.join("\n")
    );
}

/// The writer's handle caches answer what its word table answers: a mount found by its number and a symbol by its
/// text's address name the word's own id, the null symbol is id 0, and a truncate forgets them with their words, so
/// the next use defines the word again as the next id.
#[test]
fn a_handle_names_the_id_its_word_has() {
    let mut dict = SegmentDictionary::default();
    let (mount, symbol) = (MountId::new("sm-handle-1"), Symbol::new("HANDLEUSDT"));
    assert_eq!(dict.id_for(DictKind::Name, "kept"), 1);
    let (m, s) = (dict.id_for_mount(mount), dict.id_for_symbol(symbol));
    assert_eq!((m, s), (2, 3));
    assert_eq!((dict.id_for_mount(mount), dict.id_for_symbol(symbol)), (m, s), "by the handle");
    assert_eq!(
        (dict.id_for(DictKind::Mount, "sm-handle-1"), dict.id_for(DictKind::Symbol, "HANDLEUSDT")),
        (m, s),
        "by the word"
    );
    assert_eq!(dict.id_for_symbol(Symbol::default()), 0, "the null word");
    dict.truncate(1);
    assert_eq!((dict.id_for_symbol(symbol), dict.id_for_mount(mount)), (2, 3), "defined again");
    assert_eq!(dict.len(), 3);
}

/// An order key of ours written again from its session row's noted prefix (`SegmentDictionary::session_row`) writes
/// the bytes its text writes, every time and for every id of the table, ours and foreign.
#[test]
fn a_key_written_from_its_session_row_writes_its_texts_bytes() {
    let sessions = table();
    let keys = ORDER_IDS.map(key);
    assert!(keys.iter().any(OrderIdKey::is_ours), "premise: an id of ours");
    let (mut by_key, mut by_text) = (Vec::new(), Vec::new());
    let (mut key_dict, mut text_dict) =
        (SegmentDictionary::default(), SegmentDictionary::default());
    for k in keys.iter().chain(&keys) {
        let mut w = Enc { out: &mut by_key, dict: &mut key_dict, sessions: Some(&*sessions) };
        <O as Put<OrderIdKey>>::put(k, &mut w).expect("a key of the table");
        let mut w = Enc { out: &mut by_text, dict: &mut text_dict, sessions: None };
        <O as Put<str>>::put(sessions.render(*k).as_str(), &mut w).expect("its text");
    }
    assert_eq!(hex(&by_key), hex(&by_text));
    assert_eq!(key_dict.len(), text_dict.len(), "the same words");
}

/// The writer's value caches (`DictHandle`: an order key's suffix, an asset, a named account) write, over and over and
/// interleaved, exactly the bytes and the words their text path writes; a truncate forgets them with their words. A
/// reader reads every value back from the typed value it decoded where it defined the word (`SegmentDictionary::typed`).
#[test]
fn a_value_found_by_its_handle_writes_the_bytes_its_text_does() {
    let sessions = table();
    let keys = ORDER_IDS.map(key);
    let assets =
        ["USDT", "BTC", "FDUSD", "LONGWORDCOIN"].map(|a| Asset::from_word(a).expect("held"));
    let labels = ["ALT", "DEMO2"].map(|l| AccountLabel::parse(l).expect("a label"));
    let labels = [AccountLabel::Default, labels[0], labels[1]];
    let rows: Vec<_> =
        (0..3 * keys.len()).map(|i| (keys[i % keys.len()], assets[i % 4], labels[i % 3])).collect();
    let (mut typed, mut text) = (Vec::new(), Vec::new());
    let (mut typed_dict, mut text_dict) =
        (SegmentDictionary::default(), SegmentDictionary::default());
    for &(k, asset, account) in &rows {
        let w = &mut Enc { out: &mut typed, dict: &mut typed_dict, sessions: Some(&*sessions) };
        <O as Put<OrderIdKey>>::put(&k, w).expect("a key of the table");
        <X as Put<Asset>>::put(&asset, w).expect("an asset");
        <AssetStated as Put<Option<Asset>>>::put(&Some(asset), w).expect("a stated asset");
        <A as Put<AccountLabel>>::put(&account, w).expect("a label");
        let w = &mut Enc { out: &mut text, dict: &mut text_dict, sessions: None };
        <O as Put<str>>::put(sessions.render(k).as_str(), w).expect("its text");
        <X as Put<String>>::put(&asset.word().to_owned(), w).expect("its word");
        <X as Put<String>>::put(&asset.word().to_owned(), w).expect("its word");
        <A as Put<String>>::put(&account.text().unwrap_or("DEFAULT").to_owned(), w)
            .expect("its word");
    }
    assert_eq!(hex(&typed), hex(&text));
    assert_eq!(typed_dict.len(), text_dict.len(), "the same words");
    let mut frame = Vec::new();
    encode_dictionary_frame(&mut frame, &mut typed_dict);
    let mut dict = SegmentDictionary::default();
    apply_dictionary_frame(&frame, &mut dict).expect("dense");
    let r = &mut Dec { sessions: Some(&*sessions), ..Dec::new(&typed, &dict) };
    for &(k, asset, account) in &rows {
        assert_eq!(<O as Get<OrderIdKey>>::get(r), Ok(k));
        assert_eq!(<X as Get<Asset>>::get(r), Ok(asset));
        assert_eq!(<AssetStated as Get<Option<Asset>>>::get(r), Ok(Some(asset)));
        assert_eq!(<A as Get<AccountLabel>>::get(r), Ok(account));
    }
    assert_eq!(r.at, typed.len());
    let words = typed_dict.len();
    typed_dict.truncate(0);
    let w = &mut Enc { out: &mut Vec::new(), dict: &mut typed_dict, sessions: Some(&*sessions) };
    <X as Put<Asset>>::put(&assets[2], w).expect("an asset");
    assert_eq!(
        typed_dict.word(DictKind::Asset, 1),
        Ok("FDUSD"),
        "defined again, as id 1 of {words}"
    );
}

/// The bytes `value` writes through its own codec, its words into a fresh table (its order keys the test table's).
fn coded<X: JournalCodec>(value: &X) -> Vec<u8> {
    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let sessions = table();
    value
        .put_coded(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*sessions) })
        .expect("encodes");
    out
}

fn varint(code: u64) -> Vec<u8> {
    let mut out = Vec::new();
    Enc { out: &mut out, dict: &mut SegmentDictionary::default(), sessions: None }.u(code);
    out
}

fn check_table<X: JournalCodec + std::fmt::Debug>(table: &[(X, u64)]) {
    for (value, code) in table {
        assert_eq!(coded(value), varint(*code), "{value:?}'s code");
    }
}

#[test]
fn golden_code_tables() {
    check_table(&TIME_IN_FORCE);
    check_table(&ORDER_STATUS);
    check_table(&CONTINGENCY);
    check_table(&TRIGGER_BY);
    check_table(&MARGIN_MODE);
    check_table(&LIQUIDITY);
    check_table(&POSITION_SIDE);
    check_table(&NOTIONAL);
    check_table(&TIER);
    check_table(&BALANCE_MODE);
    check_table(&TRADING_STATE);
    check_table(&PEG_ANCHOR);
    check_table(&RELEASE_SIDE);
    check_table(&REJECT_CAUSE);
    let cause_coded = |cause: &CancelCause| {
        let mut out = Vec::new();
        let mut w = Enc { out: &mut out, dict: &mut SegmentDictionary::default(), sessions: None };
        <super::tables::Cause as Put<CancelCause>>::put(cause, &mut w).expect("encodes");
        out
    };
    for (cause, code) in &CANCEL_CAUSE {
        assert_eq!(cause_coded(cause), varint(*code), "{cause:?}'s code");
    }
    assert_eq!(cause_coded(&CancelCause::VenueUnknown), varint(24), "its code alone");
    check_table(&OWNERSHIP);
    check_table(&RECONCILE_MODE);
    check_table(&DIVERGENCE);
    check_table(&MOMENT_CAUSE);
    check_table(&ORDER_TYPE);
    check_table(&DENIAL.map(|(word, code)| (denial_of(word), code)));
    assert_eq!(
        DENIAL.len(),
        vike_model::RefusalOrderDenialId::ALL.len(),
        "a denial was added: give it the next code"
    );
    assert_eq!(
        coded(&OrderType::Unrecognized("x".into())),
        [0xff, 0x01, 0x01],
        "255, then the word's id"
    );
    assert_eq!(coded(&StreamDelay::RealTime), [0]);
    assert_eq!(coded(&StreamDelay::Delayed { lag_ms: Some(5) }), [1, 3, 1, 1, 5]);
    assert_eq!(coded(&StreamDelay::Frozen), [2]);
    assert_eq!(
        coded(&OrderStopAdjustTo::Stop { stop: 0.0 }),
        [0, 2, 1, 0],
        "an absent +0.0 writes no bytes"
    );
    assert_eq!(coded(&OrderStopAdjustTo::StopLimit { stop: 1.0, limit: 1.0 })[0], 1);
    assert_eq!(
        coded(&OrderStopAdjustTo::Trailing { stop: 1.0, trail: None, trail_percent: None })[0],
        2
    );
    for (kind, code) in DictKind::ALL.iter().zip(1u8..) {
        assert_eq!(kind.code(), code, "{kind:?}'s dictionary code");
    }
    for code in 0..EVENT_CODES {
        assert_eq!(coded(&event_of(&mut Gen::fixed(), code))[0], code as u8, "Event code {code}");
    }
    for code in 0..INTENT_CODES {
        assert_eq!(
            coded(&intent_of(&mut Gen::fixed(), code))[0],
            code as u8,
            "OrderIntent code {code}"
        );
    }
    for code in COMMAND_CODES {
        assert_eq!(
            coded(&command_of(&mut Gen::fixed(), code))[0],
            code as u8,
            "Command code {code}"
        );
    }
    for code in INGEST_CODES {
        assert_eq!(coded(&ingest_of(&mut Gen::fixed(), code))[0], code as u8, "Ingest code {code}");
    }
    for code in RECORD_CODES {
        let (_, payload) =
            write(&record_of(&mut Gen::fixed(), code), &mut SegmentDictionary::default());
        assert_eq!(payload[..2], [0xc1, code], "record code {code}");
    }
}

// ---- the fallbacks ---------------------------------------------------------------------------------------------------

/// `value` through codec `C` into a fresh table, read back through the table it built (its order keys the test
/// table's).
fn through<C: Put<X> + Get<X>, X>(value: &X) -> (Vec<u8>, X) {
    let (mut out, mut dict, keys) = (Vec::new(), SegmentDictionary::default(), table());
    C::put(value, &mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&keys) })
        .expect("encodes");
    let mut r = Dec { sessions: Some(&keys), ..Dec::new(&out, &dict) };
    let back = C::get(&mut r).expect("decodes");
    assert_eq!(r.at, out.len(), "the read ends where the write did");
    (out, back)
}

/// Every cancel cause through the journal's `Cause` position writes its code's bytes and reads back as itself, the
/// codes after `VenueUnknown`'s 24 too (`golden_code_tables` pins each code's bytes); a code this build does not know
/// reads `Unstated`.
#[test]
fn every_cancel_cause_reads_back_through_its_code() {
    use super::tables::Cause;
    let venue_unknown = (CancelCause::VenueUnknown, 24);
    for (cause, code) in CANCEL_CAUSE.iter().chain([&venue_unknown]) {
        let (bytes, back) = through::<Cause, CancelCause>(cause);
        assert_eq!((bytes, back), (varint(*code), *cause), "{cause:?}");
    }
    let (later, dict) = (varint(27), SegmentDictionary::default());
    let read = <Cause as Get<CancelCause>>::get(&mut Dec::new(&later, &dict)).expect("decodes");
    assert!(read.is_unstated(), "a later code: {read:?}");
}

#[test]
fn a_venue_off_the_roster_is_its_word_and_a_roster_venue_its_code() {
    assert_eq!(through::<V, String>(&"binance".into()), (vec![1], "binance".to_owned()));
    assert_eq!(
        through::<V, String>(&"sim".into()),
        (vec![0xff, 0x01], "sim".to_owned()),
        "code 255, the shared table's (`vike_model::Venue::code`)"
    );
    assert_eq!(through::<V, String>(&"nosuchvenue".into()), (vec![0, 1], "nosuchvenue".to_owned()));
    assert_eq!(
        through::<V, String>(&"Bybit".into()),
        (vec![0, 1], "Bybit".to_owned()),
        "the lookup is exact"
    );
    assert_eq!(through::<V, Venue>(&Venue::Hyperliquid), (vec![14], Venue::Hyperliquid));
}

/// **A command whose venue was text, written with a word off the roster, no longer reads** (t2-exec2): its field is a
/// typed `Venue` now, so the record is refused and the walk ends there, as a typed `OrderRequest` or `FillEvent` venue
/// already was. While the field was text such a record read and went nowhere (`RECON skipped`, `PARAMS REFUSED`).
/// the CI box's journals held no such word when the fields were typed (every venue word a roster word), and no writer
/// can write one now.
#[test]
fn a_command_whose_venue_word_is_off_the_roster_is_refused() {
    let (mut out, mut dict, keys) = (Vec::new(), SegmentDictionary::default(), table());
    let mut w = Enc { out: &mut out, dict: &mut dict, sessions: Some(&keys) };
    // `MarginUpdate`'s row as a build that held the venue as text wrote it: the word, then the symbol and the rate
    let mut row = w.begin_row(3);
    row.put::<V, String>(&mut w, &"nosuchvenue".to_owned()).expect("the text's bytes");
    row.put::<super::fields::S, Symbol>(&mut w, &Symbol::new("BTCUSDT")).expect("a symbol");
    row.put::<super::fields::F, f64>(&mut w, &0.1).expect("a rate");
    w.end_row(row);
    let mut r = Dec { sessions: Some(&keys), ..Dec::new(&out, &dict) };
    assert_eq!(MarginUpdate::get_coded(&mut r).err(), Some(CodecError::UnknownCode));
}

/// The bytes one row `put` writes, its words into a fresh table (as [`coded`]'s).
fn row_bytes(put: impl FnOnce(&mut Enc<'_>) -> CodecResult<()>) -> Vec<u8> {
    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let sessions = table();
    put(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*sessions) }).expect("encodes");
    out
}

/// **A typed order group writes the bytes its text form wrote**: the venue and the symbol of a bracket, an order
/// list, a combo and an exercise, a combo leg's symbol and a release's price venue, each a roster word, against the
/// same row put from the text fields these types held before they were typed.
#[test]
fn a_typed_order_group_writes_the_bytes_its_text_form_wrote() {
    let (no_account, no_id, no_price) = (None::<AccountLabel>, None::<OrderClientId>, None::<f64>);
    let bracket = OrderBracket {
        venue: Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 90.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "bybit", S => "BTCUSDT", I => &1i32, F => &1.0, Opt<F> => &no_price, F => &90.0, F => &110.0,
            Opt<A> => &no_account, Opt<O> => &no_id,
        );
        Ok(())
    });
    assert_eq!(coded(&bracket), text, "a bracket");

    let list = OrderList {
        venue: Venue::Binance,
        symbol: "ETHUSDT".into(),
        legs: Vec::new(),
        account: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "binance", S => "ETHUSDT", List<Ty> => &Vec::<OrderListLeg>::new(), Opt<A> => &no_account,
        );
        Ok(())
    });
    assert_eq!(coded(&list), text, "an order list");

    let exercise = ExerciseSpec {
        venue: Venue::Deribit,
        symbol: "BTC-27DEC24-100000-C".into(),
        qty: 2.0,
        account: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "deribit", S => "BTC-27DEC24-100000-C", F => &2.0, Opt<A> => &no_account,
        );
        Ok(())
    });
    assert_eq!(coded(&exercise), text, "an exercise");

    let leg = |symbol: &str, ratio| OrderComboLeg { symbol: symbol.into(), ratio, limit: None };
    let text = row_bytes(|w| {
        super::wire::put_row!(w; S => "SPY", I => &1i32, Opt<F> => &no_price);
        Ok(())
    });
    assert_eq!(coded(&leg("SPY", 1)), text, "a combo leg");
    let legs = vec![leg("SPY", 1), leg("QQQ", -1)];
    let combo = OrderCombo {
        venue: Venue::Ibkr,
        side: 1,
        qty: 3.0,
        legs: legs.clone(),
        net_limit: Some(0.25),
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "ibkr", I => &1i32, F => &3.0, List<Ty> => &legs, Opt<F> => &Some(0.25),
            Ty => &TimeInForce::Gtc, Opt<A> => &no_account, Opt<O> => &no_id,
        );
        Ok(())
    });
    assert_eq!(coded(&combo), text, "a combo");

    let price = OrderReleasePrice {
        symbol: "BTCUSDT".into(),
        level: 100.0,
        side: OrderReleasePriceSide::Below,
        venue: Some(Venue::Binance),
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            S => "BTCUSDT", F => &100.0, Ty => &OrderReleasePriceSide::Below,
            Opt<V> => &Some("binance".to_owned()),
        );
        Ok(())
    });
    assert_eq!(coded(&price), text, "a release's price read on another venue");
}

#[test]
fn a_route_word_that_does_not_re_render_is_kept_as_its_word() {
    assert_eq!(through::<R, String>(&"binance".into()), (vec![1, 0], "binance".to_owned()));
    assert_eq!(through::<R, String>(&"bybit#ALT".into()), (vec![2, 1], "bybit#ALT".to_owned()));
    for odd in ["binance#lower", "sim#DEFAULT", "nosuchvenue", "binance#"] {
        assert_eq!(through::<R, String>(&odd.into()), (vec![0, 1], odd.to_owned()), "{odd}");
    }
    let account =
        AccountRef { venue: Venue::Okx, label: AccountLabel::parse("B2").expect("label") };
    assert_eq!(through::<R, AccountRef>(&account), (vec![3, 1], account));
}

#[test]
fn both_trade_id_shapes_read_back_exact() {
    let paper = TradeId::paper(key("deadbeef17"), 3);
    let (bytes, back) = through::<T, TradeId>(&paper);
    assert_eq!((bytes[0], bytes[1]), (0, 1), "a paper id: its order as numbers, then its count");
    assert_eq!(back, paper);
    let venue = TradeId::new("8812-x").expect("text");
    assert_eq!(through::<T, TradeId>(&venue), ([&[1u8, 6][..], b"8812-x"].concat(), venue));
    assert_eq!(through::<T, String>(&"paper-deadbeef17-3".into()).1, "paper-deadbeef17-3");
    assert_eq!(
        through::<T, String>(&String::new()),
        (vec![1, 0], String::new()),
        "an empty text field"
    );
}

#[test]
fn a_digest_that_is_not_lowercase_hex_is_kept_as_its_text() {
    let sha = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let (bytes, back) = through::<super::fields::Hex32, String>(&sha.into());
    assert_eq!((bytes.len(), bytes[0], back.as_str()), (33, 0, sha));
    for odd in
        ["NOT-HEX", "9F86D081884C7D659A2FEAA0C55AD015A3BF4F1B2B0B822CD15D6C15B0F00A08", "abc"]
    {
        let (bytes, back) = through::<super::fields::Hex32, String>(&odd.into());
        assert_eq!((bytes[0], back.as_str()), (1, odd));
    }
    let id = "0123456789abcdef0123456789abcdef";
    assert_eq!(through::<super::fields::Hex16, String>(&id.into()).0.len(), 17);
}

#[test]
fn an_order_type_this_build_does_not_know_is_its_word() {
    let odd = OrderType::Unrecognized("iceberg_v9".into());
    assert_eq!(through::<Ty, OrderType>(&odd).1, odd);
}

#[test]
fn our_order_client_ids_are_numbers_and_every_other_id_its_bytes() {
    // v1: the session and the sequence
    let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new("deadbeef17"));
    assert_eq!((bytes, back.as_str()), (vec![1, 1, 0, 17, 0], "deadbeef17"));
    let (bytes, _) = through::<O, OrderClientId>(&OrderClientId::new("westVdeadbeef123"));
    assert_eq!(bytes, [1, 1, 0, 123, 0], "an instance origin rides its session");
    // v2: the labels around the base36 number
    for (id, prefix) in [("E000000k3x9q2m7d1p4OL", "E000000"), ("E000007k3x9q2m7d1p5OL", "E000007")]
    {
        let parts = OrderIdKeyParts::split(id).expect("a v2 id splits");
        assert_eq!((parts.prefix, parts.form, parts.suffix), (prefix, 12, "OL"));
        let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new(id));
        assert_eq!((bytes[0], back.as_str()), (1, id));
    }
    // a core's arm id, under a v2 session too (whose prefix no key holds inline): numbers all the same
    let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new("Wk3x9q2m7d1p4a42"));
    assert_eq!((bytes, back.as_str()), (vec![1, 1, 0, 42, 0], "Wk3x9q2m7d1p4a42"));
    // every id we did not mint, and every id the split misreads, is its bytes
    for id in [
        "0x3fa9c1d2e3f40516",
        "EXT-ORD-12",
        "deadbeef017",
        "deadbeef",
        "sess1234",
        "ünïcode-id",
        "deadbeefa042",
    ] {
        let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new(id));
        assert_eq!((bytes[0], back.as_str()), (2, id), "{id}");
    }
    assert_eq!(
        through::<O, OrderClientId>(&OrderClientId::new("")),
        (vec![0], OrderClientId::new(""))
    );
}

// ---- an order KEY writes its text's bytes (plan D's N5″-5.0c) ------------------------------------------------------

/// Ids of every shape, in one stream so the dictionary's words repeat: v1 (with an origin), v2 (two of one session,
/// a leg's suffix), an arm under a v1 and a v2 session, ids we did not mint, one the split reads whose suffix no mint
/// writes (a FOREIGN key whose text still writes tag 1), the empty id, and repeats.
const KEY_TWINS: [&str; 14] = [
    "deadbeef17",
    "westVdeadbeef123",
    "E000000k3x9q2m7d1p4OL",
    "E000000k3x9q2m7d1p5OL",
    "abWS00A3k3x9q2mCLTP1R12",
    "Wk3x9q2m7d1p4a42",
    "deadbeefa42",
    "0x3fa9c1d2e3f40516",
    "EXT-ORD-12",
    "E000000k3x9q2m7d1p4OLR05",
    "",
    "deadbeef017",
    "deadbeef17",
    "EXT-ORD-12",
];

/// What codec `O` writes for `ids` in turn into one fresh dictionary, the payload and the dictionary frame it needs:
/// each as its text, or (`keyed`) as its key under `keyed`'s table.
fn order_ids_written(ids: &[&str], keyed: Option<&OrderSessions>) -> (Vec<u8>, Vec<u8>) {
    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let w = &mut Enc { out: &mut out, dict: &mut dict, sessions: keyed };
    for id in ids {
        match keyed {
            Some(table) => {
                <O as Put<OrderIdKey>>::put(&table.parse(id), w).expect("a key under its table")
            }
            None => <O as Put<str>>::put(id, w).expect("a text"),
        }
    }
    let mut frame = Vec::new();
    encode_dictionary_frame(&mut frame, &mut dict);
    (out, frame)
}

/// `ids` written as keys, read back as keys under a reader's OWN table (`theirs`, whose numbers differ) and as texts:
/// each key is the reader's key of its text and renders it back.
fn keys_read_back(ids: &[&str], theirs: &OrderSessions) {
    let ours = OrderSessions::new();
    let (payload, frame) = order_ids_written(ids, Some(&ours));
    let mut dict = SegmentDictionary::default();
    apply_dictionary_frame(&frame, &mut dict).expect("dense");
    let (mut as_keys, mut as_texts) = (Dec::new(&payload, &dict), Dec::new(&payload, &dict));
    as_keys.sessions = Some(theirs);
    for id in ids {
        let key = <O as Get<OrderIdKey>>::get(&mut as_keys).expect("a key reads back");
        assert_eq!((key, theirs.render(key).as_str()), (theirs.parse(id), *id), "{id}");
        let text = <O as Get<OrderClientId>>::get(&mut as_texts).expect("a text reads back");
        assert_eq!(text.as_str(), *id);
    }
    assert_eq!((as_keys.at, as_texts.at), (payload.len(), payload.len()));
}

/// A key writes exactly the bytes, and defines exactly the words, its text does: a key of ours as its table's parts
/// (no text), a foreign key as its text, the empty key as tag 0 and absent from a row. A reader takes the bytes back
/// as its own table's keys or as the texts.
#[test]
fn an_order_key_writes_the_bytes_its_text_does() {
    let table = OrderSessions::new();
    assert_eq!(order_ids_written(&KEY_TWINS, Some(&table)), order_ids_written(&KEY_TWINS, None));
    let theirs = OrderSessions::new();
    theirs.row("Z", 3);
    theirs.parse("manual-0");
    keys_read_back(&KEY_TWINS, &theirs);
    assert!(<O as Put<OrderIdKey>>::is_empty(&OrderIdKey::EMPTY));
    assert!(!<O as Put<OrderIdKey>>::is_empty(&table.parse("EXT-ORD-12")));
    assert_eq!(<O as Get<OrderIdKey>>::empty(), Some(OrderIdKey::EMPTY));
}

/// A key means something only under its table: with none, the writer and the reader refuse it.
#[test]
fn an_order_key_with_no_table_is_refused() {
    let key = OrderSessions::new().parse("deadbeef17");
    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let w = &mut Enc { out: &mut out, dict: &mut dict, sessions: None };
    assert_eq!(<O as Put<OrderIdKey>>::put(&key, w), Err(CodecError::Refused));
    let (payload, frame) = order_ids_written(&["deadbeef17"], None);
    let mut dict = SegmentDictionary::default();
    apply_dictionary_frame(&frame, &mut dict).expect("dense");
    let refused = <O as Get<OrderIdKey>>::get(&mut Dec::new(&payload, &dict));
    assert_eq!(refused, Err(CodecError::Refused));
}

proptest! {
    /// Over any text: its key writes its bytes, and reads back as the reader's key of it.
    #[test]
    fn any_order_key_writes_the_bytes_its_text_does(
        ids in prop::collection::vec(prop_oneof![
            "\\PC{0,24}",
            "([a-z0-9]{1,4}V)?[0-9a-f]{8}[0-9]{0,20}",
            "([a-z0-9]{1,4}W)?[GCTMSEX][0-9A-Z]{4}([0-9A-Z]{2})?[0-9a-z]{5,14}(OL|CS|XX)(EN|TP[1-9A-Z])?(R[0-9]{1,3})?",
            "([a-z0-9]{1,4}V)?[0-9a-f]{8}a[0-9]{0,20}",
        ], 1..6),
    ) {
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let table = OrderSessions::new();
        prop_assert_eq!(order_ids_written(&ids, Some(&table)), order_ids_written(&ids, None));
        keys_read_back(&ids, &OrderSessions::new());
    }
}

/// The owner's Q2 (2026-12-02): our ids as numbers. The share of a record's bytes its order ids take, written
/// verbatim against as numbers, over a synthetic stream: per order an accept, a fill (the order's id and its paper
/// trade id) and its execution report, under a v1 session and a v2 one.
#[test]
fn the_order_id_share_of_the_bytes_before_and_after() {
    for (shape, mint) in [
        ("v1", Box::new(|n: u64| format!("deadbeef{n}")) as Box<dyn Fn(u64) -> String>),
        (
            "v2",
            Box::new(|n: u64| {
                let parts = OrderIdKeyParts {
                    prefix: "E000000",
                    form: 12,
                    value: 1_234_567_890_123 + n,
                    suffix: "OL",
                };
                parts.render().expect("renders").as_str().to_owned()
            }) as Box<dyn Fn(u64) -> String>,
        ),
    ] {
        let mut dict = SegmentDictionary::default();
        let (mut total, mut structured, mut verbatim) = (0usize, 0usize, 0usize);
        for n in 0..2_000u64 {
            let id = OrderClientId::new(&mint(n));
            assert!(OrderIdKeyParts::split(id.as_str()).is_some(), "{shape} {id} splits");
            let k = key(id.as_str());
            let trade = TradeId::paper(k, 1);
            let mut g = Gen::fixed();
            let mut accept = event_of(&mut g, 2);
            let mut fill = event_of(&mut g, 7);
            if let Event::OrderAccepted(a) = &mut accept {
                a.order_client_id = k;
            }
            if let Event::OrderFilled(f) = &mut fill {
                f.order_client_id = k;
                f.fill.order_client_id = k;
                f.fill.trade_id = trade.clone();
            }
            let mut report = execution_report(&mut g);
            report.order_client_id = k;
            let records = [
                JournalRecord::Command {
                    sequence: 3 * n,
                    now_ms: 1,
                    message: Ingest::Event(accept),
                },
                JournalRecord::Command {
                    sequence: 3 * n + 1,
                    now_ms: 1,
                    message: Ingest::Event(fill),
                },
                JournalRecord::ExecutionReport { sequence: 3 * n + 2, now_ms: 1, report },
            ];
            for record in &records {
                let (frame, payload) = write(record, &mut dict);
                total += frame.len() + payload.len();
            }
            // the ids those records carry: the accept's, the fill's three (its order twice, its trade id's order once)
            // and the report's
            let ids = 5;
            let mut one = Vec::new();
            let w = &mut Enc { out: &mut one, dict: &mut dict, sessions: None };
            super::order_client_id::put(w, id.as_str());
            structured += ids * one.len();
            verbatim += ids * (2 + id.len());
        }
        let before = verbatim as f64 / (total - structured + verbatim) as f64;
        let after = structured as f64 / total as f64;
        let saved = 1.0 - total as f64 / (total - structured + verbatim) as f64;
        eprintln!(
            "Q2 {shape}: order ids {:.1}% of the bytes verbatim, {:.1}% as numbers; the stream {:.1}% smaller",
            100.0 * before,
            100.0 * after,
            100.0 * saved
        );
        assert!(after < before, "{shape}: numbers take fewer bytes than the text");
    }
}

// ---- a dictionary that disagrees is refused ------------------------------------------------------------------------

/// A dictionary frame of `(kind, id, word)` entries, as raw bytes.
fn dictionary_frame(entries: &[(u8, u64, &str)]) -> Vec<u8> {
    let mut out = vec![0xc1, 0xff];
    let mut w = Enc { out: &mut out, dict: &mut SegmentDictionary::default(), sessions: None };
    w.u(entries.len() as u64);
    for (kind, id, word) in entries {
        w.byte(*kind);
        w.u(*id);
        w.bytes(word.as_bytes());
    }
    out
}

/// The table over ONE word buffer: a word has one id per kind, a word another kind holds is another entry, and
/// `truncate` forgets the words past it (their ids and their text) so the next word takes the next id again.
#[test]
fn a_table_gives_a_word_one_id_and_truncate_forgets_the_words_past_it() {
    let mut dict = SegmentDictionary::default();
    assert_eq!(dict.id_for(DictKind::Symbol, ""), 0, "the null word");
    assert_eq!(dict.id_for(DictKind::Symbol, "BTCUSDT.P"), 1);
    assert_eq!(dict.id_for(DictKind::Mount, "BTCUSDT.P"), 2, "another kind, another entry");
    assert_eq!(dict.id_for(DictKind::Symbol, "BTCUSDT.P"), 1);
    assert_eq!(dict.id_for(DictKind::Name, "ab"), 3);
    assert_eq!(dict.word(DictKind::Mount, 2), Ok("BTCUSDT.P"));
    assert_eq!(dict.word(DictKind::Name, 3), Ok("ab"));
    assert_eq!(dict.word(DictKind::Symbol, 2), Err(CodecError::WrongKind));
    dict.truncate(1);
    assert_eq!(dict.len(), 1);
    assert_eq!(dict.word(DictKind::Mount, 2), Err(CodecError::UndefinedId));
    assert_eq!(dict.id_for(DictKind::Name, "c"), 2, "the next id again");
    assert_eq!(dict.id_for(DictKind::Mount, "BTCUSDT.P"), 3, "a forgotten word is defined anew");
    assert_eq!(dict.word(DictKind::Name, 2), Ok("c"));
    assert_eq!(dict.word(DictKind::Symbol, 1), Ok("BTCUSDT.P"));
    dict.truncate(5);
    assert_eq!(dict.len(), 3, "past the end forgets nothing");
    // a reader's table keeps the first id of a word it meets twice
    let mut read = SegmentDictionary::default();
    apply_dictionary_frame(&dictionary_frame(&[(5, 1, "x"), (5, 2, "x")]), &mut read)
        .expect("dense");
    assert_eq!(read.id_for(DictKind::Name, "x"), 1);
    assert_eq!(read.word(DictKind::Name, 2), Ok("x"));
}

#[test]
fn a_dictionary_entry_out_of_order_or_bound_twice_is_refused() {
    let mut dict = SegmentDictionary::default();
    let rebind = dictionary_frame(&[(1, 1, "BTCUSDT.P"), (1, 1, "BTCUSDT.P")]);
    assert_eq!(
        apply_dictionary_frame(&rebind, &mut dict),
        Err(CodecError::NotDense),
        "an id bound twice"
    );
    let mut dict = SegmentDictionary::default();
    assert_eq!(
        apply_dictionary_frame(&dictionary_frame(&[(1, 2, "ETH")]), &mut dict),
        Err(CodecError::NotDense)
    );
    let mut dict = SegmentDictionary::default();
    apply_dictionary_frame(&dictionary_frame(&[(1, 1, "BTC")]), &mut dict).expect("dense");
    assert_eq!(
        apply_dictionary_frame(&dictionary_frame(&[(1, 1, "ETH")]), &mut dict),
        Err(CodecError::NotDense),
        "a later frame cannot rebind an id either"
    );
    assert_eq!(
        apply_dictionary_frame(&dictionary_frame(&[(9, 2, "x")]), &mut dict),
        Err(CodecError::UnknownCode)
    );
}

/// A `Command` naming one symbol, written into a table that defines it.
fn symbol_command(symbol: &str) -> (Vec<u8>, Vec<u8>) {
    let record = JournalRecord::Command {
        sequence: 1,
        now_ms: 2,
        message: Ingest::Command(Command::SetMargin(Box::new(MarginUpdate {
            venue: Venue::Bybit,
            symbol: symbol.into(),
            initial_margin_requirement: 0.1,
        }))),
    };
    write(&record, &mut SegmentDictionary::default())
}

#[test]
fn a_reference_the_scope_never_defined_or_of_another_kind_is_refused() {
    let (frame, payload) = symbol_command("BTCUSDT.P");
    assert_eq!(
        decode_record(&payload, &SegmentDictionary::default(), None).err(),
        Some(CodecError::UndefinedId)
    );
    let mut wrong_kind = SegmentDictionary::default();
    apply_dictionary_frame(&dictionary_frame(&[(4, 1, "BTCUSDT.P")]), &mut wrong_kind)
        .expect("dense");
    assert_eq!(
        decode_record(&payload, &wrong_kind, None).err(),
        Some(CodecError::WrongKind),
        "a mount is no symbol"
    );
    let mut right = SegmentDictionary::default();
    apply_dictionary_frame(&frame, &mut right).expect("dense");
    let back = decode_record(&payload, &right, None).expect("decodes");
    assert!(format!("{back:?}").contains("BTCUSDT.P"));
}

/// The stale-id case at the codec: a record written against one table, read against another that binds the same
/// id to ANOTHER instrument, reads the other instrument only when the tables are mixed up, which is exactly what one
/// table per segment rules out (the readers' half is `crate::read`'s cross-segment test); against a table that never
/// defined it, it is refused.
#[test]
fn an_id_resolves_only_in_the_scope_that_defined_it() {
    let (frame_btc, payload_btc) = symbol_command("BTCUSDT.P");
    let (frame_eth, _) = symbol_command("ETHUSDT.P");
    assert_eq!(frame_btc.len(), frame_eth.len(), "both define id 1");
    let mut eth = SegmentDictionary::default();
    apply_dictionary_frame(&frame_eth, &mut eth).expect("dense");
    let misread = decode_record(&payload_btc, &eth, None).expect("id 1 exists in the other table");
    assert!(
        format!("{misread:?}").contains("ETHUSDT.P"),
        "which is why a table never crosses a segment"
    );
}

#[test]
fn a_snapshot_resolves_through_its_own_entries_never_the_segments() {
    // a `Snapshot` whose `order_client_id_session` (position 1, a Name) names id 3, while it defines two entries
    let snapshot = |reference: u8| {
        let mut payload = vec![0xc1, 0x01, 7, 0, 2, 5, 1, 1, b'a', 5, 2, 1, b'b'];
        payload.extend_from_slice(&[5, 17, 0b10, 0, 0, reference]);
        payload
    };
    let mut segment = SegmentDictionary::default();
    apply_dictionary_frame(
        &dictionary_frame(&[(5, 1, "x"), (5, 2, "y"), (5, 3, "z")]),
        &mut segment,
    )
    .expect("dense");
    assert_eq!(
        decode_record(&snapshot(3), &segment, None).err(),
        Some(CodecError::UndefinedId),
        "id 3 is the segment's"
    );
    let JournalRecord::Snapshot { order_client_id_session, .. } =
        decode_record(&snapshot(2), &segment, None).expect("id 2 is its own")
    else {
        panic!("a snapshot")
    };
    assert_eq!(order_client_id_session, "b", "its own entry, never the segment's `y`");
    // and its own words never land in the segment's table
    let mut writer = SegmentDictionary::default();
    let (frame, _) = write(&snapshot_with_session("deadbeef"), &mut writer);
    assert!(frame.is_empty(), "a Snapshot defines nothing in the segment");
    assert!(super::records::is_snapshot(&snapshot(2)), "a Snapshot is told by its first two bytes");
    assert!(!super::records::is_snapshot(&symbol_command("BTC").1), "and no other record is");
}

fn snapshot_with_session(session: &str) -> JournalRecord {
    JournalRecord::Snapshot {
        sequence: 1,
        now_ms: 2,
        engines: Vec::new(),
        order_client_id_session: session.into(),
        order_client_id_sequence: 0,
        arm_sequence: Some(0),
        order_emulation_arms: Vec::new(),
        contingencies: Vec::new(),
        mount_attribution: Vec::new(),
        gateway_cursors: Vec::new(),
        held_releases: Vec::new(),
        recent_order_client_ids: Vec::new(),
        emulated: Vec::new(),
        closed_trades: Vec::new(),
        awaiting_engines: Vec::new(),
        order_client_id_mounts: Vec::new(),
        order_client_id_past_sessions: Vec::new(),
        rebalances: Vec::new(),
        mount_pnl_peaks: Vec::new(),
        takes: Vec::new(),
        modifies: Vec::new(),
        hash: 9,
    }
}

// ---- the set the core journals, and a row a later build widened ----------------------------------------------------

/// The codec refuses exactly what `vike_core`'s dispatch does not journal: every `Ingest` but the four, and the six
/// `Command`s its `=> false` arm names (read from that file, so the two lists cannot drift apart).
#[test]
fn the_codec_writes_exactly_what_the_core_journals() {
    let refused = |message: Ingest| {
        let record = JournalRecord::Command { sequence: 1, now_ms: 2, message };
        let mut out = Vec::new();
        let mut dict = SegmentDictionary::default();
        let refusal = encode_record(&mut out, &record.as_record_ref(), &mut dict, Some(&table()));
        if refusal.is_err() {
            assert!(out.is_empty() && dict.len() == 0, "a refused record leaves nothing behind");
        }
        refusal == Err(CodecError::Refused)
    };
    use vike_execution::{MountSpec, TradingStatusFact};
    assert!(refused(Ingest::Market));
    assert!(refused(Ingest::TradingStatusFact(TradingStatusFact::HaltFile { engaged: true })));
    let commands = [
        ("ResumeVenue", Command::ResumeVenue { venue: Venue::Bybit, force: false }),
        ("CancelReconcileOrder", Command::CancelReconcileOrder(1)),
        ("UnmountStrategy", Command::UnmountStrategy { controller_id: "c".into() }),
        ("UnlatchMount", Command::UnlatchMount { mount_id: "m".into() }),
        ("ResumeMount", Command::ResumeMount { mount_id: "m".into() }),
        (
            "MountStrategy",
            Command::MountStrategy(Box::new(MountSpec {
                venue: Venue::Bybit,
                symbol: "BTCUSDT.P".into(),
                interval: BarInterval::from_word("1m").expect("an interval word"),
                account: None,
                controller_id: None,
                file: None,
                name: None,
                rhai: None,
                params: Default::default(),
                order_client_id_code: None,
            })),
        ),
    ];
    let mut names: Vec<&str> = Vec::new();
    for (name, command) in commands {
        assert!(refused(Ingest::Command(command)), "{name} is refused");
        names.push(name);
    }
    for code in INGEST_CODES {
        assert!(!refused(ingest_of(&mut Gen::fixed(), code)), "Ingest code {code} is written");
    }
    let dispatch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../vike-core/src/runtime/dispatch.rs");
    let Ok(source) = std::fs::read_to_string(&dispatch) else {
        panic!("{} is the list this test holds the codec to", dispatch.display())
    };
    let start =
        source.find("Command::MountStrategy(_)").expect("the journaled match's refused commands");
    let arm = &source[start..start + source[start..].find("=> false").expect("the arm's end")];
    let mut journaled_not: Vec<&str> = arm
        .split("Command::")
        .skip(1)
        .map(|rest| rest.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or(""))
        .collect();
    journaled_not.sort_unstable();
    names.sort_unstable();
    assert_eq!(
        journaled_not, names,
        "the core's unjournaled commands are the codec's refused ones"
    );
}

/// A widened `JournalStrategyFile` row: what a later build that added a fourth position writes.
struct WidenedStrategyFile;
impl Put<JournalStrategyFile> for WidenedStrategyFile {
    fn is_empty(_: &JournalStrategyFile) -> bool {
        false
    }
    fn put(v: &JournalStrategyFile, w: &mut Enc<'_>) -> Result<(), CodecError> {
        let mut row = w.begin_row(4);
        row.put::<super::fields::Txt, _>(w, &v.path)?;
        row.put::<super::fields::Hex32, _>(w, &v.sha256)?;
        row.put::<super::fields::Opt<super::fields::U>, _>(w, &v.sdk)?;
        row.put::<super::fields::Txt, String>(w, &"a field this build does not know".into())?;
        w.end_row(row);
        Ok(())
    }
}

#[test]
fn a_row_a_later_build_widened_reads_its_known_positions() {
    let file = JournalStrategyFile { path: "s.rs".into(), sha256: "NOT-HEX".into(), sdk: Some(7) };
    let mut payload = vec![0xc1, 13, 5, 0];
    let mut dict = SegmentDictionary::default();
    let w = &mut Enc { out: &mut payload, dict: &mut dict, sessions: None };
    let mut row = w.begin_row(2);
    row.put::<super::fields::M, String>(w, &"m1".into()).expect("mount");
    row.put::<WidenedStrategyFile, _>(w, &file).expect("file");
    w.end_row(row);
    let mut frame = Vec::new();
    encode_dictionary_frame(&mut frame, &mut dict);
    let mut reader = SegmentDictionary::default();
    apply_dictionary_frame(&frame, &mut reader).expect("dense");
    let JournalRecord::StrategyFileMounted { mount_id, strategy_file, .. } =
        decode_record(&payload, &reader, None).expect("the known positions read")
    else {
        panic!("a strategy file record")
    };
    assert_eq!((mount_id.name(), strategy_file), ("m1", file));
}

#[test]
fn a_position_absent_from_an_older_row_reads_as_its_empty_value() {
    // `OrderAttributes` as a build that knew only its first position wrote it: n = 1, all_or_none set
    let bytes = [2u8, 1, 0b1];
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&bytes, &empty);
    let back = OrderAttributes::get_coded(&mut r).expect("an older row reads");
    assert_eq!(
        back,
        OrderAttributes { all_or_none: true, sweep_to_fill: false, discretionary_amount: None }
    );
    // a struct position is never empty: absent, it is refused (`OrderStopAdjust::to`, past this row's n)
    let older = [2u8, 1, 0];
    let mut r = Dec::new(&older, &empty);
    assert_eq!(OrderStopAdjust::get_coded(&mut r).err(), Some(CodecError::Missing));
}

// ---- decision 0319: an error's row, and the law ends that carry one ------------------------------------------------

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

/// An error of every param kind, one of them a carried error.
fn error_0319() -> vike_errors::ErrorCode {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    ErrorCode::of(
        ErrorId(1),
        [
            ParamValue::Int(-5),
            ParamValue::Uint(7),
            ParamValue::Float(1.5),
            ParamValue::Venue(vike_model::Venue::Binance.code()),
            ParamValue::text("x"),
            ParamValue::error(ErrorCode::of(ErrorId(2), [])),
        ],
    )
}

/// **The law ends of format 41 read the bytes before them** (SPEC_NO_TEXT §3.4, the owner's Q1 of 2026-12-12): the
/// bytes format 39 wrote for an end in WORDS (`EmulatedEnd` code 1 and its text; a rebalance End row's position 0)
/// read canceled with the cause a record from before the field states (code 0) and no error; `Filled` writes the bytes
/// it wrote; a canceled end writes its cause (pinned) and error and reads back; an unknown cause code reads as code 0;
/// and the End row's reader before 41 reads a canceled rebalance as FILLED (it skips positions 1 and 2), which is why
/// such an end stamps 41.
#[test]
fn a_law_end_writes_its_cause_and_reads_the_words_before_it_with_none() {
    use super::fields::Txt;
    use super::wire::get_row;
    let dict = SegmentDictionary::default();
    let encode = |put: &dyn Fn(&mut Enc<'_>) -> CodecResult<()>| {
        let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
        put(&mut Enc { out: &mut out, dict: &mut dict, sessions: None }).expect("encodes");
        hex(&out)
    };
    let emulated = |bytes: &str| {
        let bytes = unhex(bytes);
        let mut r = Dec::new(&bytes, &dict);
        let end = EmulatedEnd::get_coded(&mut r).expect("reads");
        assert_eq!(r.at, bytes.len(), "the read ends where the end does");
        end
    };
    let rebalance = |bytes: &str| {
        let bytes = unhex(bytes);
        let mut r = Dec::new(&bytes, &dict);
        let RebalanceVerb::End(end) = RebalanceVerb::get_coded(&mut r).expect("reads") else {
            panic!("an end")
        };
        assert_eq!(r.at, bytes.len(), "the read ends where the end does");
        end
    };
    let before = || CancelCause::of_code(0);
    let user = || CancelCause::User;

    // an emulated end: 0 Filled; 1 its words (format 39, read only); 2 `row(cause, ?error)`
    assert_eq!(encode(&|w| EmulatedEnd::Filled.put_coded(w)), "00");
    assert_eq!(emulated("00"), EmulatedEnd::Filled);
    assert_eq!(
        emulated("01026e6f"),
        EmulatedEnd::Canceled { cause: before(), error: None },
        "words"
    );
    let canceled = EmulatedEnd::Canceled { cause: user(), error: None };
    assert_eq!(encode(&|w| canceled.put_coded(w)), "0203020101", "code 2, the cause at position 0");
    assert_eq!(emulated("0203020101"), canceled);
    assert_eq!(
        emulated("0203020163"),
        EmulatedEnd::Canceled { cause: before(), error: None },
        "code 99"
    );
    let node = EmulatedEnd::Canceled {
        cause: CancelCause::Node,
        error: Some(vike_errors::NestedError::new(error_0319())),
    };
    let bytes = encode(&|w| node.put_coded(w));
    assert_eq!(emulated(&bytes), node, "round trip");

    // a rebalance's end: the End row `[0 why (format 39, read only), 1 cause, 2 error]`
    let end = |e: RebalanceEnd| encode(&|w| RebalanceVerb::End(e.clone()).put_coded(w));
    assert_eq!(end(RebalanceEnd::Filled), "02020100", "Filled: the one-position row it wrote");
    assert_eq!(rebalance("02020100"), RebalanceEnd::Filled);
    assert_eq!(
        rebalance("02050101026e6f"),
        RebalanceEnd::Canceled { cause: before(), error: None },
        "words"
    );
    let canceled = RebalanceEnd::Canceled { cause: user(), error: None };
    assert_eq!(end(canceled.clone()), "0203030201", "the cause's code at position 1");
    assert_eq!(rebalance("0203030201"), canceled);
    let unstated = RebalanceEnd::Canceled { cause: before(), error: None };
    assert_eq!(end(unstated.clone()), "0203030200", "code 0 is written, so it never reads Filled");
    assert_eq!(rebalance("0203030200"), unstated);
    assert_eq!(rebalance("0203030263"), unstated, "code 99");
    let node = RebalanceEnd::Canceled {
        cause: CancelCause::Node,
        error: Some(vike_errors::NestedError::new(error_0319())),
    };
    let bytes = end(node.clone());
    assert_eq!(rebalance(&bytes), node, "round trip");
    // the reader before 41 (`row(?why)`): a canceled end reads as Filled
    for bytes in ["0203030201", bytes.as_str()] {
        let bytes = unhex(bytes);
        let mut r = Dec::new(&bytes, &dict);
        assert_eq!(r.u(), Ok(2));
        let old = |r: &mut Dec<'_>| -> CodecResult<Option<String>> {
            let (why,) = get_row!(r; Opt<Txt>);
            Ok(why)
        };
        assert_eq!(
            (old(&mut r), r.at),
            (Ok(None), bytes.len()),
            "it skips the cause and the error"
        );
    }
}

/// **Format 41's step typed four records' words, and their rows did not move** (SPEC_NO_TEXT's addendum): a
/// `DeniedRepeat`'s venue and symbol, a `PositionSnapshot` account's venue and label and its positions' venue and
/// symbol, a `Snapshot`'s gateway cursor keys and an engine snapshot account's mark keys write, typed, the row their
/// `String`s wrote (the text codecs, still
/// this crate's) for every word a producer writes: a roster venue's code, a symbol's and a label's id (`DEFAULT` id 0),
/// an account. That row reads back typed. A word no producer writes (off the roster, or the empty placeholder) wrote
/// `0` and a Name word, or nothing, and the typed read refuses it: such a journal is the owner's Q1's to set aside.
#[test]
fn the_addendum_fields_write_the_rows_their_words_wrote() {
    use super::fields::{M, N, OptRef, Pair, Txt, U};
    use super::wire::put_row;
    use vike_model::events::PositionSide;
    let keys = table();
    let encode = |put: &dyn Fn(&mut Enc<'_>) -> CodecResult<()>| {
        let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
        put(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*keys) }).expect("encodes");
        (out, dict)
    };
    fn read<X>(
        (bytes, dict): &(Vec<u8>, SegmentDictionary),
        get: impl Fn(&mut Dec<'_>) -> CodecResult<X>,
    ) -> CodecResult<X> {
        let mut r = Dec::new(bytes, dict);
        let back = get(&mut r)?;
        assert_eq!(r.at, bytes.len(), "the read ends where the row does");
        Ok(back)
    }

    let repeat = JournalDeniedRepeat {
        mount_id: "m1".into(),
        venue: Venue::Bybit,
        symbol: "ETHUSDT".into(),
        side: 1,
        count: 3,
        first_ms: 1,
        last_ms: 2,
        order_client_id_session: "deadbeef".into(),
        reserved_from: 4,
        reserved_to: 8,
        error: None,
    };
    let repeat_in = |venue: &str, symbol: &str| {
        encode(&|w| {
            put_row!(w;
                M => &repeat.mount_id, V => venue, S => symbol, I => &repeat.side, OptRef<N> => &None::<&str>,
                Txt => "", U => &repeat.count, I => &repeat.first_ms, I => &repeat.last_ms,
                N => &repeat.order_client_id_session, U => &repeat.reserved_from, U => &repeat.reserved_to,
                Opt<Ty> => &repeat.error,
            );
            Ok(())
        })
    };
    let worded = repeat_in("bybit", "ETHUSDT");
    assert_eq!(hex(&encode(&|w| repeat.put_coded(w)).0), hex(&worded.0), "DeniedRepeat");
    assert_eq!(read(&worded, JournalDeniedRepeat::get_coded), Ok(repeat.clone()));
    assert!(read(&repeat_in("nosuchvenue", "ETHUSDT"), JournalDeniedRepeat::get_coded).is_err());

    let position = AccountVenuePosition {
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        position_side: PositionSide::Long,
        size: 0.5,
        average_price: 60_000.0,
    };
    let worded = encode(&|w| {
        put_row!(w;
            V => "binance", S => "BTCUSDT.P", Ty => &position.position_side, F => &position.size,
            F => &position.average_price,
        );
        Ok(())
    });
    assert_eq!(hex(&encode(&|w| position.put_coded(w)).0), hex(&worded.0), "a position");
    assert_eq!(read(&worded, AccountVenuePosition::get_coded), Ok(position.clone()));

    for (label, word) in
        [(AccountLabel::Default, "DEFAULT"), (AccountLabel::parse("ALT").expect("a label"), "ALT")]
    {
        let account = JournalPositionSnapshotAccount {
            venue: Venue::Binance,
            account: label,
            positions: vec![position.clone()],
            unknown: None,
        };
        let account_in = |venue: &str, word: &str| {
            encode(&|w| {
                // format 44's row: the words position (3) beside the cause (4), both absent for a known account
                put_row!(w;
                    V => venue, A => &word.to_string(), List<Ty> => &account.positions,
                    Opt<Txt> => &None::<String>, Opt<Ty> => &account.unknown,
                );
                Ok(())
            })
        };
        let worded = account_in("binance", word);
        assert_eq!(hex(&encode(&|w| account.put_coded(w)).0), hex(&worded.0), "{word}");
        assert_eq!(read(&worded, JournalPositionSnapshotAccount::get_coded), Ok(account.clone()));
        for (venue, word) in [("nosuchvenue", word), ("binance", "")] {
            let refused = read(&account_in(venue, word), JournalPositionSnapshotAccount::get_coded);
            assert!(refused.is_err(), "{venue:?} {word:?}");
        }
    }

    let cursor = EventRingCursor { gateway_epoch: 9, sequence: 4, timestamp_ms: 40 };
    let cursor_of = |key: &str| {
        encode(&|w| {
            <Pair<R, Ty> as Put<(String, EventRingCursor)>>::put(&(key.to_owned(), cursor), w)
        })
    };
    for key in ["binance", "bybit#ALT"] {
        let typed = (AccountRef::from_word(key).expect("a key"), cursor);
        let worded = cursor_of(key);
        let mine = encode(&|w| <Pair<R, Ty> as Put<(AccountRef, EventRingCursor)>>::put(&typed, w));
        assert_eq!(hex(&mine.0), hex(&worded.0), "{key}");
        assert_eq!(
            read(&worded, <Pair<R, Ty> as Get<(AccountRef, EventRingCursor)>>::get),
            Ok(typed)
        );
    }
    for key in ["nosuchvenue", "", "binance#lower"] {
        let refused =
            read(&cursor_of(key), <Pair<R, Ty> as Get<(AccountRef, EventRingCursor)>>::get);
        assert!(refused.is_err(), "{key:?}");
    }

    // an engine snapshot account's MARK key (C9's find): `(venue, symbol)`, its venue a word before the step
    let mark_of = |venue: &str| {
        encode(&|w| {
            <Pair<Pair<V, S>, F> as Put<((Symbol, Symbol), f64)>>::put(
                &((Symbol::new(venue), Symbol::new("BTCUSDT")), 101.5),
                w,
            )
        })
    };
    for venue in [Venue::Binance, Venue::Sim, Venue::User] {
        let typed = ((venue, Symbol::new("BTCUSDT")), 101.5);
        let worded = mark_of(venue.word());
        let mine =
            encode(&|w| <Pair<Pair<V, S>, F> as Put<((Venue, Symbol), f64)>>::put(&typed, w));
        assert_eq!(hex(&mine.0), hex(&worded.0), "{venue:?}'s mark");
        assert_eq!(
            read(&worded, <Pair<Pair<V, S>, F> as Get<((Venue, Symbol), f64)>>::get),
            Ok(typed)
        );
    }
    for venue in ["nosuchvenue", ""] {
        let refused =
            read(&mark_of(venue), <Pair<Pair<V, S>, F> as Get<((Venue, Symbol), f64)>>::get);
        assert!(refused.is_err(), "{venue:?}'s mark");
    }

    // ...and its POSITION key, `(venue, symbol, side)`, the same way
    type Row = Pair<super::fields::Tup3<V, S, Ty>, Ty>;
    type Worded = ((Symbol, Symbol, PositionSide), PositionEntry);
    type Typed = ((Venue, Symbol, PositionSide), PositionEntry);
    let entry = PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() };
    let position_of = |venue: &str| {
        let row: Worded = ((Symbol::new(venue), Symbol::new("BTCUSDT"), PositionSide::Long), entry);
        encode(&|w| <Row as Put<Worded>>::put(&row, w))
    };
    for venue in [Venue::Binance, Venue::Sim, Venue::User] {
        let typed: Typed = ((venue, Symbol::new("BTCUSDT"), PositionSide::Long), entry);
        let worded = position_of(venue.word());
        let mine = encode(&|w| <Row as Put<Typed>>::put(&typed, w));
        assert_eq!(hex(&mine.0), hex(&worded.0), "{venue:?}'s position");
        assert_eq!(read(&worded, <Row as Get<Typed>>::get), Ok(typed));
    }
    for venue in ["nosuchvenue", ""] {
        assert!(
            read(&position_of(venue), <Row as Get<Typed>>::get).is_err(),
            "{venue:?}'s position"
        );
    }
}

/// One row K1 widened with a trailing cancel cause (SPEC_NO_TEXT §1), `at(cause)` its value (`None`: the row without
/// one, `Unstated` for a cancel), `pinned` each cause's bytes in it:
/// - each writes its pinned bytes (the cause its code alone, `VenueUnknown`'s too: its words are in a WARN line alone)
///   and reads back;
/// - a code this build does not know (`99`, a later build's) reads as `unknown`.
fn cause_widened<X: JournalCodec + PartialEq + std::fmt::Debug>(
    label: &str,
    at: impl Fn(Option<CancelCause>) -> X,
    pinned: &[(CancelCause, &str)],
    unknown: X,
) {
    let keys = table();
    let read = |bytes: &[u8], dict: &SegmentDictionary| {
        let mut r = Dec { sessions: Some(&*keys), ..Dec::new(bytes, dict) };
        let back = X::get_coded(&mut r).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        assert_eq!(r.at, bytes.len(), "{label}: the read ends where the row does");
        back
    };
    for (cause, pin) in pinned {
        let value = at(Some(*cause));
        let (mut bytes, mut dict) = (Vec::new(), SegmentDictionary::default());
        value
            .put_coded(&mut Enc { out: &mut bytes, dict: &mut dict, sessions: Some(&*keys) })
            .expect("encodes");
        assert_eq!(hex(&bytes), *pin, "{label}: {cause:?}'s bytes");
        assert_eq!(read(&bytes, &dict), value, "{label}: {cause:?}'s round trip");
        // the cause is the row's last byte: a later build's code in its place
        *bytes.last_mut().expect("a byte") = 99;
        assert_eq!(read(&bytes, &dict), unknown, "{label}: a later code");
    }
}

/// **A cancel's cause, K1's trailing position, reads both ways** ([`cause_widened`]): `OrderCanceled`'s position 6,
/// written absent while `Unstated`, and `ExecutionReport`'s position 15, absent on every report that is not a
/// cancel's. A cause is one byte: `n` one up, the bitmap's bit, `len` one up and the code. No cancel journals words
/// (format 42's step, SPEC_NO_TEXT §5): `reason`'s bit is clear on each.
#[test]
fn a_cancel_cause_reads_both_ways() {
    let oci = key("MyLimit-3");
    let canceled = |cause: Option<CancelCause>| OrderCanceled {
        order_client_id: oci,
        timestamp: 7,
        error: None,
        cause: cause.unwrap_or(CancelCause::Unstated),
        filled_qty: None,
    };
    cause_widened(
        "OrderCanceled",
        canceled,
        &[
            (CancelCause::User, "0f074502094d794c696d69742d330e01"),
            (CancelCause::Node, "0f074502094d794c696d69742d330e17"),
            (CancelCause::VenueUnknown, "0f074502094d794c696d69742d330e18"),
        ],
        canceled(None),
    );

    let report = |cancel_cause| ExecutionReport {
        caused_by_sequence: 41,
        at_ms: 7,
        ownership: ExecutionOwnership::Foreign,
        account: Some(AccountLabel::Default),
        venue: Some(Venue::Binance),
        symbol: "BTCUSDT".into(),
        order_client_id: oci,
        venue_order_id: Some("5002".into()),
        mount_id: Some("m1".into()),
        strategy_code: None,
        order: None,
        fill: None,
        commission_correction: None,
        error: None,
        cancel_cause,
    };
    cause_widened(
        "ExecutionReport",
        report,
        &[
            (CancelCause::User, "1b10ff81290e0100010102094d794c696d69742d3304353030320201"),
            (CancelCause::VenueUnknown, "1b10ff81290e0100010102094d794c696d69742d3304353030320218"),
        ],
        report(Some(CancelCause::Unstated)),
    );
}

/// **A cancel's venue-stated filled quantity, format 47's position 7, reads both ways** (`crate::format`'s
/// `CANCEL_FILLED_VERSION`): a cancel stating none writes the v46 row byte for byte (the pin above), which reads back
/// stating none; one stating `5` round-trips, and a reader of the v46 row (seven positions) reads it to its end with
/// every other field as written, the count skipped.
#[test]
fn a_cancel_stating_its_filled_quantity_reads_both_ways() {
    let keys = table();
    let cancel = |filled_qty| OrderCanceled {
        order_client_id: key("MyLimit-3"),
        timestamp: 7,
        error: None,
        cause: CancelCause::User,
        filled_qty,
    };
    let write = |value: &OrderCanceled| {
        let (mut bytes, mut dict) = (Vec::new(), SegmentDictionary::default());
        value
            .put_coded(&mut Enc { out: &mut bytes, dict: &mut dict, sessions: Some(&*keys) })
            .expect("encodes");
        (bytes, dict)
    };
    let (v46, dict) = write(&cancel(None));
    assert_eq!(hex(&v46), "0f074502094d794c696d69742d330e01", "a cancel stating none: the v46 row");
    let mut r = Dec { sessions: Some(&*keys), ..Dec::new(&v46, &dict) };
    assert_eq!(OrderCanceled::get_coded(&mut r).expect("reads"), cancel(None));

    let (v47, dict) = write(&cancel(Some(5.0)));
    let mut r = Dec { sessions: Some(&*keys), ..Dec::new(&v47, &dict) };
    assert_eq!(OrderCanceled::get_coded(&mut r).expect("reads"), cancel(Some(5.0)));
    assert_eq!(r.at, v47.len(), "the read ends where the row does");

    // the v46 build's read of the same row: its seven positions, the eighth skipped to the row's end
    use super::fields::{B, N, Txt};
    use super::tables::Cause;
    use super::wire::get_row;
    type V46 = (
        OrderIdKey,
        compact_str::CompactString,
        i64,
        bool,
        Option<compact_str::CompactString>,
        Option<vike_errors::NestedError>,
        CancelCause,
    );
    let v46_read = |r: &mut Dec<'_>| -> CodecResult<V46> {
        Ok(get_row!(r; O, Txt, I, B, Opt<N>, Opt<Ty>, Cause))
    };
    let mut r = Dec { sessions: Some(&*keys), ..Dec::new(&v47, &dict) };
    let (order_client_id, _, timestamp, _, _, error, cause) =
        v46_read(&mut r).expect("a v46 reader reads it");
    assert_eq!(r.at, v47.len(), "and ends where the row does");
    assert_eq!(
        OrderCanceled { order_client_id, timestamp, error, cause, filled_qty: None },
        cancel(None),
        "every field as written"
    );
}

// ---- SPEC_NO_TEXT §3 (G1–G7) and §5 (format 42): no words on a refusal record ---------------------------------------

/// G1–G7's bytes, one row per example of SPEC_NO_TEXT §3.2: `(label, the row a build before G wrote, the row this
/// build writes)`. ⚠ A change here is a FORMAT change. The `before` row is what a journal written until G holds: this
/// build READS it (offline; the boot refuses a journal before format 42) with its words dropped ([`no_text_row`]).
const NO_TEXT_ROWS: &[(&str, &str, &str)] = &[
    // NO-TEXT-TABLE
    // G1: a plain denial is its oci, its timestamp and its denial's code (`15`: positions 0, 2 and 4), 35 bytes → 16
    (
        "G1 plain denial",
        "22063f02094d794c696d69742d330668616c7465640e01010a0201e04f52cc2c759f62",
        "0f061502094d794c696d69742d330e01",
    ),
    // its error kept (two floats, `35`: positions 0, 2, 4 and 5); the `len` one byte again, 141 bytes → 46
    (
        "G1 cash oversell",
        "8b01063f02094d794c696d69742d335c612073706f74206163636f756e742063616e6e6f742073656c6c206d6f7265207468616e20697420686f6c64733a2069742068617320302e352c20746869732073656c6c7320312e32353b206e6f7468696e67207761732073656e740e011a1d02033e0467c48d3efb1c0202000000000000e03f02000000000000f43f",
        "2d063502094d794c696d69742d330e1a1d02033e0467c48d3efb1c0202000000000000e03f02000000000000f43f",
    ),
    // a denial written with words and no error reads with its denial's code: the plain denial's row
    (
        "G1 denial with no error reads its denial's code",
        "17061f02094d794c696d69742d330668616c7465640e0101",
        "0f061502094d794c696d69742d330e01",
    ),
    (
        "G2 plain modify denial",
        "27063f02094d794c696d69742d330b7265647563652d6f6e6c790e01030a02017337018e27404b49",
        "0f061502094d794c696d69742d330e03",
    ),
    (
        "G3 cancel refused",
        "45051f02094d794c696d69742d332a7468652076656e7565207265667573656420746865206f726465723a20756e6b6e6f776e206f726465720e010a020111c411e86e76fc19",
        "19051502094d794c696d69742d330e0a020111c411e86e76fc19",
    ),
    (
        "G4 venue refusal",
        "5e063702094d794c696d69742d33437468652076656e7565207265667573656420746865206f726465723a202d32303130204163636f756e742068617320696e73756666696369656e742062616c616e63650e010a020111c411e86e76fc19",
        "19062502094d794c696d69742d330e0a020111c411e86e76fc19",
    ),
    // G5: `Refused` (`16`) and its error, no words and no id
    (
        "G5 refused after taking",
        "54077702094d794c696d69742d33387468652076656e7565207265667573656420746865206f726465723a2072656a6563746564206166746572206974207761732074616b656e0e010a020111c411e86e76fc1916",
        "1a076502094d794c696d69742d330e0a020111c411e86e76fc1916",
    ),
    (
        "G5 post-only",
        "35074f02094d794c696d69742d3325706f73742d6f6e6c793a20776f756c6420686176652074616b656e206c69717569646974790e08",
        "0f074502094d794c696d69742d330e08",
    ),
    (
        "G5 user",
        "1c074702094d794c696d69742d330c43616e63656c4279557365720e01",
        "0f074502094d794c696d69742d330e01",
    ),
    // the venue said nothing: the same bytes as before G
    (
        "G5 venue said nothing",
        "0f074502094d794c696d69742d330e03",
        "0f074502094d794c696d69742d330e03",
    ),
    // words this build does not map: its cause alone (format 42), the words in a WARN line
    (
        "G5 venue words",
        "1b074702094d794c696d69742d330b43616e63656c427958797a0e18",
        "0f074502094d794c696d69742d330e18",
    ),
    // G6: positions 4 and 5 cleared (`ff` → `cf`)
    (
        "G6 denied repeat",
        "200dff1f01010201030668616c746564030a120401040a0201e04f52cc2c759f62",
        "180dcf1f01010201030a120301040a0201e04f52cc2c759f62",
    ),
    // G7: position 13 cleared (`a1` → `81`, `61` → `41`)
    (
        "G7 user cancel report",
        "2810ffa1290e0000010102094d794c696d69742d330435303032020c43616e63656c42795573657201",
        "1b10ff81290e0000010102094d794c696d69742d3304353030320201",
    ),
    (
        "G7 refusal report",
        "5010ff61290e0000010102094d794c696d69742d330435303032022a7468652076656e7565207265667573656420746865206f726465723a20756e6b6e6f776e206f726465720a020111c411e86e76fc19",
        "2510ff41290e0000010102094d794c696d69742d330435303032020a020111c411e86e76fc19",
    ),
];

/// One row of [`NO_TEXT_ROWS`]: `value` as this build holds it (no words), and `old_put` the row's writer before G,
/// handed `value` and the words (`reason`, `refusal_id`) its producer then wrote beside it:
/// - `old_put` writes the pinned `before` row, and this build reads it back as `value` (an old record still reads,
///   offline, its words dropped);
/// - this build writes the pinned `after` row, which reads back as `value`.
///
/// Returns the drift as table lines, empty when both rows are as pinned.
fn no_text_row<X: JournalCodec + PartialEq + std::fmt::Debug>(
    label: &str,
    value: &X,
    (reason, refusal_id): (&str, Option<&str>),
    old_put: impl Fn(&X, &str, &Option<&str>, &mut Enc<'_>) -> CodecResult<()>,
) -> Vec<String> {
    let keys = table();
    let write = |put: &dyn Fn(&mut Enc<'_>) -> CodecResult<()>| {
        let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
        put(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*keys) })
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
        (out, dict)
    };
    let read = |bytes: &[u8], dict: &SegmentDictionary| {
        let mut r = Dec { sessions: Some(&*keys), ..Dec::new(bytes, dict) };
        let back = X::get_coded(&mut r).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        assert_eq!(r.at, bytes.len(), "{label}: the read ends where the row does");
        back
    };
    let (before, before_dict) = write(&|w| old_put(value, reason, &refusal_id, w));
    assert_eq!(
        &read(&before, &before_dict),
        value,
        "{label}: the row before G reads, its words dropped"
    );
    let (after, after_dict) = write(&|w| value.put_coded(w));
    assert_eq!(&read(&after, &after_dict), value, "{label}: this build's row reads back");
    let pinned = NO_TEXT_ROWS.iter().find(|(l, _, _)| *l == label);
    if pinned.is_some_and(|(_, b, a)| *b == hex(&before) && *a == hex(&after)) {
        return Vec::new();
    }
    vec![format!("    (\"{label}\", \"{}\", \"{}\"),", hex(&before), hex(&after))]
}

/// **A refusal record journals no words** (SPEC_NO_TEXT §3, G1–G7, and §5, format 42): `reason`, `refusal_id` and a
/// cancel's `post_only_would_cross` are gone, their positions written absent; a plain denial's error, its denial's own
/// code, is absent too and read back from the denial (the owner's Q6), as is a denial's written with no error. Every
/// row a build before G wrote reads back with its words dropped (the owner's Q1). No position moved.
#[test]
fn a_refusal_record_journals_no_words() {
    use super::fields::{B, C4, M, N, OptRef, Txt, U};
    use super::tables::{Cause, Lenient};
    use super::wire::put_row;
    use vike_model::RefusalOrder;
    use vike_risk::RefusalExecutionRisk;
    let oci = key("MyLimit-3");
    let plain =
        |denial: RefusalOrderDenial| Some(vike_errors::NestedError::new(denial.error_code()));
    let refused = || Some(vike_errors::NestedError::new(RefusalOrder::VenueRefused.error_code()));
    let mut drift = Vec::new();

    // G1, G2: the gate's denials, `[0 oci, 1 reason, 2 ts, 3 refusal_id, 4 denial, 5 error]`
    let old_denied =
        |v: &OrderDenied, reason: &str, id: &Option<&str>, w: &mut Enc<'_>| -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
                Lenient<RefusalOrderDenial> => &v.denial, Opt<Ty> => &v.error,
            );
            Ok(())
        };
    let denied = |denial, error| OrderDenied {
        order_client_id: oci,
        timestamp: 7,
        denial: Some(denial),
        error,
    };
    let halted = RefusalOrderDenial::Halted;
    drift.extend(no_text_row(
        "G1 plain denial",
        &denied(halted, plain(halted)),
        ("halted", Some("order.risk.halted")),
        old_denied,
    ));
    let oversell = RefusalExecutionRisk::CashOversell { free: 0.5, qty: 1.25 };
    let oversold = || Some(vike_errors::NestedError::new(oversell.code()));
    drift.extend(no_text_row(
        "G1 cash oversell",
        &denied(RefusalOrderDenial::CashOversell, oversold()),
        (oversell.to_string().as_str(), Some("execution.risk.cash_oversell")),
        old_denied,
    ));
    // a row before G with words and no error: it reads with its denial's code
    let old_denied_no_error = |v: &OrderDenied,
                               reason: &str,
                               id: &Option<&str>,
                               w: &mut Enc<'_>|
     -> CodecResult<()> {
        put_row!(w;
            O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
            Lenient<RefusalOrderDenial> => &v.denial, Opt<Ty> => &None::<vike_errors::NestedError>,
        );
        Ok(())
    };
    drift.extend(no_text_row(
        "G1 denial with no error reads its denial's code",
        &denied(halted, plain(halted)),
        ("halted", Some("order.risk.halted")),
        old_denied_no_error,
    ));
    let modify = OrderModifyRejected {
        order_client_id: oci,
        timestamp: 7,
        denial: Some(RefusalOrderDenial::ReduceOnly),
        error: plain(RefusalOrderDenial::ReduceOnly),
    };
    drift.extend(no_text_row(
        "G2 plain modify denial",
        &modify,
        ("reduce-only", Some("order.risk.reduce_only")),
        |v: &OrderModifyRejected,
         reason: &str,
         id: &Option<&str>,
         w: &mut Enc<'_>|
         -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
                Lenient<RefusalOrderDenial> => &v.denial, Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));

    // G3, G4: the venue's refusals
    drift.extend(no_text_row(
        "G3 cancel refused",
        &OrderCancelRejected { order_client_id: oci, timestamp: 7, error: refused() },
        ("the venue refused the order: unknown order", Some("order.venue_refused")),
        |v: &OrderCancelRejected,
         reason: &str,
         id: &Option<&str>,
         w: &mut Enc<'_>|
         -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
                Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));
    drift.extend(no_text_row(
        "G4 venue refusal",
        &OrderRejected { order_client_id: oci, timestamp: 7, cause: None, error: refused() },
        (
            "the venue refused the order: -2010 Account has insufficient balance",
            Some("order.venue_refused"),
        ),
        |v: &OrderRejected, reason: &str, id: &Option<&str>, w: &mut Enc<'_>| -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, Lenient<RejectCause> => &v.cause,
                OptRef<N> => id, Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));

    // G5: the cancels, `[0 oci, 1 reason, 2 ts, 3 post_only_would_cross, 4 refusal_id, 5 error, 6 cause]`; a post-only
    // cancel wrote its flag
    let old_canceled =
        |v: &OrderCanceled, reason: &str, id: &Option<&str>, w: &mut Enc<'_>| -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp,
                B => &(v.cause == CancelCause::PostOnly), OptRef<N> => id, Opt<Ty> => &v.error,
                Cause => &v.cause,
            );
            Ok(())
        };
    let canceled = |error, cause| OrderCanceled {
        order_client_id: oci,
        timestamp: 7,
        error,
        cause,
        filled_qty: None,
    };
    drift.extend(no_text_row(
        "G5 refused after taking",
        &canceled(refused(), CancelCause::Refused),
        ("the venue refused the order: rejected after it was taken", Some("order.venue_refused")),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 post-only",
        &canceled(None, CancelCause::PostOnly),
        ("post-only: would have taken liquidity", None),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 user",
        &canceled(None, CancelCause::User),
        ("CancelByUser", None),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 venue said nothing",
        &canceled(None, CancelCause::Venue),
        ("", None),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 venue words",
        &canceled(None, CancelCause::VenueUnknown),
        ("CancelByXyz", None),
        old_canceled,
    ));

    // G6: a streak of denials, `refusal_id` 4 and `reason` 5 beside `error` 12
    drift.extend(no_text_row(
        "G6 denied repeat",
        &JournalDeniedRepeat {
            mount_id: "m1".into(),
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: -1,
            count: 3,
            first_ms: 5,
            last_ms: 9,
            order_client_id_session: "deadbeef".into(),
            reserved_from: 1,
            reserved_to: 4,
            error: plain(halted),
        },
        ("halted", Some("order.risk.halted")),
        |v: &JournalDeniedRepeat,
         reason: &str,
         id: &Option<&str>,
         w: &mut Enc<'_>|
         -> CodecResult<()> {
            put_row!(w;
                M => &v.mount_id, V => &v.venue, S => &v.symbol, I => &v.side, OptRef<N> => id,
                Txt => reason, U => &v.count, I => &v.first_ms, I => &v.last_ms,
                N => &v.order_client_id_session, U => &v.reserved_from, U => &v.reserved_to,
                Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));

    // G7: the execution report, `reason` 13 beside `error` 14 and `cancel_cause` 15
    let report = |error, cancel_cause| ExecutionReport {
        caused_by_sequence: 41,
        at_ms: 7,
        ownership: ExecutionOwnership::Ours,
        account: Some(AccountLabel::Default),
        venue: Some(Venue::Binance),
        symbol: "BTCUSDT".into(),
        order_client_id: oci,
        venue_order_id: Some("5002".into()),
        mount_id: Some("m1".into()),
        strategy_code: None,
        order: None,
        fill: None,
        commission_correction: None,
        error,
        cancel_cause,
    };
    let old_report = |v: &ExecutionReport,
                      reason: &str,
                      _: &Option<&str>,
                      w: &mut Enc<'_>|
     -> CodecResult<()> {
        put_row!(w;
            U => &v.caused_by_sequence, I => &v.at_ms, Ty => &v.ownership, Opt<A> => &v.account,
            Opt<V> => &v.venue, S => &v.symbol, O => &v.order_client_id, Opt<Txt> => &v.venue_order_id,
            Opt<M> => &v.mount_id, Opt<C4> => &v.strategy_code, Opt<Ty> => &v.order, Opt<Ty> => &v.fill,
            Opt<Ty> => &v.commission_correction, OptRef<Txt> => &Some(reason), Opt<Ty> => &v.error,
            Opt<Cause> => &v.cancel_cause,
        );
        Ok(())
    };
    drift.extend(no_text_row(
        "G7 user cancel report",
        &report(None, Some(CancelCause::User)),
        ("CancelByUser", None),
        old_report,
    ));
    drift.extend(no_text_row(
        "G7 refusal report",
        &report(refused(), None),
        ("the venue refused the order: unknown order", None),
        old_report,
    ));
    assert!(drift.is_empty(), "the rows moved; the table they are now:\n{}", drift.join("\n"));
}

/// **An error's bytes are pinned**: its row `{ id: H8, params: List<Ty> }`, each param its code (0 int, 1 uint, 2
/// float, 3 venue, 4 text, 5 a carried error's row) and its value, a roster venue its code. ⚠ A change here is a
/// FORMAT change; a seventh kind needs a format step (an older build stops on a code it does not know).
#[test]
fn an_error_writes_these_bytes_and_reads_back() {
    let code = error_0319();
    let bytes = coded(&code);
    let pinned = [
        "290203",
        "0100000000000000",
        "06",
        "0009",
        "0107",
        "02000000000000f83f",
        "0301",
        "040178",
        "05",
        "0a0201",
        "0200000000000000",
    ];
    assert_eq!(hex(&bytes), pinned.concat());
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&bytes, &empty);
    assert_eq!(vike_errors::ErrorCode::get_coded(&mut r), Ok(code));
    assert_eq!(r.at, bytes.len());
}

/// **An error's typed kinds are codes 7..=11, format 45** (`crate::format`'s `TYPED_PARAM_VERSION`, lazy), each
/// written as the journal writes that identity elsewhere: 7 a symbol id `S`, 8 an account `R` (its venue's code and its
/// label id), 9 a mount id `M`, 10 an order `O`, 11 an enum value, its vocabulary number then its code (bytes pinned);
/// a venue keeps code 3 and its code (pinned, the bytes format 39 wrote for a roster venue's word). No name is in the
/// record's payload: each is in the segment's dictionary frame, once. The record reads back equal, and its words
/// render as the text they replace (`vike-errors`' renderer, the vocabularies `vike-model` teaches).
#[test]
fn an_errors_typed_kinds_write_numbers_and_read_back() {
    use vike_errors::{EnumCode, ErrorCode, ErrorId, ParamValue};
    assert_eq!(hex(&coded(&ParamValue::Enum(EnumCode(3, 1)))), "0b0301");
    assert_eq!(hex(&coded(&ParamValue::Venue(vike_model::Venue::Bybit.code()))), "0302");
    let typed = ErrorCode::of(
        ErrorId(1),
        [
            ParamValue::symbol("BTCUSDT.P"),
            ParamValue::account("bybit#DEMO"),
            ParamValue::mount("mount-one"),
            ParamValue::order("c1"),
            ParamValue::Enum(EnumCode(1, 3)),
            ParamValue::Venue(vike_model::Venue::Bybit.code()),
        ],
    );
    let record = JournalRecord::Command {
        sequence: 1,
        now_ms: 2,
        message: Ingest::Event(Event::OrderRejected(vike_model::events::OrderRejected {
            order_client_id: key("c1"),
            timestamp: 3,
            cause: None,
            error: Some(vike_errors::NestedError::new(typed)),
        })),
    };
    round_trip(&record);
    let (frame, payload) = write(&record, &mut SegmentDictionary::default());
    let holds = |bytes: &[u8], word: &str| bytes.windows(word.len()).any(|w| w == word.as_bytes());
    for word in ["BTCUSDT.P", "DEMO", "mount-one"] {
        assert!(!holds(&payload, word), "{word} is not in the payload");
        assert!(holds(&frame, word), "{word} is in the dictionary frame");
    }
    vike_model::teach_param_vocabularies();
    let names = ["symbol", "account", "mount", "order", "order_type", "venue"];
    assert_eq!(
        vike_errors::render_template(
            "{symbol} {account} {mount} {order:?} {order_type} {venue}",
            &names,
            typed.params()
        )
        .as_deref(),
        Some("BTCUSDT.P bybit#DEMO mount-one \"c1\" stop_limit bybit")
    );
}

/// A param written as raw bytes: what no writer of this build writes inside a list (a list), for the reader's refusal.
struct RawParam(Vec<u8>);

impl JournalCodec for RawParam {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        w.raw(&self.0);
        Ok(())
    }
    fn get_coded(_: &mut Dec<'_>) -> CodecResult<Self> {
        Err(CodecError::Refused)
    }
}

/// **An error's list param is code 6, format 43** (`crate::format`'s `LIST_VERSION`, lazy): the row `[0 items
/// List<Ty>, 1 more B]`, each item a param of codes 0..5, the bytes pinned; it reads back, a sub-note item holding a
/// list of its own included; the reader refuses a list of `MAX_LIST_ITEMS` + 1 items, and a list item before it reads
/// it. ⚠ A change here is a FORMAT change. A build of format 42 knows codes 0..5 alone and reads code 6 as
/// `UnknownCode`, which ends the segment at that frame: hence the stamp.
#[test]
fn a_list_param_writes_these_bytes_and_a_reader_refuses_its_abuse() {
    use super::fields::B;
    use super::wire::put_row;
    use vike_errors::{ErrorCode, ErrorId, MAX_LIST_ITEMS, ParamValue};
    let list = |items: &[ParamValue], more| ParamValue::list(items, more).expect("a list");
    let code =
        ErrorCode::of(ErrorId(1), [list(&[ParamValue::Uint(7), ParamValue::text("x")], true)]);
    let bytes = coded(&code);
    let pinned = ["150203", "0100000000000000", "01", "06", "080203", "02", "0107", "040178"];
    assert_eq!(hex(&bytes), pinned.concat());
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&bytes, &empty);
    assert_eq!(ErrorCode::get_coded(&mut r), Ok(code));
    assert_eq!(r.at, bytes.len());
    let param = coded(&code.params()[0]);
    assert_eq!(param[0], 6, "code 6: past the 0..=5 a build of format 42 reads");

    let note = ErrorCode::of(ErrorId(2), [list(&[ParamValue::Int(-3)], false)]);
    let nested =
        ErrorCode::of(ErrorId(1), [list(&[ParamValue::error(note)], false), list(&[], false)]);
    let bytes = coded(&nested);
    assert_eq!(
        ErrorCode::get_coded(&mut Dec::new(&bytes, &empty)),
        Ok(nested),
        "a list in a sub-note"
    );

    let read_param = |bytes: &[u8]| ParamValue::get_coded(&mut Dec::new(bytes, &empty));
    let past = [ParamValue::Uint(1); MAX_LIST_ITEMS + 1];
    let mut too_many = varint(6);
    too_many.extend(row_bytes(|w| {
        put_row!(w; List<Ty> => &past[..], B => &false);
        Ok(())
    }));
    assert_eq!(read_param(&too_many), Err(CodecError::Refused), "MAX_LIST_ITEMS + 1 items");
    let inner = RawParam(coded(&list(&[ParamValue::Uint(1)], false)));
    let mut list_in_list = varint(6);
    list_in_list.extend(row_bytes(|w| {
        put_row!(w; List<Ty> => std::slice::from_ref(&inner), B => &false);
        Ok(())
    }));
    assert_eq!(read_param(&list_in_list), Err(CodecError::Refused), "a list item");
}

/// **An error nested past `MAX_ERROR_DEPTH` is refused both ways**: the writer refuses it, and a payload that holds
/// one (written here around a code the writer takes) is refused before the read recurses further.
#[test]
fn an_error_nested_past_its_depth_is_refused_both_ways() {
    use super::fields::H8;
    use vike_errors::{ErrorCode, ErrorId, MAX_ERROR_DEPTH, ParamValue};
    let nested = |levels: usize| {
        (1..levels).fold(ErrorCode::of(ErrorId(1), []), |inner, _| {
            ErrorCode::of(ErrorId(1), [ParamValue::error(inner)])
        })
    };
    let deepest = nested(MAX_ERROR_DEPTH);
    assert_eq!(deepest.depth(), MAX_ERROR_DEPTH);
    let bytes = coded(&deepest);
    let empty = SegmentDictionary::default();
    let read = vike_errors::ErrorCode::get_coded(&mut Dec::new(&bytes, &empty));
    assert_eq!(read, Ok(deepest));

    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let refused = nested(MAX_ERROR_DEPTH + 1).put_coded(&mut Enc {
        out: &mut out,
        dict: &mut dict,
        sessions: None,
    });
    assert_eq!(refused.err(), Some(CodecError::Refused), "the writer");

    let params = vec![ParamValue::error(deepest)];
    let too_deep = row_bytes(|w| {
        super::wire::put_row!(w; H8 => &1u64, List<Ty> => &params);
        Ok(())
    });
    let read = vike_errors::ErrorCode::get_coded(&mut Dec::new(&too_deep, &empty));
    assert_eq!(read.err(), Some(CodecError::Refused), "the reader");
}

// ---- B8: a moment timeout's series and inputs, typed -----------------------------------------------------------------

/// The `MomentTimeout` golden row BEFORE B8 (format 39 as written until 2026-12-12): its dictionary frame (the Name
/// word `binance:BTCUSDT.P:1m`, id 1) and its payload (`bybit`, close 2, `missing` that one word, cause superseded).
const MOMENT_BEFORE_B8: (&str, &str) =
    ("c1ff0105011462696e616e63653a425443555344542e503a316d", "c10c030207040f0204010101");

/// **B8: a `MomentTimeout` a build before it wrote reads into the typed lists, and a build before it reads the new
/// row.** Each word of `missing` that `SeriesKey`'s text door reads, split at its first and its last `:` (a lane's
/// symbol holds one), is a series; any other (an input's name, a word naming an unknown venue or interval) is an input
/// with the empty mount. The new row writes `missing` absent, so an older reader skips positions 4 and 5 and reads
/// the list empty.
#[test]
fn a_moment_timeout_from_before_b8_reads_its_words_into_series_and_inputs() {
    use super::fields::N;
    use super::wire::{get_row, put_row};
    let series = |venue, symbol: &str, interval| SeriesKey {
        instrument: InstrumentKey::new(venue, symbol),
        interval: BarInterval::from_word(interval).expect("an interval word"),
    };
    let names = |inputs: &[(MountId, compact_str::CompactString)]| -> Vec<(String, String)> {
        inputs.iter().map(|(m, n)| (m.name().to_owned(), n.to_string())).collect()
    };

    // the pinned row
    let mut dict = SegmentDictionary::default();
    apply_dictionary_frame(&unhex(MOMENT_BEFORE_B8.0), &mut dict).expect("the frame applies");
    let JournalRecord::MomentTimeout { venue, close_ms, series: s, inputs, cause, .. } =
        decode_record(&unhex(MOMENT_BEFORE_B8.1), &dict, None).expect("the old row reads")
    else {
        panic!("a moment timeout")
    };
    assert_eq!((venue, close_ms, cause), (Venue::Bybit, 2, MomentTimeoutCause::Superseded));
    assert_eq!(s, [series(Venue::Binance, "BTCUSDT.P", "1m")]);
    assert!(inputs.is_empty());

    // every kind of word an older build wrote there
    let words: Vec<String> = [
        "sim:user-mine:USDT-USD:1h",
        "vix",
        "nosuchvenue:X:1m",
        "sim:BTCUSDT:nosuch",
        "sim:BTCUSDT:4h",
    ]
    .map(String::from)
    .to_vec();
    let (mut payload, mut dict) = (vec![0xc1, 12, 5, 0], SegmentDictionary::default());
    let old_row = |w: &mut Enc<'_>| -> CodecResult<()> {
        put_row!(w;
            V => &Venue::Sim, I => &3_600_000i64, List<N> => &words, Ty => &MomentTimeoutCause::Deadline,
        );
        Ok(())
    };
    old_row(&mut Enc { out: &mut payload, dict: &mut dict, sessions: None }).expect("encodes");
    let JournalRecord::MomentTimeout { series: s, inputs, .. } =
        decode_record(&payload, &dict, None).expect("the old row reads")
    else {
        panic!("a moment timeout")
    };
    assert_eq!(
        s,
        [series(Venue::Sim, "user-mine:USDT-USD", "1h"), series(Venue::Sim, "BTCUSDT", "4h")]
    );
    let empty = |n: &str| (String::new(), n.to_owned());
    assert_eq!(
        names(&inputs),
        [empty("vix"), empty("nosuchvenue:X:1m"), empty("sim:BTCUSDT:nosuch")]
    );

    // the new row: `missing` absent; a build before B8 reads the list empty and skips the rest
    let record = JournalRecord::MomentTimeout {
        sequence: 5,
        now_ms: 0,
        venue: Venue::Sim,
        close_ms: 3_600_000,
        series: vec![series(Venue::Sim, "BTCUSDT", "4h")],
        inputs: vec![(MountId::new("reads"), "vix".into())],
        cause: MomentTimeoutCause::Deadline,
    };
    let mut dict = SegmentDictionary::default();
    let (_, payload) = write(&record, &mut dict);
    let row = &payload[4..];
    let old_reader =
        |r: &mut Dec<'_>| -> CodecResult<(String, i64, Vec<String>, MomentTimeoutCause)> {
            Ok(get_row!(r; V, I, List<N>, Ty))
        };
    let mut r = Dec::new(row, &dict);
    let read = old_reader(&mut r).expect("an older build reads the new row");
    assert_eq!(read, ("sim".to_owned(), 3_600_000, Vec::new(), MomentTimeoutCause::Deadline));
    assert_eq!(r.at, row.len(), "it skips the positions it does not know");
}

// ---- B6b: an engine snapshot's stand-in, typed (format 40) ----------------------------------------------------------

/// A `Snapshot` as format 39 wrote it until 2026-12-12 (taken from that build; a `Snapshot` carries its own dictionary,
/// so it has no dictionary frame). Its five engines are the ones `vike_execution`'s
/// `a_stand_in_hashes_as_the_word_a_build_before_format_40_wrote` pins: the no-account placeholder (on `user`, symbol
/// empty), sim's default account, `sim#ALT`, `sim#ALT` stopped and binance's default account stopped. Each stand-in's
/// account is its WORD at position 18 (`0` and a Name word: `no-account#stopped`, `sim#ALT#stopped`,
/// `binance#stopped`), each row's `n` is 30, and its hash is the five's `state_hash` then.
const SNAPSHOT_STAND_INS_39: &str = concat!(
    "c101298080dfc5db6607020104555344540502126e6f2d6163636f756e742373746f70706564010307425443555344540304",
    "03414c5405050f73696d23414c542373746f7070656405060f62696e616e63652373746f7070656405070864656164626565",
    "66b601110f000105201e65020400fe01010004150000000f12610000fe01000000000000f03f0000021f1e67020000ff0103",
    "010004150000000f12610000ff01000000000000f03f00221e67020400ff0103010004150000000f12610000ff0100000000",
    "0000f03f00ff0104211e67020400ff0103010004150000000f12610000ff01000000000000f03f0000051f1e670204000103",
    "010004150000000e1261000001000000000000f03f000006070900497e1198ad3e9bbd",
);

/// [`SNAPSHOT_STAND_INS_39`] as this build writes it again (format 40): each stand-in's account TYPED at position 18
/// (venue code and label, as every other engine's), its flag at the new position 30 (a bitmap bit, no byte), every
/// row's `n` 31; the three Name words left the record's dictionary (285 bytes before, 230 now). The `Snapshot` row's
/// own `n` is 20 since the account rules' peaks took position 17, a flatten's takes position 18 (format 48) and the
/// cancel-first modifies position 19 (all absent here: no byte, the bitmap's size unmoved).
/// Every engine row's `n` is 32 since journal format 49 (position 31, the modify-chain members, absent here), and each
/// engine's account row's `n` is 20 since what its venue balance paid for took position 18 (absent at 0.0) and what
/// the venue holds less of a paid long took position 19 (absent while empty).
const SNAPSHOT_STAND_INS_40: &str = concat!(
    "c101298080dfc5db66040201045553445401020742544355534454030303414c540504086465616462656566b801140f0001",
    "05212065020440fe01010004150000000f14610000fe01000000000000f03f00fe01001f2067020000ff0102010004150000",
    "000f14610000ff01000000000000f03f00222067020400ff0102010004150000000f14610000ff01000000000000f03f00ff",
    "0103222067020440ff0102010004150000000f14610000ff01000000000000f03f00ff01031f206702044001020100041500",
    "00000e1461000001000000000000f03f000100040900497e1198ad3e9bbd",
);

/// **B6b: a `Snapshot` from before format 40 reads each stand-in's WORD into its account and the flag, and the hash it
/// recorded still fences it**: the engines read back re-hash to that hash. Written again, the record is
/// [`SNAPSHOT_STAND_INS_40`] and reads back the same engines.
#[test]
fn a_snapshot_from_before_format_40_reads_its_stand_ins_and_its_hash_fences() {
    let record = decode_record(&unhex(SNAPSHOT_STAND_INS_39), &SegmentDictionary::default(), None)
        .expect("the format 39 record reads");
    let JournalRecord::Snapshot { engines, hash, mount_pnl_peaks, takes, modifies, .. } = &record
    else {
        panic!("a Snapshot")
    };
    // a row of 17 positions, from before the account rules' peaks (position 17): it reads no peak, and no modify
    assert!(mount_pnl_peaks.is_empty(), "a Snapshot from before the field reads no peak");
    assert!(takes.is_empty(), "nor a flatten's take (position 18, format 48)");
    assert!(modifies.is_empty(), "a Snapshot from before the field reads no modify");
    let user = AccountRef::sole_account_of(Venue::User);
    let alt = AccountRef::from_word("sim#ALT").expect("a key");
    let binance = AccountRef::sole_account_of(Venue::Binance);
    let read: Vec<_> = engines.iter().map(|e| (e.venue, e.route_key, e.stand_in)).collect();
    assert_eq!(
        read,
        [
            (Venue::User, Some(user), true),
            (Venue::Sim, None, false),
            (Venue::Sim, Some(alt), false),
            (Venue::Sim, Some(alt), true),
            (Venue::Binance, Some(binance), true),
        ]
    );
    let words: Vec<_> = engines.iter().map(|e| e.route_word()).collect();
    let words: Vec<_> = words.iter().map(Option::as_deref).collect();
    assert_eq!(
        words,
        [
            Some("no-account#stopped"),
            None,
            Some("sim#ALT"),
            Some("sim#ALT#stopped"),
            Some("binance#stopped")
        ]
    );
    assert_eq!(*hash, 13_662_582_809_860_079_177, "the hash format 39 recorded");
    // in that build's words for a trade's charge (journal format 50): the replay of such a journal fences on it
    let before = vike_execution::state_hash_before_commission_names(engines);
    assert_eq!(before, *hash, "it fences the engines read back");
    assert_ne!(vike_execution::state_hash(engines), *hash, "this build's words hash another value");

    let (frame, payload) = write(&record, &mut SegmentDictionary::default());
    assert!(frame.is_empty());
    assert_eq!(hex(&payload), SNAPSHOT_STAND_INS_40, "format 40's bytes of the same record");
    assert!(!payload.windows(8).any(|w| w == b"#stopped"), "no stand-in is a word any more");
    round_trip(&record);
}

// format 44's rows (the strings audit's J20..J22), beside these tests' helpers
#[path = "codec_format_44_tests.rs"]
mod codec_format_44_tests;

/// How many times each codec file names a TEXT kind (`Txt`, text kept verbatim; `Blob`, a self-describing msgpack
/// value whose keys and variant names are words), outside comments: the owner's rule is that the journal carries
/// typed NUMBERS (a code, a dictionary id), text only where a person or a venue said it (a label, a tag, a path, a
/// venue's order id, a retired position written absent). Today's: user text (labels, tags, the strategy file's path),
/// a venue's order id, the retired words of format 42 and of a chaser's stop (format 46: its stop is typed now), an
/// error's text param (`ParamValue::Text`), a rebalance's notes, a law's stop on a state that did not read (the
/// decoder's words, an iceberg's and a chaser's), and a law's or a re-tune's document the rows do not state.
const TEXT_KIND_MENTIONS: &[(&str, &str, usize)] = &[
    ("rows.rs", "Txt", 32),
    ("rows.rs", "Blob", 2),
    ("records.rs", "Txt", 4),
    ("records.rs", "Blob", 0),
    ("laws.rs", "Txt", 8),
    ("laws.rs", "Blob", 4),
    ("enums.rs", "Txt", 7),
    ("enums.rs", "Blob", 3),
];

/// **A new text position of the typed codec is seen** ([`TEXT_KIND_MENTIONS`]): a field coded `Txt` or `Blob` where a
/// code or a dictionary kind would do puts words in the journal on every record that carries it. A count that rises
/// is a new text position (give it a code, or re-pin it here with its reason); one that falls is a fix: re-pin it.
#[test]
fn every_text_position_of_the_typed_codec_is_counted() {
    let files = [
        ("rows.rs", include_str!("codec/rows.rs")),
        ("records.rs", include_str!("codec/records.rs")),
        ("laws.rs", include_str!("codec/laws.rs")),
        ("enums.rs", include_str!("codec/enums.rs")),
    ];
    let mentions = |source: &str, kind: &str| -> usize {
        source
            .lines()
            .map(|line| line.trim())
            .filter(|line| !line.starts_with("//") && !line.starts_with("use "))
            .map(|line| {
                let code = line.split("//").next().unwrap_or("");
                code.match_indices(kind)
                    .filter(|&(at, _)| {
                        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
                        !code[..at].chars().next_back().is_some_and(word)
                            && !code[at + kind.len()..].chars().next().is_some_and(word)
                    })
                    .count()
            })
            .sum()
    };
    let found: Vec<(&str, &str, usize)> = files
        .iter()
        .flat_map(|&(file, source)| {
            ["Txt", "Blob"].map(|kind| (file, kind, mentions(source, kind)))
        })
        .collect();
    assert_eq!(
        found, TEXT_KIND_MENTIONS,
        "a text position of the journal's typed codec came or went: a value written as words where a code or a \
         dictionary id would do needs the owner's yes (a format change); re-pin a fix with its new count"
    );
}
