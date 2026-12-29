//! The typed payload's tests (journal format 39, decision 0316):
//! - every record kind, generated, round-trips: the value reads back equal (its named msgpack, the format-34 bytes,
//!   is byte-identical) and writes back byte for byte;
//! - golden bytes pin one record of every kind and every code table;
//! - each fallback (a venue off the roster, a route word that does not re-render, both trade-id shapes, a digest
//!   that is not hex, an order type this build does not know, an order client id we did not mint) reads back exact;
//! - a dictionary that disagrees is refused, never guessed: an undefined id, a rebind, a gap, a wrong kind, a
//!   `Snapshot`'s own id against the segment's;
//! - the codec refuses exactly what the core never journals (`vike_execution::Command::journaled_never`, every `Command`
//!   variant drawn), and a row a later build widened still reads.

use proptest::prelude::*;
use vike_execution::recon::ReconcileMode;
use vike_execution::{BalanceMode, Command, Ingest};
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef, parse_wire_account};
use vike_model::events::{CancelCause, Event, LiquiditySide, PositionSide, RejectCause, TradeId};
use vike_model::orders::ExecutionOwnership;
use vike_model::orders::client_id::{OrderIdKey, OrderIdKeyParts};
use vike_model::{
    AccountTier, Asset, ContingencyType, MarginMode, MountId, NotionalKind, OrderClientId,
    OrderPegAnchor, OrderReleasePriceSide, OrderStatus, OrderStrategyId, OrderType,
    ReconcileDivergenceKind, RefusalOrderDenial, TimeInForce, TradingState, TriggerBy, Venue,
};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

use super::dictionary::SegmentDictionary;
use super::fields::{Get, JournalCodec, O, Put};
use super::records::{
    apply_dictionary_frame, decode_frame, decode_record, encode_dictionary_frame, encode_record,
    record_head,
};
use super::wire::{CodecError, CodecResult, Dec, Enc};
use super::{fields, records, tables, wire};
use crate::record::{JournalRecord, MomentTimeoutCause};
use crate::testutil::named;
use record_values::{execution_report, record_of, snapshot};
use values::{
    COMMAND_CODES, EVENT_CODES, INGEST_CODES, INTENT_CODES, command_of, event_of, ingest_of,
    intent_of,
};

#[path = "codec_tests/edges.rs"]
#[cfg(test)]
mod edges;
#[path = "codec_tests/errors.rs"]
#[cfg(test)]
mod errors;
#[path = "codec_tests/golden.rs"]
#[cfg(test)]
mod golden;
#[path = "codec_tests/journal_text.rs"]
#[cfg(test)]
mod journal_text;
#[path = "codec_tests/no_text.rs"]
#[cfg(test)]
mod no_text;
#[path = "codec_tests/record_values.rs"]
#[cfg(test)]
mod record_values;
#[path = "codec_tests/steps.rs"]
#[cfg(test)]
mod steps;
#[path = "codec_tests/text_pins.rs"]
#[cfg(test)]
mod text_pins;
#[path = "codec_tests/values.rs"]
#[cfg(test)]
mod values;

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
const CANCEL_CAUSE: [(CancelCause, u64); 27] = [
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
    (CancelCause::Rebalance, 27),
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
const DENIAL: [(&str, u64); 59] = [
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
    ("order.risk.mount_holds_share", 53),
    ("order.risk.mount_unmounting", 54),
    ("order.risk.over_open_positions", 55),
    ("order.risk.over_open_long", 56),
    ("order.risk.over_open_short", 57),
    ("order.risk.warming_up", 58),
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
        vike_order_sessions::test_support::key(self.oid().as_str())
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

// ---- the checks ----------------------------------------------------------------------------------------------------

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
            matches!(
                decode_frame(&frame, &mut reader, crate::codec::wire::DecKeys::Table(&*table())),
                Ok(None)
            ),
            "the dictionary frame reads as no record"
        );
    }
    let back = decode_frame(&payload, &mut reader, crate::codec::wire::DecKeys::Table(&*table()))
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
    vike_order_sessions::test_support::in_table(|| serde_json::to_value(record))
        .expect("json")
        .as_object()
        .and_then(|o| o.values().next())
        .and_then(|v| v.get("now_ms"))
        .and_then(serde_json::Value::as_i64)
        .expect("every record has now_ms")
}

/// The record kinds a typed segment holds, by code (11, `SharedCloseTimeout`, is retired).
const RECORD_CODES: [u8; 19] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

/// `value` through codec `C` into a fresh table, read back through the table it built (its order keys the test
/// table's).
fn through<C: Put<X> + Get<X>, X>(value: &X) -> (Vec<u8>, X) {
    let (mut out, mut dict, keys) = (Vec::new(), SegmentDictionary::default(), table());
    C::put(value, &mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&keys) })
        .expect("encodes");
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&out, &dict) };
    let back = C::get(&mut r).expect("decodes");
    assert_eq!(r.at, out.len(), "the read ends where the write did");
    (out, back)
}

/// The bytes one row `put` writes, its words into a fresh table (as [`coded`]'s).
fn row_bytes(put: impl FnOnce(&mut Enc<'_>) -> CodecResult<()>) -> Vec<u8> {
    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let sessions = table();
    put(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*sessions) }).expect("encodes");
    out
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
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
                e.chain_members = g.list(|g| (g.key(), g.key()));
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
            prop_assert!(decode_record(&payload[..end], &reader, crate::codec::wire::DecKeys::Table(&*table())).is_err(), "a prefix of {end} bytes read as a record");
        }
        let mut damaged = payload.clone();
        let i = at.index(damaged.len());
        damaged[i] = byte;
        let _ = decode_record(&damaged, &reader, crate::codec::wire::DecKeys::Table(&*table()));
    }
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
    let sessions =
        keyed.map(|table| table as &dyn vike_model::orders::client_id::OrderSessionsRender);
    let w = &mut Enc { out: &mut out, dict: &mut dict, sessions };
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
    as_keys.keys = crate::codec::wire::DecKeys::Table(theirs);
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
