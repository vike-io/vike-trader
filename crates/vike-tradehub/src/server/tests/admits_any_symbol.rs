//! The control door lets an order name ANY symbol of its exchange (decision 0173): bybit, binance, aster,
//! okx, hyperliquid, deribit, alpaca, ctrader, oanda, ig, ibkr, dukascopy and fxcm admit the symbol into the
//! account's engine and place the order on it. Every venue but polymarket reads the symbol by its USER name through
//! the venue's kept row (decision 0290: `EURUSD`, `BTCUSDT.P`, `AAPL`, `US500.CFD`, in any case; the venue's own
//! spelling is its bridge's), and then (deribit: a perpetual, dated future or USDC option of the engine's own money model only;
//! alpaca: an equity or a crypto pair; ctrader: only a forex pair or a
//! CFD of a measured class (metals, indices, oil and commodities, crypto) quoted in the deposit currency
//! passes the gatewayhub's facts; oanda: an instrument whose quote currency is the account's, which the gatewayhub's facts
//! enforce; ig: an epic whose facts the gatewayhub admits for a measured type only;
//! dukascopy: a currency or metal pair quoted in the engine's money; fxcm: a pair, or another instrument its kept
//! list carries, admitted by its class; polymarket: an outcome TOKEN id or a market
//! name the facts source resolves to one, on an engine mounted on no symbol, whose rows are
//! `server/tests/outcome_token_door.rs`'s); every refusal names its cause.
//!
//! Two layers. The PLAN (`plan_submit_symbol`) is a pure function of the published block and a
//! facts source, so each rule has a row. The END-TO-END tests drive `accept_command` into a REAL
//! core over a scripted venue client: the order reaches the venue client on the symbol the operator
//! named, snapped on THAT symbol's grid, and its fill folds into THAT symbol's position.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_gatewayhub_client::trade::SymbolPropertiesRequestError;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::control::{ControlLimits, ControlLimitsConfig, accept_command};
use crate::server::symbol_admission::{
    AccountReadiness, SymbolAdmitter,
    lane_twin::lane_addressed,
    plan::{SymbolPlan, plan_submit_symbol},
    preview_words::submit_symbol_refusal,
    price_wait::PriceWait,
};
use vike_catalog::{SYMBOL_RULES, VenueSymbolRule, door_symbol, door_user_symbol};
use vike_execution::{Account, BalanceMode, Engine, ExecutionClient, SymbolAdmission};
use vike_model::events::Event;
use vike_model::{AccountTier, OrderRequest, RiskLimits, SymbolGrid};
use vike_risk::RiskGate;
use vike_tradehub_client::wire::{CommandWire, OrderRequestWire};

/// The venues whose adapter signs on the ORDER's symbol.
const ADMITS: [&str; 14] = [
    "binance",
    "bybit",
    "aster",
    "okx",
    "hyperliquid",
    "deribit",
    "alpaca",
    "ctrader",
    "oanda",
    "ig",
    "ibkr",
    "dukascopy",
    "fxcm",
    "polymarket",
];
/// The venues whose adapter still signs the MOUNTED symbol whatever the order names (none today:
/// deribit's was the last row).
const MOUNTED_ONLY: [&str; 0] = [];
/// The venues whose adapter reads the order's own symbol and whose engine judges it soundly enough (none today:
/// oanda's was one until it became `Admits`, and polymarket's, the last, with the outcome-token door).
const PER_ORDER: [&str; 0] = [];
/// The venues whose adapter reads the order's own symbol but whose engine cannot judge a foreign one (none
/// today: fxcm's was the last, until its price lane).
const PER_ORDER_UNSAFE: [&str; 0] = [];

fn submit(venue: &str, symbol: &str, account: Option<&str>) -> CommandWire {
    CommandWire::Submit(OrderRequestWire {
        order_client_id: "c-1".into(),
        venue: venue.into(),
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: "limit".into(),
        price: Some(1.0),
        trigger_price: None,
        reduce_only: false,
        account: account.map(str::to_string),
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    })
}

fn market(venue: &str, symbol: &str, reduce_only: bool) -> CommandWire {
    let CommandWire::Submit(mut req) = submit(venue, symbol, None) else { unreachable!() };
    req.order_type = "market".into();
    req.price = None;
    req.reduce_only = reduce_only;
    CommandWire::Submit(req)
}

/// A published engine block: a real account (`demo`) unless the test says otherwise.
fn engine(route_key: &str, symbol: &str) -> vike_execution::VenueBlock {
    vike_execution::VenueBlock {
        venue: vike_execution::testing::account_key(route_key).venue,
        route_key: vike_execution::testing::account_key(route_key),
        symbol: symbol.into(),
        tier: Some(AccountTier::Demo),
        ..Default::default()
    }
}

/// What the table answers a price ask with.
#[derive(Clone, Copy)]
enum Price {
    /// A price is already here.
    Ready,
    /// A price is already here, at this value (an FX epic is not near `Ready`'s 3000).
    At(f64),
    /// Subscribed, nothing yet.
    Pending,
    /// Subscribed, nothing yet, and the lane says its venue stream is in a gap (`lane_verdict`).
    Down,
    /// No feed can be had.
    Failing,
}

/// A facts source over a fixed table `(venue, symbol) -> (tick, lot)`; records what it was asked.
struct Table {
    rows: Vec<(&'static str, &'static str, Option<f64>, Option<f64>)>,
    asked: Mutex<Vec<String>>,
    price: Price,
    /// Whether the account runs with an account-wide exposure ceiling.
    capped: bool,
    /// Every price ask, release and admitted note, in order: `price:SYM:subscribe|peek`,
    /// `release:SYM`, `admitted:SYM`.
    events: Mutex<Vec<String>>,
    /// What `refresh` answers (a stale admission, once).
    refresh: Mutex<Option<SymbolAdmission>>,
    /// Every `hold_lane` ask, as `route key/symbol` (decision 0197: the engine's own symbol is being ordered in).
    holds: Mutex<Vec<String>>,
    waits: bool,
    /// The symbols whose facts say INVERSE (an amount counted in US dollars): deribit's coin-margined
    /// perpetuals. Every other row answers the default, linear.
    inverse: Vec<&'static str>,
    /// The venues this node holds NO price watcher for (`price_source` refuses them).
    unpriced: Vec<&'static str>,
    /// The route keys the watcher says are DERIVED lane twins that run (the evidence a live engine needs).
    derived: Vec<&'static str>,
    /// The leverage the exchange was SEEN holding for every admitted symbol (`confirmed_leverage`); `None` =
    /// nothing confirmed (a refusal at the venue, an older gatewayhub).
    confirm: Option<f64>,
    /// The minimum notional every row's grid carries.
    min_notional: Option<f64>,
    /// When the price the table answers was made (`price_made_ms`); `None` = not known.
    made: Option<i64>,
}

impl Table {
    fn eth() -> Self {
        Table {
            inverse: vec!["ETHUSD.P", "SOLUSD.P", "BTCUSD_260327", "BTCUSD.P", "BTCUSD_261225"],
            rows: vec![
                ("deribit", "ETHUSD.P", Some(0.05), Some(1.0)),
                ("deribit", "SOLUSD.P", Some(0.01), Some(1.0)),
                ("deribit", "BTCUSD_260327", Some(2.5), Some(10.0)),
                ("deribit", "BTCUSDC_260327", Some(2.5), Some(0.0001)),
                ("deribit", "ETH_USDC-27MAR26-2500-C", Some(0.2), Some(0.1)),
                ("deribit", "XRP_USDC-27MAR26-2d5-C", Some(0.0005), Some(1000.0)),
                ("deribit", "ETHUSDC.P", Some(0.01), Some(0.0001)),
                ("deribit", "BTCUSDC.P", Some(0.1), Some(0.0001)),
                ("bybit", "ETHUSDT", Some(0.01), Some(0.01)),
                ("bybit", "ETHUSDT.P", Some(0.01), Some(0.01)),
                // decision 0231's classes: a dated linear future, a spot pair and two coin-margined contracts
                ("bybit", "ETHUSDT_261127", Some(0.05), Some(0.01)),
                ("bybit", "DOGEUSDT", Some(0.00001), Some(0.1)),
                ("bybit", "BTCUSD.P", Some(0.5), Some(1.0)),
                ("bybit", "BTCUSD_261225", Some(0.5), Some(1.0)),
                // a coin-margined contract of ANOTHER coin (decision 0258's one settle coin per engine)
                ("bybit", "ETHUSD.P", Some(0.05), Some(1.0)),
                ("binance", "ETHUSDT", Some(0.01), Some(0.0001)),
                ("binance", "ETHUSDT.P", Some(0.01), Some(0.001)),
                // a USDC-settled linear perpetual (decision 0258's one settle coin, linear engines included)
                ("binance", "BTCUSDC.P", Some(0.1), Some(0.001)),
                ("aster", "ETHUSDT.P", Some(0.01), Some(0.001)),
                ("aster", "ETHUSDT", Some(0.01), Some(0.0001)),
                // two listed instruments whose facts state no tick, and no lot
                ("bybit", "XRPUSDT.P", None, Some(0.01)),
                ("bybit", "DOGEUSDT.P", Some(0.01), None),
                ("okx", "ETHUSDT.P", Some(0.01), Some(0.001)),
                ("okx", "ETHUSDT", Some(0.01), Some(0.00000001)),
                ("okx", "ETHUSDT_261225", Some(0.01), Some(0.01)),
                ("hyperliquid", "KPEPEUSDC.P", Some(0.001), Some(0.01)),
                ("hyperliquid", "HYPEUSDC", Some(0.001), Some(0.01)),
                ("hyperliquid", "XYZ:TSLAUSDC.P", Some(0.01), Some(0.001)),
                ("alpaca", "MSFT", Some(0.01), Some(1.0)),
                ("alpaca", "BRK.B", Some(0.01), Some(1.0)),
                ("alpaca", "BTCUSD", Some(1.0), Some(0.000000001)),
                ("ctrader", "GBPUSD", Some(0.00001), Some(0.01)),
                ("ctrader", "US500.CFD", Some(0.01), Some(1.0)),
                ("oanda", "GBPUSD", Some(0.00001), Some(1.0)),
                ("oanda", "AUDUSD", Some(0.00001), Some(1.0)),
                ("oanda", "US500.CFD", Some(0.1), Some(0.1)),
                ("ig", "GBPUSD", Some(0.0001), Some(0.1)),
                ("ig", "AUDUSD", Some(0.0001), Some(0.1)),
                ("ibkr", "MSFT", Some(0.01), Some(1.0)),
                ("ibkr", "TSLA", Some(0.01), Some(1.0)),
                ("dukascopy", "GBPUSD", Some(0.00001), Some(1000.0)),
                ("dukascopy", "XAUUSD", Some(0.001), Some(1000.0)),
                ("dukascopy", "EURGBP", Some(0.00001), Some(1000.0)),
                ("fxcm", "GBPUSD", Some(0.00001), Some(1000.0)),
                ("fxcm", "AUDUSD", Some(0.00001), Some(1000.0)),
            ],
            asked: Mutex::new(Vec::new()),
            price: Price::Ready,
            capped: true,
            events: Mutex::new(Vec::new()),
            refresh: Mutex::new(None),
            holds: Mutex::new(Vec::new()),
            waits: true,
            unpriced: Vec::new(),
            derived: Vec::new(),
            confirm: None,
            min_notional: None,
            made: None,
        }
    }
    /// The exchange confirms it holds `leverage` for every symbol admitted here.
    fn confirming(mut self, leverage: f64) -> Self {
        self.confirm = Some(leverage);
        self
    }
    fn with_price(mut self, price: Price) -> Self {
        self.price = price;
        self
    }
    /// This source's watcher says these route keys are the lane twins it derived and runs.
    fn deriving(mut self, route_keys: &[&'static str]) -> Self {
        self.derived = route_keys.to_vec();
        self
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
    fn uncapped(mut self) -> Self {
        self.capped = false;
        self
    }
    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
    fn holds(&self) -> Vec<String> {
        self.holds.lock().unwrap().clone()
    }
}

impl SymbolAdmitter for Table {
    fn hold_lane(&self, route_key: vike_model::accounts::account_keys::AccountRef, symbol: &str) {
        self.holds.lock().unwrap().push(format!("{route_key}/{symbol}"));
    }

    fn price_source(&self, venue: Venue) -> Result<(), String> {
        let venue = venue.word();
        if self.unpriced.contains(&venue) {
            return Err(format!("this node runs no price feed for {venue}"));
        }
        Ok(())
    }

    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let venue = route_key.venue.word();
        self.asked.lock().unwrap().push(format!("{route_key}/{symbol}"));
        let Some((_, _, tick, lot)) =
            self.rows.iter().find(|(v, s, _, _)| *v == venue && *s == symbol)
        else {
            return Err(SymbolPropertiesRequestError::Refused(format!(
                "{venue}: no instrument {symbol} in the venue's instrument list"
            )));
        };
        let contract_value = if self.inverse.contains(&symbol) {
            Some(vike_model::ContractValue::inverse(1.0))
        } else if venue == "ig" {
            // ig's facts always carry the epic's contract size (an FX mini contract is 10,000 units).
            Some(vike_model::ContractValue::linear(10_000.0))
        } else {
            None
        };
        Ok(SymbolAdmission {
            route_key,
            symbol: symbol.into(),
            grid: SymbolGrid {
                tick_size: *tick,
                lot_size: *lot,
                min_notional: self.min_notional,
                ..SymbolGrid::default()
            },
            contract_value,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: None,
            quote_rate: None,
            rate_as_of_ms: None,
            initial_margin_requirement: None,
            release: false,
            margin_mode: None,
        })
    }

    fn price(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
        subscribe: bool,
    ) -> Result<Option<f64>, String> {
        let venue = route_key.venue.word();
        let mode = if subscribe { "subscribe" } else { "peek" };
        self.events.lock().unwrap().push(format!("price:{symbol}:{mode}"));
        match self.price {
            Price::Ready => Ok(Some(3000.0)),
            Price::At(px) => Ok(Some(px)),
            Price::Pending | Price::Down => Ok(None),
            Price::Failing => Err(format!("{venue} has no price feed for {symbol}")),
        }
    }

    fn lane_verdict(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Option<String> {
        let venue = route_key.venue.word();
        matches!(self.price, Price::Down)
            .then(|| format!("its price stream is DOWN ({venue}'s stream is in a gap)"))
    }

    fn price_made_ms(&self, _: Venue, _: &str, _: f64) -> Option<i64> {
        self.made
    }

    fn admitted(&self, _: vike_model::accounts::account_keys::AccountRef, symbol: &str) {
        self.events.lock().unwrap().push(format!("admitted:{symbol}"));
    }

    fn release(&self, _: vike_model::accounts::account_keys::AccountRef, symbol: &str) {
        self.events.lock().unwrap().push(format!("release:{symbol}"));
    }

    fn release_requested(&self, _: vike_model::accounts::account_keys::AccountRef, symbol: &str) {
        self.events.lock().unwrap().push(format!("release_requested:{symbol}"));
    }

    fn refresh(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Option<SymbolAdmission> {
        self.refresh.lock().unwrap().take()
    }

    fn waits(&self) -> bool {
        self.waits
    }

    fn confirmed_leverage(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Option<f64> {
        self.confirm
    }
}

impl AccountReadiness for Table {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }

    fn exposure_cap_armed(&self, _: vike_model::accounts::account_keys::AccountRef) -> bool {
        self.capped
    }

    fn derived_lane_twin(&self, route_key: vike_model::accounts::account_keys::AccountRef) -> bool {
        self.derived.contains(&route_key.word().as_str())
    }
}

fn placed(plan: SymbolPlan) -> (String, Option<Box<SymbolAdmission>>) {
    match plan {
        SymbolPlan::Place { symbol, admit, .. } => (symbol, admit),
        other => panic!("expected a placement, got {other:?}"),
    }
}

pub(super) fn refused(plan: SymbolPlan) -> String {
    match plan {
        SymbolPlan::Refuse(why) => why.text,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// An order as the snapshot publishes it, on the plain bybit engine.
fn published(
    order_client_id: &str,
    order_type: vike_model::OrderType,
    price: Option<f64>,
) -> vike_execution::OrderView {
    vike_execution::OrderView {
        data_delay: None,
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: vike_model::Venue::Bybit.into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 0.001,
        order_type,
        price,
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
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
    }
}

/// A published deribit block: the engine mounted on `symbol`, valued INVERSE (an amount of US dollars)
/// when it is a coin-margined perpetual, the default (linear) otherwise.
fn deribit_engine(symbol: &str, inverse: bool) -> vike_execution::VenueBlock {
    valued_engine("deribit", symbol, inverse)
}

/// [`engine`] for `route_key` on `symbol`, its contract valued INVERSE (one unit of the quote money per
/// contract) when `inverse`, the default (linear) otherwise.
fn valued_engine(route_key: &str, symbol: &str, inverse: bool) -> vike_execution::VenueBlock {
    let mut block = engine(route_key, symbol);
    if inverse {
        block.contract_values = Arc::new(indexmap::IndexMap::from([(
            symbol.to_string(),
            vike_model::ContractValue::inverse(1.0),
        )]));
    }
    block
}

// ── the lane twin: ONE account row, TWO engines (binance spot, and its perpetual lane) ─────────────────
//
// A binance account whose row states a margin leverage runs a second engine, `binance#PERP`, over the
// same row and keys (`vike_secrets::AccountRows::with_lane_twins`). The door puts each order on the engine
// of its lane; the plan then admits the symbol into THAT engine exactly as it does for any account.

/// The account an order's address names, as the wire spells it.
fn account_of(cmd: &CommandWire) -> Option<&str> {
    match cmd {
        CommandWire::Submit(req) => req.account.as_deref(),
        other => panic!("not a submit: {other:?}"),
    }
}

/// The two engines of one account row: the default one on the spot lane, the twin on the perpetual one.
fn two_lanes() -> [vike_execution::VenueBlock; 2] {
    [engine("binance", "BTCUSDT"), engine("binance#PERP", "BTCUSDT.P")]
}

/// The same engine as a LIVE (mainnet) account's.
fn live(block: vike_execution::VenueBlock) -> vike_execution::VenueBlock {
    vike_execution::VenueBlock { tier: Some(AccountTier::Live), ..block }
}

// ---------------------------------------------------------------------------------------------
// End to end: accept_command -> command lane -> a REAL core -> a scripted venue client
// ---------------------------------------------------------------------------------------------

/// A venue double that records every order it is handed and answers each with accept + a full fill
/// at the request's price (the shape `vike_execution::testing::TestExecutionClient` has, but with its
/// record shared so the test can read it after the engine owns the client).
struct ScriptedVenue {
    venue: &'static str,
    submitted: Arc<Mutex<Vec<OrderRequest>>>,
    pending: VecDeque<Event>,
    n: u64,
}

impl ExecutionClient for ScriptedVenue {
    type Sessions = OrderSessions;

    fn poll_events(&mut self) -> Option<Event> {
        self.pending.pop_front()
    }
    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.submitted.lock().unwrap().push(request.clone());
        self.n += 1;
        let px = request.price.unwrap_or(1.0);
        let fill = vike_model::events::FillEvent {
            // The fill carries the symbol the ORDER named, as the per-order bridges now do.
            trade_id: vike_model::events::TradeId::prefixed("scripted", self.n),
            order_client_id: request.order_client_id,
            venue: vike_model::Venue::from_word(self.venue).expect("a venue word"),
            symbol: request.symbol.as_str().into(),
            side: request.side,
            last_qty: request.qty,
            last_price: px,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".to_string().into(),
            timestamp: request.timestamp,
            mark_price: Some(px),
            position_side: vike_model::events::PositionSide::Both,
        };
        self.pending.push_back(Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
        }));
        self.pending.push_back(Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: request.order_client_id,
            venue_order_id: Some(format!("v{}", self.n).into()),
            timestamp: request.timestamp,
        }));
        self.pending.push_back(Event::Fill(fill.clone()));
        self.pending.push_back(Event::OrderFilled(vike_model::events::OrderFilled {
            order_client_id: request.order_client_id,
            fill,
            timestamp: request.timestamp,
        }));
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn detach(&mut self) {}
}

pub(super) struct Node {
    pub(super) core: vike_core::CoreHandle,
    pub(super) submitted: Arc<Mutex<Vec<OrderRequest>>>,
    pub(super) limits: ControlLimits,
}

impl Node {
    /// A `demo` engine for `venue` mounted on `symbol`, on BTC's coarse grid (tick 0.1, lot 0.001).
    pub(super) fn start(venue: &'static str, symbol: &str, tier: AccountTier) -> Self {
        Self::start_with(
            vike_model::Venue::from_word(venue).expect("a venue word"),
            symbol,
            tier,
            &[],
        )
    }

    /// [`Self::start`] plus one LABELLED account of the same venue per `labels` entry, each on its own
    /// scripted client (all recording into the one `submitted`), as `make_engine_accounts` builds them:
    /// the venue's canonical id on the `Account`, `venue#LABEL` on the route key.
    fn start_with(venue: Venue, symbol: &str, tier: AccountTier, labels: &[&str]) -> Self {
        Self::start_valued(
            vike_model::Venue::from_word(venue.word()).expect("a venue word"),
            symbol,
            tier,
            labels,
            false,
            None,
            None,
            None,
            None,
        )
    }

    /// [`Self::start`] for an account the node has TOLD its currency (`Engine::set_account_currency`, which
    /// the assembly does for an account that converts a quote currency): the engine admits a symbol quoted in
    /// another currency only then (`account-currency-unset` otherwise).
    pub(super) fn start_anchored(
        venue: Venue,
        symbol: &str,
        tier: AccountTier,
        currency: &'static str,
    ) -> Self {
        Self::start_valued(
            vike_model::Venue::from_word(venue.word()).expect("a venue word"),
            symbol,
            tier,
            &[],
            false,
            None,
            Some(currency),
            None,
            None,
        )
    }

    /// [`Self::start_anchored`] for a ledger in `currency` over a MOUNT quoted in another currency, `mount_currency` (a EUR
    /// account on `EURUSD`, quoted in `USD`): the assembly's declaration of it
    /// (`Engine::declare_mount_quote_currency`, decision 0183's mounted-symbol amendment), no rate yet.
    pub(super) fn start_foreign_mount(
        venue: Venue,
        symbol: &str,
        tier: AccountTier,
        currency: &'static str,
        mount_currency: &'static str,
    ) -> Self {
        Self::start_valued(
            vike_model::Venue::from_word(venue.word()).expect("a venue word"),
            symbol,
            tier,
            &[],
            false,
            None,
            Some(currency),
            Some(mount_currency),
            None,
        )
    }

    /// A deribit-style engine whose mounted symbol is INVERSE (an amount of US dollars), as the mount
    /// reports `BTC-PERPETUAL`'s contract value.
    fn start_inverse(venue: Venue, symbol: &str) -> Self {
        Self::start_valued(
            vike_model::Venue::from_word(venue.word()).expect("a venue word"),
            symbol,
            AccountTier::Demo,
            &[],
            true,
            None,
            None,
            None,
            None,
        )
    }

    /// An engine armed with the buying-power gate at the engine-wide initial margin `initial_margin` (the mount's
    /// `1 / leverage`; `1.0` is its "no leverage unless asked" default), so a position's published
    /// leverage is the margin rate its symbol is held at.
    pub(super) fn start_margined(
        venue: Venue,
        symbol: &str,
        tier: AccountTier,
        initial_margin: f64,
    ) -> Self {
        Self::start_valued(
            vike_model::Venue::from_word(venue.word()).expect("a venue word"),
            symbol,
            tier,
            &[],
            false,
            Some(initial_margin),
            None,
            None,
            None,
        )
    }

    fn start_valued(
        venue: Venue,
        symbol: &str,
        tier: AccountTier,
        labels: &[&str],
        inverse: bool,
        initial_margin: Option<f64>,
        account_ccy: Option<&'static str>,
        mount_currency: Option<&'static str>,
        strategy_factory: Option<vike_core::StrategyFactory>,
    ) -> Self {
        let submitted: Arc<Mutex<Vec<OrderRequest>>> = Arc::default();
        let scripted = |route_key: String| {
            let client = ScriptedVenue {
                venue: venue.word(),
                submitted: Arc::clone(&submitted),
                pending: VecDeque::new(),
                n: 0,
            };
            let limits = RiskLimits {
                tick_size: Some(0.1),
                lot_size: Some(0.001),
                initial_margin_requirement: initial_margin,
                ..RiskLimits::new()
            };
            let mut engine = Engine::new(
                Account::new(
                    1.0,
                    vike_model::Venue::from_word(venue.word()).expect("a venue word"),
                    None,
                    BalanceMode::Delta,
                ),
                RiskGate::new(limits),
                client,
                vike_model::Venue::from_word(venue.word()).expect("a venue word"),
                symbol,
            );
            // The core reads keys in the test table, so a test names an order by `key`.
            engine.share_sessions(vike_order_sessions::test_support::table());
            engine.tier = tier;
            engine.route_key = vike_execution::testing::account_key(&route_key);
            if let Some(currency) = account_ccy {
                engine.set_account_currency(currency).expect("a currency code");
            }
            if let Some(money) = mount_currency {
                engine.declare_mount_quote_currency(money).expect("the mount is declared");
            }
            if inverse {
                engine
                    .account
                    .admit_contract_value(symbol, vike_model::ContractValue::inverse(1.0));
            }
            // As the mount sets it (`assemble_engine`): the venues the door admits fail closed.
            engine.gate.limits.deny_unadmitted_symbols =
                crate::server::symbol_admission::admitting_venues()
                    .iter()
                    .any(|v| v == venue.word());
            engine
        };
        let engine = scripted(venue.word().to_string());
        let extras: Vec<_> =
            labels.iter().map(|l| (10_000.0, scripted(format!("{venue}#{l}")))).collect();
        let clock = Arc::new(AtomicI64::new(0));
        let core = vike_core::spawn_core_multi(
            engine,
            extras,
            vike_core::CoreConfig {
                seed_cash: 10_000.0,
                clock: Box::new(move || clock.fetch_add(1, Ordering::Relaxed)),
                strategy_factory,
                ..vike_core::CoreConfig::default()
            },
        );
        let node = Node {
            core,
            submitted,
            limits: ControlLimits::new(ControlLimitsConfig {
                max_notional: None,
                rate_per_sec: 1e9,
            }),
        };
        node.publish(venue.word());
        node
    }

    /// Wait until the core has published the engine block (the roster the door judges from). A core
    /// with no feed publishes nothing until something happens to it, so a balance report (and a
    /// balance that clears every margin check below) is the something.
    fn publish(&self, venue: &str) {
        self.core
            .event_sender()
            .blocking_send(Event::AccountState(vike_model::events::AccountState {
                venue: vike_model::Venue::from_word(venue).expect("a venue word"),
                balances: vec![(vike_model::Asset::USDT, 1_000_000.0)],
                timestamp: 1,
                route_key: None,
            }))
            .expect("the core is alive");
        let cell = self.core.snapshot_cell();
        wait_until("the engine to publish", || !cell.load().portfolio.venues.is_empty());
    }

    pub(super) fn blocks(&self) -> Vec<vike_execution::VenueBlock> {
        self.core.snapshot_cell().load().portfolio.venues.clone()
    }

    /// One command through the ONE acceptance path, as the TCP surface calls it.
    pub(super) fn send(
        &mut self,
        cmd: CommandWire,
        facts: Option<&dyn SymbolAdmitter>,
    ) -> Result<String, String> {
        let blocks = self.blocks();
        let sink = self.core.command_sink();
        accept_command(
            cmd,
            None,
            &mut self.limits,
            &sink,
            None,
            &[],
            &[],
            &[],
            &blocks,
            &[],
            &[],
            &[],
            facts,
            None,
            None,
        )
        .map(super::control::ControlAcceptReply::into_order_client_id)
        .map_err(|e| e.message())
    }

    /// [`Self::send`] with the published engines and route keys as the roster the TCP door judges from. The
    /// plain `send` hands the gates an EMPTY roster, which every verb but a BRACKET reads as "not published
    /// yet" and lets through; a bracket is refused on an empty roster, so a test of one needs this.
    pub(super) fn send_rostered(
        &mut self,
        cmd: CommandWire,
        facts: Option<&dyn SymbolAdmitter>,
    ) -> Result<String, String> {
        self.send_rostered_reading(cmd, facts, &[])
    }

    /// [`Self::send_rostered`] with the published orders the command names, as the TCP session hands them to the door
    /// (`PublisherHandle::orders_named_by`, through `crate::publish::named_orders`). The plain form hands the gates
    /// NONE, which hid that the give-back of a symbol was never given the orders it judges.
    pub(super) fn send_rostered_published(
        &mut self,
        cmd: CommandWire,
        facts: Option<&dyn SymbolAdmitter>,
    ) -> Result<String, String> {
        let snap = self.core.snapshot_cell().load();
        let sessions = vike_order_sessions::OrderSessions::of_face(&snap.order_sessions);
        let orders = crate::publish::named_orders(&cmd, &snap.orders, &sessions);
        self.send_rostered_reading(cmd, facts, &orders)
    }

    fn send_rostered_reading(
        &mut self,
        cmd: CommandWire,
        facts: Option<&dyn SymbolAdmitter>,
        orders: &[vike_execution::OrderView],
    ) -> Result<String, String> {
        let blocks = self.blocks();
        let route_keys: Vec<vike_model::accounts::account_keys::AccountRef> =
            blocks.iter().map(|b| b.route_key).collect();
        let mut engines: Vec<String> = blocks.iter().map(|b| b.venue.word().to_string()).collect();
        engines.dedup();
        let sink = self.core.command_sink();
        // the rows' keys are the core's table's (the test table), the door's (`ControlLimits::order_sessions`)
        accept_command(
            cmd,
            None,
            &mut self.limits,
            &sink,
            None,
            &engines,
            &route_keys,
            &[],
            &blocks,
            orders,
            &[],
            &[],
            facts,
            None,
            None,
        )
        .map(super::control::ControlAcceptReply::into_order_client_id)
        .map_err(|e| e.message())
    }

    /// The published roster once `route_key`'s block trades `symbol`. The venue client saw the order
    /// ON the core thread, which publishes AFTER the fold (coalesced), so `venue_saw` returning says
    /// nothing about the snapshot: wait for the admission itself, then judge the roster.
    fn blocks_once_trading(
        &self,
        route_key: &str,
        symbol: &str,
    ) -> Vec<vike_execution::VenueBlock> {
        wait_until(&format!("{route_key} to publish {symbol} as traded"), || {
            self.blocks().iter().any(|b| {
                b.route_key == vike_execution::testing::account_key(route_key) && b.trades(symbol)
            })
        });
        self.blocks()
    }

    pub(super) fn venue_saw(&self, order_client_id: &str) -> OrderRequest {
        let found = || {
            self.submitted
                .lock()
                .unwrap()
                .iter()
                .find(|o| o.order_client_id == key(order_client_id))
                .cloned()
        };
        wait_until("the order to reach the venue client", || found().is_some());
        found().unwrap()
    }
}

/// The node's production sink chain for a venue's price feed, over `node`'s core: the core's three lanes
/// behind the price tap, as the feeds wire them (`ibkr_delayed_price_door`, `lane_twin_pricing`).
pub(super) fn production_sink(
    node: &Node,
    tap: &Arc<crate::feeds::price_tap::PriceTap>,
) -> crate::feeds::price_tap::DataClientSinkPriceTap {
    let core = Arc::new(vike_tradehub_core::CoreLaneSink::new(
        node.core.bar_sender(),
        node.core.market_sender(),
        node.core.tick_sender(),
    )) as Arc<dyn vike_data::DataClientSink>;
    crate::feeds::price_tap::DataClientSinkPriceTap::new(core, Arc::clone(tap))
}

/// Wait up to 10 s for `cond` (the money-door suites' bound); the failure names `what`.
pub(super) fn wait_until(what: &str, cond: impl FnMut() -> bool) {
    vike_log::poll::wait_for(Duration::from_secs(10), what, cond);
}

pub(super) fn limit(
    order_client_id: &str,
    venue: &str,
    symbol: &str,
    qty: f64,
    price: f64,
) -> CommandWire {
    let CommandWire::Submit(mut req) = submit(venue, symbol, None) else { unreachable!() };
    req.order_client_id = order_client_id.into();
    req.qty = qty;
    req.price = Some(price);
    CommandWire::Submit(req)
}

/// [`limit`] turned into the reduce-only SELL that closes a long (the money doors' closing leg).
pub(super) fn sell_to_close(
    order_client_id: &str,
    venue: &str,
    symbol: &str,
    qty: f64,
    price: f64,
) -> CommandWire {
    let CommandWire::Submit(mut req) = limit(order_client_id, venue, symbol, qty, price) else {
        unreachable!()
    };
    req.side = -1;
    req.reduce_only = true;
    CommandWire::Submit(req)
}

// ── the lane twin's first order, end to end ─────────────────────────────────────────────────────────
//
// v0.1.78 on the CI box (drill `n078-B1`): the first `.P` order after the twin's hot start printed "sent, but the
// node has not answered within 2s" and left no row, no denial and no audit line. The pump that was to price
// the twin's own symbol was binance's SPOT one, which never delivered a tick for `BTCUSDT.P`
// (`vike_binance::feed::tick`'s `pump_wire`), so the door's hold for the first price could only run out, and
// it ran out after the CLI had stopped listening. These pin the door's half: the hold is bounded and ends in
// a sentence, and the first tick releases the order.

/// The twin's price lane as the node sees it: nothing until the pump's first tick, then that price. Every
/// other answer is the table's. `waits` is whether the door holds an order for the first price (`false` skips the
/// hold).
struct FirstTick {
    table: Table,
    price: Mutex<Option<f64>>,
}

impl FirstTick {
    fn new(waits: bool) -> Self {
        FirstTick { table: Table { waits, ..Table::eth() }, price: Mutex::new(None) }
    }

    /// The pump's first frame lands: the tap now holds a price.
    fn tick(&self, px: f64) {
        *self.price.lock().unwrap() = Some(px);
    }
}

impl SymbolAdmitter for FirstTick {
    fn price_source(&self, venue: Venue) -> Result<(), String> {
        self.table.price_source(venue)
    }

    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let venue = route_key.venue.word();
        // The twin's own symbol: the grid the gatewayhub's look-up answers on its lease, which the door
        // hands the engine as an `AdmitSymbol` that the engine ignores for its mounted symbol.
        if (venue, symbol) == ("binance", "BTCUSDT.P") {
            return Ok(SymbolAdmission {
                route_key,
                symbol: symbol.into(),
                grid: SymbolGrid {
                    tick_size: Some(0.1),
                    lot_size: Some(0.001),
                    ..SymbolGrid::default()
                },
                contract_value: None,
                initial_mark: None,
                initial_mark_ms: None,
                quote_currency: None,
                quote_rate: None,
                rate_as_of_ms: None,
                initial_margin_requirement: None,
                release: false,
                margin_mode: None,
            });
        }
        self.table.admission(route_key, symbol)
    }

    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(*self.price.lock().unwrap())
    }

    fn waits(&self) -> bool {
        self.table.waits
    }
}

impl AccountReadiness for FirstTick {
    fn generation(&self, route_key: vike_model::accounts::account_keys::AccountRef) -> u64 {
        self.table.generation(route_key)
    }

    fn exposure_cap_armed(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
    ) -> bool {
        self.table.exposure_cap_armed(route_key)
    }
}

/// The ceilings a lane-twin test arms on BOTH engines of the account.
#[derive(Clone, Copy, Default)]
pub(super) struct TwinCapabilities {
    pub(super) max_total_exposure: Option<f64>,
    pub(super) max_notional_per_order: Option<f64>,
    pub(super) max_account_exposure: Option<f64>,
}

impl Node {
    /// binance's ONE account running both lanes, as a hot start of the twin leaves it: the default engine on
    /// the spot `BTCUSDT` and the lane twin `binance#PERP` on `BTCUSDT.P`, each on its own scripted client
    /// (all recording into the one `submitted`).
    ///
    /// ⚠ Every `start_lane_twin*` builds its engines by hand with `RiskGate::new`: UNARMED, with no mark floor,
    /// which is NOT the twin production builds. `lane_twin_pricing`'s `assembled::start` is.
    fn start_lane_twin() -> Self {
        Self::start_lane_twin_capped(None)
    }

    /// [`Self::start_lane_twin`] with a per-symbol exposure ceiling on both engines: an order the ceiling
    /// would refuse AT A MARK passes at notional zero where an engine holds none, which is how a test sees
    /// whether the engine is priced.
    pub(super) fn start_lane_twin_capped(max_total_exposure: Option<f64>) -> Self {
        Self::start_lane_twin_tiered(
            AccountTier::Demo,
            TwinCapabilities { max_total_exposure, ..TwinCapabilities::default() },
        )
    }

    /// [`Self::start_lane_twin_capped`] with BOTH engines at `tier` and the three ceilings an operator arms for a
    /// real account (`capabilities`): what a MAINNET twin runs under (`assemble_engine` refuses a live engine without
    /// the first two, and `policy.account_positions_value_max` is the third).
    pub(super) fn start_lane_twin_tiered(
        tier: AccountTier,
        capabilities: TwinCapabilities,
    ) -> Self {
        Self::start_lane_twin_with(tier, capabilities, false)
    }

    /// [`Self::start_lane_twin_tiered`] whose engines went through the boot restore (`restore_runtime_state` of
    /// the snapshot a previous run journaled): the folded money comes back, the MARKS never do (market data is
    /// not journaled), so until the first tick a restored engine holds no price for its own symbol.
    pub(super) fn start_lane_twin_restored(
        tier: AccountTier,
        capabilities: TwinCapabilities,
    ) -> Self {
        Self::start_lane_twin_with(tier, capabilities, true)
    }

    fn start_lane_twin_with(
        tier: AccountTier,
        capabilities: TwinCapabilities,
        restored: bool,
    ) -> Self {
        Self::start_binance_pair(tier, capabilities, restored, "binance#PERP", "BTCUSDT.P")
    }

    /// The default engine on the spot `BTCUSDT` and ONE other engine of the same exchange, `labelled_key` on
    /// `labelled_symbol` (the lane twin above, or any labelled account), each on its own scripted client.
    fn start_binance_pair(
        tier: AccountTier,
        capabilities: TwinCapabilities,
        restored: bool,
        labelled_key: &str,
        labelled_symbol: &str,
    ) -> Self {
        let submitted: Arc<Mutex<Vec<OrderRequest>>> = Arc::default();
        let scripted = |route_key: &str, symbol: &str| {
            let client = ScriptedVenue {
                venue: "binance",
                submitted: Arc::clone(&submitted),
                pending: VecDeque::new(),
                n: 0,
            };
            let limits = RiskLimits {
                tick_size: Some(0.1),
                lot_size: Some(0.001),
                max_total_exposure: capabilities.max_total_exposure,
                max_notional_per_order: capabilities.max_notional_per_order,
                max_account_exposure: capabilities.max_account_exposure,
                ..RiskLimits::new()
            };
            let mut engine = Engine::new(
                Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
                RiskGate::new(limits),
                client,
                Venue::Binance,
                symbol,
            );
            // The core reads keys in the test table, so a test names an order by `key`.
            engine.share_sessions(vike_order_sessions::test_support::table());
            engine.tier = tier;
            engine.route_key = vike_execution::testing::account_key(route_key);
            engine.gate.limits.deny_unadmitted_symbols = true;
            if restored {
                let journaled = engine.snapshot_state();
                engine.restore_runtime_state(&journaled);
            }
            engine
        };
        let clock = Arc::new(AtomicI64::new(0));
        let core = vike_core::spawn_core_multi(
            scripted("binance", "BTCUSDT"),
            vec![(10_000.0, scripted(labelled_key, labelled_symbol))],
            vike_core::CoreConfig {
                seed_cash: 10_000.0,
                clock: Box::new(move || clock.fetch_add(1, Ordering::Relaxed)),
                ..vike_core::CoreConfig::default()
            },
        );
        let node = Node {
            core,
            submitted,
            limits: ControlLimits::new(ControlLimitsConfig {
                max_notional: None,
                rate_per_sec: 1e9,
            }),
        };
        node.publish("binance");
        wait_until("both lanes to publish", || node.blocks().len() == 2);
        node
    }

    /// The pump's first frame for `symbol`, into the core's tick lane (what `DataClientSinkPriceTap` forwards, BEFORE it
    /// records the price the door reads).
    pub(super) fn tick(&self, symbol: &str, bid: f64, ask: f64) {
        self.core
            .tick_sender()
            .quote(vike_execution::QuoteUpdate {
                venue: vike_model::Venue::Binance,
                symbol: symbol.into(),
                quote: vike_marketdata::TickQuote {
                    timestamp: 1,
                    local_timestamp: 0,
                    bid,
                    ask,
                    bid_size: 1.0,
                    ask_size: 1.0,
                    symbol: Default::default(),
                },
                lane: vike_execution::TickLaneNo::NONE,
            })
            .expect("the core is alive");
    }
}

// The lane twin's own symbol is priced in the twin ENGINE: the production sink chain into a real core.
#[cfg(test)]
#[path = "lane_twin_pricing.rs"]
mod lane_twin_pricing;

// A node that is not Active admits no symbol (its commit is a write on the exchange's account).
#[cfg(test)]
#[path = "admission_while_halted.rs"]
mod admission_while_halted;

// Which engine IS the lane twin (tier, the node's word on a real account), and a twin kept up only to be closed.
#[cfg(test)]
#[path = "lane_twin_identity.rs"]
mod lane_twin_identity;

// A venue-scoped command that names no account reaches exactly one account or does not go (decision 0254).
#[cfg(test)]
#[path = "one_account_door.rs"]
mod one_account_door;
#[path = "side_door.rs"]
mod side_door;

// A preview answers what the send will answer, over every wire verb and the shapes of the one-account table.
#[cfg(test)]
#[path = "preview_door.rs"]
mod preview_door;

// What a client's preview says of an order, held to what the door does with it: its guardrail and its lane.
#[cfg(test)]
#[path = "client_door.rs"]
mod client_door;

// The give-back of an admitted symbol (decision 0205): the plan against a published block, and the verb through a real core.
#[cfg(test)]
#[path = "unadmit_door.rs"]
mod unadmit_door;

#[cfg(test)]
mod alpaca;
#[cfg(test)]
mod contract_kind;
#[cfg(test)]
mod ctrader_ig;
#[cfg(test)]
mod dukascopy;
#[cfg(test)]
mod end_to_end;
#[cfg(test)]
mod hyperliquid;
#[cfg(test)]
mod ibkr;
#[cfg(test)]
mod lane_twin;
#[cfg(test)]
mod mount;
#[cfg(test)]
mod okx;
#[cfg(test)]
mod own_symbol;
#[cfg(test)]
mod plan_rows;
#[cfg(test)]
mod price_wait;
#[cfg(test)]
mod venue_classes;
