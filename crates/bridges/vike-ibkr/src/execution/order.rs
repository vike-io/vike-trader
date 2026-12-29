//! Order mapping: vike `OrderRequest` → an `IbkrOrderSpec` (the plain field set the socket backend
//! hands to `ibapi::Order`), plus the typed IB order-status enum with `is_terminal()`/`is_active()`
//! that drives inflight-map cleanup in the event mapper (Task 7). Pure + fixture-tested; no I/O.
//!
//! A kind this bridge builds no IB order for (a word outside the six, a kind on a product IB does not
//! take it for, an auction lifetime on a kind that has none) is REFUSED by [`map_order_request`] in
//! words, never sent: it used to go out as a MARKET order.
//!
//! The wave-2 kinds, in TWS's codes (`https://interactivebrokers.github.io/tws-api/basic_orders.html`,
//! and IBKR's current reference `https://www.ibkrguides.com/traderworkstation/order-types.htm`):
//! - a `take_profit` with no price is `MIT` (the trigger as `auxPrice`), with one `LIT` (the limit as
//!   `lmtPrice`, the trigger as `auxPrice`): vike's if-touched kind is IB's, a buy below the market;
//! - a `market_to_limit` is `MTL`, unpriced (IB: not on `CASH`);
//! - an AUCTION lifetime is two different things at IB: the open is the TIF `OPG` on a `MKT`/`LMT`
//!   (market-on-open, limit-on-open), the close is the ORDER TYPE `MOC`/`LOC` sent `DAY`. IB takes
//!   both on `STK` and `FUT` only (of the products this bridge claims), and limit-on-open on `STK`
//!   only (IB lists it for CFD, STK, OPT, WAR, not FUT: refused on a future until the paper smoke says
//!   otherwise). IB's `AUC` lifetime is the opening auction's `market_to_limit` (`MTL` + TIF `AUC`, the
//!   attributes wave): its remainder rests on as a limit at the auction's price, sent with no `lmtPrice`;
//! - `OrderRequest::display_qty` is IB's `displaySize` (an iceberg's shown slice), a whole number of
//!   units, on a plain limit order only; a display of ZERO is IB's `hidden` (the order shows nothing),
//!   with `displaySize` unset, on a STOCK only (IB applies it to NASDAQ-routed stock orders).
//!
//! The attributes wave (decision 0267; ibapi 5.2.0's `Order` fields, the TWS API's `basic_orders` and
//! `adjustable_stops` pages). Each is set only when the request carries it, so every other order is the one
//! this mapping always built:
//! - `OrderRequest::attributes` on a plain `LMT`: all-or-none is `allOrNone`, sweep-to-fill `sweepToFill` and a
//!   discretionary amount `discretionaryAmt`, the last two on a STOCK only (IB: STK, CFD, WAR; vike has no CFD);
//! - a `trailing_take_profit` is TWS's `TRAIL MIT` (no `limit_offset`), the trail as `auxPrice`, no `lmtPrice`, no
//!   `trailStopPrice`, on a STOCK only (accepted on the paper gateway 2026-11-09,
//!   `tests/ibkr_smokes/ibkr_attributes_smoke.rs`); one WITH a `limit_offset` would be `TRAIL LIT`, which IB refuses
//!   without a starting stop, so it is refused here (the wave-3 bullets below);
//! - `OrderRequest::trail_percent` is `trailingPercent` in place of the `auxPrice` amount, on the trailing codes
//!   built (`TRAIL`, `TRAIL MIT`: both accepted on paper 2026-11-09; ibapi's `TrailBy::Percent`);
//! - `OrderRequest::adjust` is IB's adjustable stop on a `STP`/`STP LMT` ([`IbkrAdjust`]): `triggerPrice` its
//!   level, `adjustedOrderType` `STP`/`STP LMT`/`TRAIL` and the target's prices, `adjustableTrailingUnit` 0
//!   for an amount and 100 for a percent (ibapi: "Live-verified: TWS takes 0 (amount) and 100 (percent), and
//!   rejects 1"). IB's samples attach it to a parent; a standalone one is the smoke's question;
//! - a TIME release (`OrderRequest::release` with no price condition) that reaches the bridge is IB's
//!   `goodAfterTime`: IB holds it (the owner's answer A of 2026-11-08). The core sends one only to an ACCOUNT
//!   whose bridge holds releases (`crate::config::IbkrConfig::native_time_release`, published per account: the
//!   socket yes, the Client Portal no); a release with a price condition is the core's, always, and refused here
//!   as a net;
//! - a `GTD` order's `gtd_expiry` is `goodTillDate`. Both instants go through ONE formatter, [`ibkr_utc`].
//!
//! The wave-3 trailing kinds (the same two references, and `https://interactivebrokers.github.io/tws-api/order_conditions.html`):
//! - a `trailing` is `TRAIL`, its trail (an amount in price, never a percent) as `auxPrice` ("the trailing
//!   amount ... specified in the auxPrice field"), with no `trailStopPrice`: IB starts the stop from the market, as
//!   vike's trailing law does (accepted on the paper gateway 2026-11-09);
//! - a `trailing_limit` would be `TRAIL LIMIT` (the trail as `auxPrice`, `limit_offset` as `lmtPriceOffset`), and it
//!   is REFUSED, as is a `TRAIL LIT`: IB wants their STARTING stop (`trailStopPrice`; paper 2026-11-09: `[321] Please
//!   enter a stop price`, and ibapi 5.2.0's `trailing_stop_limit` takes one), which only a market price gives, and
//!   this bridge has none when it builds the order;
//! - an ACTIVATION (a trailing kind's `trigger_price`) would be IB's price CONDITION on that order
//!   ([`IbkrOrderSpec::activation`], `transport/socket.rs`'s `activation_condition`, built as IB's own sample builds
//!   one), and it is REFUSED: the `TRAIL` sent behind one on the paper gateway 2026-11-09 got no order status in 20 s
//!   while the same `TRAIL` with none was accepted at once. The transport keeps the condition for the run that proves it.
//!
//! The wave-5 `pegged` order (the same references, and the TWS API's
//! `https://interactivebrokers.github.io/tws-api/basic_orders.html` and `.../ibkrats.html`, read 2026-11-08),
//! never a `lmtPrice` (vike's peg states no cap). Of the four [`OrderPegAnchor`]s only `Mid` is built: it is the one IB
//! answered on the paper gateway (2026-11-09, `tests/ibkr_smokes/ibkr_pegged_smoke.rs`). The offset rides `auxPrice` in
//! IB'S sign, where vike's is positive when aggressive:
//! - `Mid` is `PEG MID` ("Buy order price = Midpoint price - offset"): `auxPrice` is the NEGATED offset;
//! - `Market` (`PEG MKT`) is REFUSED: IB held the one sent with no order status for 20 s (its cancel was answered);
//! - `Primary` (`REL`) is REFUSED: the one sent got no answer to its submit or its cancel;
//! - `Best` (`PEG BEST`, IBKR ATS only) is REFUSED: IB's sample and ibapi 5.2.0's `peg_best` state a limit price
//!   (`lmtPrice`), which a vike peg does not name, and the one sent without it got no answer to its submit or its
//!   cancel.
//!
//! The offset reaches this mapping already on the venue's grid, rounded toward the passive side by the exec
//! (`crate::instrument::tick_grid`'s `peg_offset_on_grid`), and a pegged order priced off delayed data never reaches it
//! (`crate::execution::delayed_order`).

use crate::instrument::contract::{IbkrContract, SecType};
use crate::refusals::RefusalIbkrOrder;
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_execution::render_order_key;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderPegAnchor, OrderRequest, OrderStopAdjustTo, OrderType, TimeInForce};
use vike_order_sessions::OrderSessions;

/// IB order status, typed (replaces IB's magic status strings). `is_terminal()` drives order client id⇄orderId
/// map removal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OrderStatusKind {
    ApiPending,
    PendingSubmit,
    PendingCancel,
    PreSubmitted,
    Submitted,
    /// A working order with a warning on it (below).
    WarnState,
    ApiCancelled,
    Cancelled,
    Filled,
    Inactive,
}

impl OrderStatusKind {
    /// The ONE classifier of IB's status words, for both backends and both paths.
    ///
    /// Two words name a live order and came to this table on the owner's ruling of 2026-11-07, each read from IBKR's Web API
    /// reference, the "Order Status Value" table
    /// (`https://www.interactivebrokers.com/docs/web-api/v1/endpoints/order-monitoring/order-status-value`):
    /// - `WarnState`: "Order has a specific warning message such as for basket orders." The order works; it carries a warning.
    /// - `PreCancelled`: "a cancellation request has been accepted by the system but ... currently the request is not being
    ///   recognized, due to system, exchange or other issues." The order is not cancelled: it reads as `PendingCancel`.
    ///
    /// Not status words, and so not here: `Sort_By_Time` and the lower-case `pending_submit` family are the same endpoint's
    /// `filters` values, which that page says differ from the field's format.
    ///
    /// ⚠ **A word truly unknown stays `Inactive`, which reads as over** (the owner's ruling of 2026-10-11: an unknown IBKR
    /// status is never resting; it is pinned in `tests/ibkr_reconcile_parse.rs`).
    pub fn from_ibkr(s: &str) -> OrderStatusKind {
        match s {
            "ApiPending" => OrderStatusKind::ApiPending,
            "PendingSubmit" => OrderStatusKind::PendingSubmit,
            "PendingCancel" | "PreCancelled" => OrderStatusKind::PendingCancel,
            "PreSubmitted" => OrderStatusKind::PreSubmitted,
            "Submitted" => OrderStatusKind::Submitted,
            "WarnState" => OrderStatusKind::WarnState,
            "ApiCancelled" | "ApiCanceled" => OrderStatusKind::ApiCancelled,
            "Cancelled" | "Canceled" => OrderStatusKind::Cancelled,
            "Filled" => OrderStatusKind::Filled,
            _ => OrderStatusKind::Inactive,
        }
    }
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            OrderStatusKind::Filled | OrderStatusKind::Cancelled | OrderStatusKind::ApiCancelled
        )
    }
    pub fn is_active(self) -> bool {
        matches!(
            self,
            OrderStatusKind::PreSubmitted
                | OrderStatusKind::Submitted
                | OrderStatusKind::PendingSubmit
                | OrderStatusKind::WarnState
        )
    }
}

/// **An IB order's side, typed**: written as the venue's word ONCE, at the transport (`crate::transport::socket`'s
/// `build_order` as ibapi's `Action`, the Client Portal's order body as [`IbkrSide::as_str`]), and never read back from
/// a word, so no spelling can send a buy as a sell (a word not exactly `BUY` used to go out as SELL). `Default` is the
/// spec's own (a test literal's filler): [`map_order_request`] always states the side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IbkrSide {
    #[default]
    Buy,
    Sell,
}

impl IbkrSide {
    /// The Client Portal's `side` word.
    pub fn as_str(self) -> &'static str {
        match self {
            IbkrSide::Buy => "BUY",
            IbkrSide::Sell => "SELL",
        }
    }
}

/// **An IB order's time in force, typed**: the venue's `tif` word ([`IbkrTif::as_str`]) is written from it ONCE, at
/// the transport, and never read back, so no spelling becomes another lifetime (a word the socket did not list used to
/// go out as DAY). The one word read is the TIF table's ([`IbkrTif::from_wire`]), once, where the order is built; a
/// word it does not name is refused there. `Default` is the spec's own (a test literal's filler).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IbkrTif {
    #[default]
    Gtc,
    Day,
    Ioc,
    Fok,
    Gtd,
    /// The opening auction (market- and limit-on-open).
    Opg,
    /// The opening auction's market-to-limit.
    Auc,
}

impl IbkrTif {
    const ALL: [IbkrTif; 7] = [
        IbkrTif::Gtc,
        IbkrTif::Day,
        IbkrTif::Ioc,
        IbkrTif::Fok,
        IbkrTif::Gtd,
        IbkrTif::Opg,
        IbkrTif::Auc,
    ];

    /// IB's `tif` word, the socket's and the Client Portal's alike.
    pub fn as_str(self) -> &'static str {
        match self {
            IbkrTif::Gtc => "GTC",
            IbkrTif::Day => "DAY",
            IbkrTif::Ioc => "IOC",
            IbkrTif::Fok => "FOK",
            IbkrTif::Gtd => "GTD",
            IbkrTif::Opg => "OPG",
            IbkrTif::Auc => "AUC",
        }
    }

    /// The lifetime IB's `word` names, exactly (case and all), or `None` for a word this bridge builds no order for.
    pub fn from_wire(word: &str) -> Option<IbkrTif> {
        IbkrTif::ALL.into_iter().find(|tif| tif.as_str() == word)
    }
}

/// The plain field set the socket backend copies onto an `ibapi::Order`. Keeping it a pure struct
/// makes order construction fixture-testable without the ibapi types. `Default` is the empty order: every
/// attribute off, so a literal names only what it sets.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct IbkrOrderSpec {
    pub action: IbkrSide,
    pub total_qty: f64,
    // "MKT" | "LMT" | "STP" | "STP LMT" | "MIT" | "LIT" | "MTL" | "MOC" | "LOC" | "TRAIL" | "TRAIL MIT" |
    // "PEG MID" (the mapper refuses "TRAIL LIMIT", "TRAIL LIT" and the other pegs: module doc)
    pub order_type: &'static str,
    pub lmt_price: Option<f64>,
    // the trigger of a stop, a stop-limit or an if-touched order; the trail amount of a trailing code (`None` for a
    // percent trail); a pegged order's offset in IB's sign
    pub aux_price: Option<f64>,
    pub tif: IbkrTif,
    pub order_ref: String, // = order_client_id (round-trips as the order client id tag)
    pub display_size: Option<i32>, // an iceberg's shown slice (`displaySize`); `None` shows it all
    pub lmt_price_offset: Option<f64>, // a TRAIL LIMIT's / TRAIL LIT's `lmtPriceOffset`; `None` on every other order
    /// A trailing order's activation level: the price condition the order is held behind (module doc). `None` on
    /// every other order, and on a trailing order that trails at once.
    pub activation: Option<f64>,
    /// `hidden`: a limit order the venue shows none of (a display of zero).
    pub hidden: bool,
    /// `allOrNone`.
    pub all_or_none: bool,
    /// `sweepToFill`.
    pub sweep_to_fill: bool,
    /// `discretionaryAmt`; `None` leaves IB's 0.
    pub discretionary_amt: Option<f64>,
    /// `trailingPercent`, in place of the `auxPrice` amount of a trailing code.
    pub trailing_percent: Option<f64>,
    /// `goodAfterTime`, [`ibkr_utc`]'s spelling: a time release IB holds.
    pub good_after_time: Option<String>,
    /// `goodTillDate` of a `GTD` order, [`ibkr_utc`]'s spelling.
    pub good_till_date: Option<String>,
    /// IB's adjustable stop.
    pub adjust: Option<IbkrAdjust>,
}

/// IB's adjustable stop on a `STP` / `STP LMT` (`OrderRequest::adjust`): once the price penetrates
/// `trigger_price` the order becomes `order_type` at these prices, once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IbkrAdjust {
    /// `triggerPrice`: the adjustment's level.
    pub trigger_price: f64,
    /// `adjustedOrderType`: "STP" | "STP LMT" | "TRAIL".
    pub order_type: &'static str,
    /// `adjustedStopPrice`.
    pub stop_price: f64,
    /// `adjustedStopLimitPrice` of a "STP LMT" target.
    pub stop_limit_price: Option<f64>,
    /// `adjustedTrailingAmount` of a "TRAIL" target: an amount in price, or a percent (`trailing_unit` 100).
    pub trailing_amount: Option<f64>,
    /// `adjustableTrailingUnit`: 0 for an amount, 100 for a percent.
    pub trailing_unit: i32,
}

/// Epoch ms as IB's UTC instant, `yyyyMMdd-HH:mm:ss` (ibapi's `good_till_date` doc: "or UTC
/// `yyyyMMdd-HH:mm:ss`"): the ONE spelling of `goodAfterTime` and `goodTillDate`, to the second (a
/// sub-second rest is dropped, so a release goes no earlier than asked).
pub fn ibkr_utc(ms: i64) -> String {
    // Rounded UP to a whole second first, so the model's split (which floors) drops nothing.
    let secs = ms.div_euclid(1000) + i64::from(ms.rem_euclid(1000) != 0);
    let (y, mo, d, h, mi, s) = vike_model::time::utc_parts(secs.saturating_mul(1000));
    format!("{y:04}{mo:02}{d:02}-{h:02}:{mi:02}:{s:02}")
}

/// This venue's row of the ONE cross-venue TIF authority ([`vike_venues::venue_time_in_force::venue_time_in_force`]),
/// consumed; a TIF flip is a one-line row edit there. GTD: the socket sends its date
/// (`goodTillDate` from `req.gtd_expiry`, [`ibkr_utc`]), the row mapping it behind the paper smoke;
/// the cpapi order body carries no date field and refuses one by name. The row's word is read here, once
/// ([`tif_of_word`]).
fn time_in_force_of(req: &OrderRequest) -> Result<IbkrTif, RefusalIbkrOrder> {
    tif_of_word(
        vike_venues::venue_time_in_force::venue_time_in_force(
            vike_model::Venue::Ibkr,
            req.time_in_force,
        )
        .wire()
        .unwrap_or("GTC"),
    )
}

/// The lifetime the TIF table's `word` names, or the refusal of an order whose word this bridge builds none for: never
/// sent under another lifetime.
fn tif_of_word(word: &str) -> Result<IbkrTif, RefusalIbkrOrder> {
    IbkrTif::from_wire(word)
        .ok_or_else(|| RefusalIbkrOrder::TimeInForceNotBuilt { tif: word.to_string() })
}

/// `price_magnifier` (bonds) divides the display price into IB wire units; 1 for everything else.
fn apply_magnifier(px: f64, price_magnifier: i32) -> f64 {
    if price_magnifier > 1 { px / price_magnifier as f64 } else { px }
}

/// Why a trailing order with a limit offset (`TRAIL LIMIT`, `TRAIL LIT`) is refused (module doc).
fn no_starting_stop(code: &str) -> RefusalIbkrOrder {
    RefusalIbkrOrder::NoStartingStop { code: code.to_string() }
}

/// The IB order for `req`, or why this bridge builds none (the reason of a terminal `OrderRejected`).
/// A stop-limit is TWS's `STP LMT`: `lmtPrice` is the limit (`price`), `auxPrice` the trigger. The
/// wave-2 kinds and the auction lifetimes are the module doc's. Its `orderRef` is `key`'s text in `sessions`, the order
/// client id's own bytes, and a key that table did not give builds no order (the reason of its terminal
/// `OrderRejected`).
pub fn map_order_request(
    req: &OrderRequest,
    key: OrderIdKey,
    sessions: &OrderSessions,
    contract: &IbkrContract,
    price_magnifier: i32,
) -> Result<IbkrOrderSpec, RefusalIbkrOrder> {
    let order_ref = render_order_key(sessions, key).map_err(|_| RefusalIbkrOrder::OrderKey {
        why: RefusalExecutionOrder::OrderKeyNotInTable,
    })?;
    let action = if req.side >= 0 { IbkrSide::Buy } else { IbkrSide::Sell };
    let px = |p: Option<f64>| p.map(|p| apply_magnifier(p, price_magnifier));
    let product = contract.sec_type.as_ibkr_code().to_string();
    let stock = contract.sec_type == SecType::Stk;
    let tif = req.time_in_force;
    // The opening auction's market-to-limit, IB's `AUC` (module doc).
    let auction_to_limit = tif == TimeInForce::AtOpen && req.order_type == OrderType::MarketToLimit;
    if tif.is_auction() {
        if !matches!(req.order_type, OrderType::Market | OrderType::Limit) && !auction_to_limit {
            return Err(RefusalIbkrOrder::AuctionKind {
                tif: tif.as_word().to_string(),
                kind: req.order_type.to_string(),
            });
        }
        if !matches!(contract.sec_type, SecType::Stk | SecType::Fut) {
            return Err(RefusalIbkrOrder::AuctionProduct {
                tif: tif.as_word().to_string(),
                product,
            });
        }
        if tif == TimeInForce::AtOpen && req.order_type == OrderType::Limit && !stock {
            return Err(RefusalIbkrOrder::LimitOnOpenProduct { product });
        }
    }
    if req.order_type.is_trailing() && req.trigger_price.is_some() {
        return Err(RefusalIbkrOrder::TrailingActivation);
    }
    let attributes = req.attributes.unwrap_or_default();
    if !stock {
        let stock_only = [
            // IB applies `hidden` to NASDAQ-routed stock orders only: elsewhere it would rest shown.
            (req.display_quantity == Some(0.0), "a hidden order (`hidden`, a display of 0)"),
            (attributes.sweep_to_fill, "a sweep-to-fill order (`sweepToFill`)"),
            (
                attributes.discretionary_amount.is_some(),
                "a discretionary amount (`discretionaryAmt`)",
            ),
            (
                req.order_type == OrderType::TrailingTakeProfit,
                "a trailing if-touched order (`TRAIL MIT` / `TRAIL LIT`)",
            ),
        ];
        if let Some((_, what)) = stock_only.iter().find(|(asked, _)| *asked) {
            return Err(RefusalIbkrOrder::StockOnly { what: (*what).to_string(), product });
        }
    }
    let (order_type, lmt_price, aux_price) = match &req.order_type {
        OrderType::Market if tif == TimeInForce::AtClose => ("MOC", None, None),
        OrderType::Market => ("MKT", None, None),
        OrderType::Limit if tif == TimeInForce::AtClose => ("LOC", px(req.price), None),
        OrderType::Limit => ("LMT", px(req.price), None),
        OrderType::Stop => ("STP", None, px(req.trigger_price)),
        OrderType::StopLimit => ("STP LMT", px(req.price), px(req.trigger_price)),
        OrderType::TakeProfit if req.price.is_none() => ("MIT", None, px(req.trigger_price)),
        OrderType::TakeProfit => ("LIT", px(req.price), px(req.trigger_price)),
        OrderType::MarketToLimit if contract.sec_type == SecType::Cash => {
            return Err(RefusalIbkrOrder::MarketToLimitProduct { product });
        }
        OrderType::MarketToLimit => ("MTL", None, None),
        OrderType::Trailing => ("TRAIL", None, px(req.trail)),
        OrderType::TrailingLimit => return Err(no_starting_stop("TRAIL LIMIT")),
        OrderType::Pegged => {
            let Some(peg) = req.peg else {
                return Err(RefusalIbkrOrder::PegMissing);
            };
            let unproven = |what: &str, seen: &str| {
                Err(RefusalIbkrOrder::PegUnproven {
                    what: what.to_string(),
                    seen: seen.to_string(),
                })
            };
            let offset = match peg.anchor {
                // `0.0 - x`, not `-x`: an offset of 0 must go out as 0, never as IB's `-0`
                OrderPegAnchor::Mid => 0.0 - peg.offset,
                OrderPegAnchor::Market => {
                    return unproven(
                        "pegged-to-market order (`PEG MKT`)",
                        "IB held one with no order status for 20 s (only its cancel was answered)",
                    );
                }
                OrderPegAnchor::Primary => {
                    return unproven(
                        "relative order (`REL`, the `primary` peg)",
                        "one got no answer to its submit or to its cancel",
                    );
                }
                OrderPegAnchor::Best => {
                    return unproven(
                        "pegged-to-best order (`PEG BEST`, IBKR ATS)",
                        "one got no answer to its submit or to its cancel, and IB's sample and ibapi 5.2.0's \
                         `peg_best` state a limit price (`lmtPrice`), which a vike peg does not name",
                    );
                }
            };
            ("PEG MID", None, px(Some(offset)))
        }
        OrderType::TrailingTakeProfit if req.limit_offset.is_none() => {
            ("TRAIL MIT", None, px(req.trail))
        }
        OrderType::TrailingTakeProfit => return Err(no_starting_stop("TRAIL LIT")),
        // The capability preflight refuses this first; this is the net for a caller with no core in front.
        kind @ OrderType::Unrecognized(_) => {
            return Err(RefusalIbkrOrder::KindNotBuilt { kind: kind.as_str().to_string() });
        }
    };
    let trailing = req.order_type.is_trailing();
    // A plain limit (not an auction's) is the one order a display, a hidden order or an attribute rides.
    let plain_limit = order_type == "LMT" && !tif.is_auction();
    let in_auction = if tif.is_auction() { " in an auction" } else { "" };
    // A display of zero is IB's `hidden` (module doc), with `displaySize` unset.
    let hidden = req.display_quantity == Some(0.0);
    let display_size = match req.display_quantity {
        None => None,
        Some(_) if !plain_limit => {
            let what = if hidden {
                "a hidden order (a display of 0)"
            } else {
                "a display size (an iceberg)"
            };
            return Err(RefusalIbkrOrder::DisplayNotOnPlainLimit {
                what: what.to_string(),
                order_type: order_type.to_string(),
                in_auction: in_auction.to_string(),
            });
        }
        Some(_) if hidden => None,
        Some(shown) if shown >= 1.0 && shown.fract() == 0.0 && shown <= f64::from(i32::MAX) => {
            Some(shown as i32)
        }
        Some(shown) => {
            return Err(RefusalIbkrOrder::DisplaySizeNotWhole { shown });
        }
    };
    if req.attributes.is_some() && !plain_limit {
        return Err(RefusalIbkrOrder::AttributeNotOnPlainLimit {
            order_type: order_type.to_string(),
            in_auction: in_auction.to_string(),
        });
    }
    let adjust = match &req.adjust {
        None => None,
        Some(_) if !matches!(order_type, "STP" | "STP LMT") => {
            return Err(RefusalIbkrOrder::AdjustNotOnStop { order_type: order_type.to_string() });
        }
        Some(a) => {
            let (target, stop_limit_price, trailing_amount, trailing_unit) = match a.to {
                OrderStopAdjustTo::Stop { .. } => ("STP", None, None, 0),
                OrderStopAdjustTo::StopLimit { limit, .. } => ("STP LMT", px(Some(limit)), None, 0),
                OrderStopAdjustTo::Trailing { trail_percent: Some(p), .. } => {
                    ("TRAIL", None, Some(p), 100)
                }
                OrderStopAdjustTo::Trailing { trail: Some(t), .. } => {
                    ("TRAIL", None, px(Some(t)), 0)
                }
                OrderStopAdjustTo::Trailing { .. } => {
                    return Err(RefusalIbkrOrder::AdjustTrailMissing);
                }
            };
            Some(IbkrAdjust {
                trigger_price: apply_magnifier(a.at, price_magnifier),
                order_type: target,
                stop_price: apply_magnifier(a.to.stop(), price_magnifier),
                stop_limit_price,
                trailing_amount,
                trailing_unit,
            })
        }
    };
    let good_after_time = match req.release {
        None => None,
        Some(release) if release.price.is_some() => {
            return Err(RefusalIbkrOrder::ReleaseWithPrice);
        }
        Some(release) => Some(ibkr_utc(release.at)),
    };
    // The open is IB's TIF `OPG` (an opening market-to-limit's `AUC`); the close is the order type (`MOC`/`LOC`,
    // above), sent DAY.
    let wire_time_in_force = match tif {
        TimeInForce::AtOpen if auction_to_limit => IbkrTif::Auc,
        TimeInForce::AtOpen => IbkrTif::Opg,
        TimeInForce::AtClose => IbkrTif::Day,
        _ => time_in_force_of(req)?,
    };
    let good_till_date = match (wire_time_in_force, req.gtd_expiry) {
        (IbkrTif::Gtd, Some(expiry)) => Some(ibkr_utc(expiry)),
        (IbkrTif::Gtd, None) => {
            return Err(RefusalIbkrOrder::GtdWithoutExpiry);
        }
        _ => None,
    };
    Ok(IbkrOrderSpec {
        action,
        total_qty: req.qty,
        order_type,
        lmt_price,
        aux_price,
        tif: wire_time_in_force,
        order_ref: order_ref.as_str().to_owned(),
        display_size,
        // The two codes with a limit offset and every activation are refused above, until a paper run proves them.
        lmt_price_offset: None,
        activation: None,
        hidden,
        all_or_none: attributes.all_or_none,
        sweep_to_fill: attributes.sweep_to_fill,
        discretionary_amt: px(attributes.discretionary_amount),
        trailing_percent: if trailing { req.trail_percent } else { None },
        good_after_time,
        good_till_date,
        adjust,
    })
}

#[path = "order_tests.rs"]
#[cfg(test)]
mod order_tests;
