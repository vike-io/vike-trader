//! **Every ibkr order refusal renders back to its words** (decision 0319): each [`RefusalIbkrOrder`] variant, built at
//! the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for byte), and its
//! `Display` is the sentence its `format!` (or its const) wrote before, spelled out inline here.

use super::*;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_model::RefusalOrderTerms;

/// Words a venue, a transport or a label may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] = ["", "{words} is {not} a hole", "IB said \"no\"", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const FIGURES: [f64; 7] = [-0.0, 3.0, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// Figures a `{x:.N}` hole renders: a band and a distance in percent, always finite here.
const ROUNDED: [f64; 4] = [0.0, 5.0, 12.25, 1e15];

/// The shared prefix of a cancel of OUTCOME UNKNOWN (`RefusalBridgeCoreOrder::CancelOutcomeUnknown`).
const CANCEL_UNKNOWN: &str = "cancel outcome unknown (the venue may have cancelled it; the order stays live until the \
     venue's word or a read by its order client id ends it): ";

/// The shared prefix of a modify of OUTCOME UNKNOWN (`RefusalBridgeCoreOrder::ModifyOutcomeUnknown`).
const MODIFY_UNKNOWN: &str =
    "modify outcome unknown (timed out after send; the venue may have applied it): ";

/// What the cpapi backend's lost id read (`NO_GATEWAY_ID`, after "cpapi cancel" / "cpapi modify").
const NO_GATEWAY_ID: &str = "NOT sent: the Client Portal's own id of this order is not known (no accept for it was \
     seen on this connection and the gateway's order list did not name it), and the gateway does not know the order by \
     ours; the order may still rest, check it in the client portal";

fn check(refusal: &RefusalIbkrOrder, old: &str) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
    assert_eq!(refusal.to_string(), old, "{refusal:?}");
}

/// `crate::execution::order::map_order_request`'s refusals all read `ibkr: {why}; nothing was sent`.
fn unsent(why: &str) -> String {
    format!("ibkr: {why}; nothing was sent")
}

/// The cpapi backend's place refusals all read `cpapi: {msg}`.
fn cpapi(msg: &str) -> String {
    format!("cpapi: {msg}")
}

#[test]
fn every_words_variant_renders_back_to_its_words() {
    use RefusalIbkrOrder as R;
    for w in WORDS {
        let s = || w.to_string();
        for (refusal, old) in [
            (
                R::StreamDead { words: s() },
                format!(
                    "ibkr order-update stream is DEAD ({w}) — the venue accepts no further orders on this mount; \
                     restart it to reconnect"
                ),
            ),
            (
                R::StreamDiedInHandshake { words: s() },
                format!("ibkr order-update stream died during the handshake ({w})"),
            ),
            (
                R::CancelStreamDied { words: s() },
                format!(
                    "{CANCEL_UNKNOWN}ibkr: the order-update stream died ({w}) after this cancel was written and \
                     before IB answered it; check the order in TWS"
                ),
            ),
            (
                R::NeverSized { why: s(), symbol: s() },
                format!(
                    "ibkr: this close was NOT sent and what it was closing is STILL OPEN: it waited behind earlier \
                     calls to the gateway and could not be sized against the position ({w}), and IB's order has no \
                     reduce-only word, so sent blind it could open a position the other way. Check {w} in TWS and \
                     close it there, or send the close again"
                ),
            ),
            (
                R::DeliveryPastLastDay { symbol: s() },
                format!(
                    "ibkr: {w} is at or past its last trading day and takes no order; nothing was sent"
                ),
            ),
            (
                R::AuctionKind { tif: s(), kind: s() },
                unsent(&format!(
                    "the time in force `{w}` belongs to a market or a limit order (at-open: or a market_to_limit \
                     one); this is a {w} order"
                )),
            ),
            (
                R::AuctionProduct { tif: s(), product: s() },
                unsent(&format!(
                    "IB takes an auction order (`{w}`) on a stock or a future only; this contract is a {w}"
                )),
            ),
            (
                R::LimitOnOpenProduct { product: s() },
                unsent(&format!(
                    "IB lists a limit-on-open order (`LMT` with TIF `OPG`) for a stock, not a {w}"
                )),
            ),
            (
                R::StockOnly { what: s(), product: s() },
                unsent(&format!("IB takes {w} on a stock only; this contract is a {w}")),
            ),
            (
                R::MarketToLimitProduct { product: s() },
                unsent(&format!("IB takes no market-to-limit (`MTL`) order on a {w} contract")),
            ),
            (
                R::NoStartingStop { code: s() },
                unsent(&format!(
                    "IB's `{w}` needs a starting stop price (`trailStopPrice`; on the paper gateway 2026-11-09 IB \
                     refused one sent without it: [321] \"Please enter a stop price\"), which is the market price \
                     less or plus the trail, and this bridge has no market price when it builds the order; a \
                     trailing order with no limit offset (`TRAIL`, `TRAIL MIT`) needs none"
                )),
            ),
            (
                R::PegUnproven { what: s(), seen: s() },
                unsent(&format!(
                    "IB's {w} is not proven: on the paper gateway 2026-11-09 {w}; until a paper run shows IB takes \
                     it this bridge refuses it (a mid peg, `PEG MID`, works)"
                )),
            ),
            (
                R::KindNotBuilt { kind: s() },
                format!(
                    "ibkr: the order kind `{w}` is not one this bridge builds (market, limit, stop, stop_limit, \
                     take_profit, market_to_limit, trailing, trailing_limit, pegged, trailing_take_profit); \
                     nothing was sent"
                ),
            ),
            (
                R::TimeInForceNotBuilt { tif: s() },
                unsent(&format!(
                    "the time in force `{w}` is not one this bridge builds an IB order for (GTC, DAY, IOC, FOK, \
                     GTD, OPG, AUC)"
                )),
            ),
            (
                R::DisplayNotOnPlainLimit { what: s(), order_type: s(), in_auction: s() },
                unsent(&format!("{w} is sent on a plain limit order only; this is IB's `{w}`{w}")),
            ),
            (
                R::AttributeNotOnPlainLimit { order_type: s(), in_auction: s() },
                unsent(&format!(
                    "an order attribute (all-or-none, sweep-to-fill, discretion) is sent on a plain limit order \
                     only; this is IB's `{w}`{w}"
                )),
            ),
            (
                R::AdjustNotOnStop { order_type: s() },
                unsent(&format!(
                    "an adjustment is sent on a stop or a stop-limit order only (IB's adjustable stop); this is \
                     IB's `{w}`"
                )),
            ),
            (
                R::ModifyTermsUnknown { kind: s() },
                format!(
                    "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time \
                     in force the platform holds can be (this one is {w}); modify it in TWS. Nothing was sent"
                ),
            ),
            (
                R::ModifyTermsUnknownNotSent { kind: s() },
                format!(
                    "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time \
                     in force the platform holds can be (this one is {w}); modify it in TWS. Nothing was sent"
                ),
            ),
            (
                R::ModifyTermsUnknownRestored { kind: s() },
                format!(
                    "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time \
                     in force the platform holds can be (this one is {w}, restored from the venue without its \
                     price); modify it in TWS. Nothing was sent"
                ),
            ),
            (
                R::ModifyTermsUnknownRestoredNotSent { kind: s() },
                format!(
                    "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time \
                     in force the platform holds can be (this one is {w}, restored from the venue without its \
                     price); modify it in TWS. Nothing was sent"
                ),
            ),
            (
                R::ModifyNoTrigger { kind: s() },
                format!(
                    "ibkr: a {w} order has no trigger to modify apart from its price; nothing was sent"
                ),
            ),
            (
                R::ModifyRefusalUnattributed { words: s() },
                format!(
                    "ibkr: TWS sent an order rejection that names no order while this modify was in flight and \
                     nothing else was waiting, so it is taken for the modify's refusal: {w}. The order keeps its \
                     old terms in the platform; if TWS did apply the modify, check it there"
                ),
            ),
            (R::ModifyRefusedByTws { words: s() }, format!("ibkr: TWS refused the modify: {w}")),
            (
                R::IbOrderOver { word: s() },
                format!(
                    "IB says this order is {w}: it is no longer active, rejected or cancelled at the venue"
                ),
            ),
            (
                R::IbOrderOverUndocumented { word: s() },
                format!(
                    "IB reports this order as {w:?}, a word nobody documents: it is read as over, not as resting"
                ),
            ),
            (
                R::OvernightRefused { what: s() },
                format!(
                    "ibkr: this account's extended-hours switch (`venue.ibkr.<tier>.extended_hours`) sends a stock \
                     limit with includeOvernight, and IB refuses {w} there (paper, 2026-11-09: [201] \"... not \
                     supported for this combination of exchange and security type\"); place it without that term or \
                     with the switch off; nothing was sent"
                ),
            ),
            (
                R::ActivationNoContractId { words: s() },
                format!(
                    "ibkr: a trailing order's activation is IB's price condition, which names the contract id, and \
                     none was read ({w}); nothing was sent"
                ),
            ),
            (R::SubmitWriteFailed { words: s() }, format!("submit_order failed: {w}")),
            (
                R::ModifyWriteFailed { words: s() },
                format!("ibkr: the modify could not be written: {w}"),
            ),
            (
                R::CancelWriteFailed { words: s() },
                format!("ibkr: the cancel could not be written: {w}"),
            ),
            (
                R::CpapiNoOrderType { code: s() },
                cpapi(&format!(
                    "IBKR's Web API order ticket names no `{w}` order type (its list is MKT, LMT, STP, STOP_LIMIT, \
                     MIDPRICE, TRAIL, TRAILLMT); this order goes through the socket backend only. Nothing was sent"
                )),
            ),
            (
                R::CpapiTrailing { code: s() },
                cpapi(&format!(
                    "IBKR's Web API order ticket takes a trailing order (`{w}`) only with its starting stop price in \
                     `auxPrice` (required there), which this order does not state, and has no limit offset field; \
                     this order goes through the socket backend only. Nothing was sent"
                )),
            ),
            (
                R::CpapiNoField { what: s() },
                cpapi(&format!(
                    "IBKR's Web API order ticket has no field for {w}, so the order would go without it; it goes \
                     through the socket backend only. Nothing was sent"
                )),
            ),
            (R::CpapiPlaceNotSent { words: s() }, cpapi(w)),
            (R::CpapiPlaceRefused { words: s() }, cpapi(w)),
            (
                R::CpapiCancelRefused { words: s() },
                format!("cpapi cancel refused by the gateway: {w}"),
            ),
            (
                R::CpapiCancelUnknown { key: s(), words: s() },
                format!("{CANCEL_UNKNOWN}cpapi cancel (key {w}): {w}"),
            ),
            (R::CpapiCancelNotSent { words: s() }, format!("cpapi cancel NOT sent: {w}")),
            (
                R::CpapiModifyUnknown { key: s(), words: s() },
                format!(
                    "{MODIFY_UNKNOWN}cpapi modify (key {w}): {w}; the order list does not show the asked terms, so \
                     the platform keeps the old ones - check it in the client portal"
                ),
            ),
            (R::CpapiModifyNotSent { words: s() }, format!("cpapi modify NOT sent: {w}")),
            (R::CpapiModifyRefused { words: s() }, format!("cpapi modify refused: {w}")),
            (
                R::CpapiModifyQuestion { response: s() },
                format!(
                    "cpapi answered the modify with a confirmation question this bridge does not answer for \
                     modifies: {w}"
                ),
            ),
            (
                R::CpapiModifyUnreadable { answer: s() },
                format!(
                    "cpapi modify unconfirmed: the gateway answered in a shape this bridge cannot read ({w}), so the \
                     platform keeps the old terms; the order may nevertheless have been modified - check it in the \
                     client portal"
                ),
            ),
            (R::LateClose { why: RefusalBridgeCoreOrder::Said { words: s() } }, w.to_string()),
        ] {
            check(&refusal, &old);
        }
        for code in [i64::MIN, 0, 400, i64::MAX] {
            check(
                &R::CpapiCancelRefusedCoded { code, words: s() },
                &format!("cpapi cancel refused by the gateway ({code}): {w}"),
            );
            check(
                &R::CpapiModifyRefusedCoded { code, words: s() },
                &format!("cpapi modify refused by the gateway ({code}): {w}"),
            );
        }
    }
}

/// The variants with a figure: every `{x}` hole as `Display` writes the figure (a sign, a non-finite one included).
#[test]
fn every_figure_variant_renders_back_to_its_words() {
    use RefusalIbkrOrder as R;
    let (w, s) = ("AAPL", || "AAPL".to_string());
    for x in FIGURES {
        for (refusal, old) in [
            (
                R::PegOffsetOffGrid { offset: x, symbol: s(), step: x },
                format!(
                    "ibkr: the peg offset {x} of the order on {w} rounds to nothing on the venue's price grid (IB's \
                     market rule steps by {x} there): an offset is a whole number of steps, so send 0 or at least \
                     {x}; nothing was sent"
                ),
            ),
            (
                R::DistanceOffGrid { what: s(), distance: x, symbol: s(), step: x },
                format!(
                    "ibkr: the {w} {x} of the order on {w} rounds to nothing on the venue's price grid (IB's market \
                     rule steps by {x} there): it is a whole number of steps, so send at least {x}; nothing was sent"
                ),
            ),
            (
                R::DelayedOffBandUnknown {
                    off: x,
                    symbol: s(),
                    word: s(),
                    mark: x,
                    age: s(),
                    band: 5.0,
                },
                format!(
                    "ibkr: the price {x} of the order on {w} is refused: it is an unknown percent from the {w} price \
                     {x}{w}, outside the 5 percent band this node allows on {w} data. Correct the price"
                ),
            ),
            (
                R::DisplaySizeNotWhole { shown: x },
                unsent(&format!(
                    "the display size {x} is not a whole number of units of at least 1 (IB's `displaySize`), nor 0 \
                     (a hidden order)"
                )),
            ),
            (
                R::LateCloseWithOut {
                    why: RefusalBridgeCoreOrder::Said { words: s() },
                    held: x,
                    out: x,
                },
                format!("{w} (held {x}, {x} already on its way)"),
            ),
        ] {
            check(&refusal, &old);
        }
        for shown in [i32::MIN, 0, i32::MAX] {
            check(
                &R::DisplayNotLotMultiple { shown, symbol: s(), lot: x },
                &format!(
                    "ibkr: the display size {shown} is not a multiple of {w}'s round lot {x} (IB's \
                     `suggestedSizeIncrement` in its contract details; a US stock's round lot is 100, 40, 10 or 1 \
                     shares by its price since 2025-11-03; on the paper gateway 2026-11-09 IB ended an iceberg of \
                     display 1 with [201] \"Display size should be a multiple of lot size\"); show a multiple of {x}; \
                     nothing was sent"
                ),
            );
        }
    }
    for band in ROUNDED {
        for (refusal, old) in [
            (
                R::DelayedPegged { symbol: s(), word: s(), age: s(), band },
                format!(
                    "ibkr: a PEGGED order on {w} is refused: its price is {w} data{w}, and the venue keeps a pegged \
                     order at a live quote nobody here can see, whatever its anchor, whether it opens or closes a \
                     position. Send a LIMIT order priced within {band:.0} percent of the {w} price"
                ),
            ),
            (
                R::DelayedMarket { kind: s(), symbol: s(), word: s(), age: s(), band },
                format!(
                    "ibkr: a {w} order on {w} is refused: its price is {w} data{w}, so a market order would trade at \
                     a price nobody here can see. Send a LIMIT order priced within {band:.0} percent of the {w} \
                     price (an order that only closes a position, reduce-only, is never refused for this)"
                ),
            ),
            (
                R::DelayedOffBand {
                    off: 1.5,
                    symbol: s(),
                    percent: band,
                    word: s(),
                    mark: 1.5,
                    age: s(),
                    band,
                },
                format!(
                    "ibkr: the price 1.5 of the order on {w} is refused: it is {band:.1} percent from the {w} price \
                     1.5{w}, outside the {band:.0} percent band this node allows on {w} data. Correct the price"
                ),
            ),
        ] {
            check(&refusal, &old);
        }
    }
}

/// The variants with a count: every integer hole at its edges.
#[test]
fn every_count_variant_renders_back_to_its_words() {
    use RefusalIbkrOrder as R;
    for n in [0, 35, u64::MAX] {
        check(
            &R::HandshakeIncomplete { wait_s: n },
            &format!(
                "ibkr venue handshake incomplete after {n}s (no nextValidId and/or no account list) — refusing rather \
                 than placing an order under a guessed order id"
            ),
        );
        let out_of_hold = |what: &str| {
            cpapi(&format!(
                "this order was NOT placed: {what} could not end inside the {n} s a place may take, so it was not \
                 made and the gateway holds no order. Send it again if it is still wanted."
            ))
        };
        check(&R::CpapiPostOutOfHold { hold_s: n }, &out_of_hold("the order POST"));
        check(&R::CpapiReplyOutOfHold { hold_s: n }, &out_of_hold("the next confirmation reply"));
    }
    for n in [i64::MIN, 0, 5, i64::MAX] {
        check(
            &R::DeliveryOpeningInWindow { symbol: "ES_261218".into(), days: n },
            &format!(
                "ibkr: ES_261218 takes no OPENING order inside its last {n} days before its last trading day: IB's \
                 own close-out starts days before it, and nothing in the engine rolls or closes a position at \
                 expiry. A reduce-only order is still taken; name the next month; nothing was sent"
            ),
        );
        check(
            &R::ModifyUnconfirmed { wait_s: n },
            &format!(
                "ibkr: TWS did not confirm the modify within {n}s (no openOrder echo with the new terms, and no \
                 refusal it could attribute to this order). The order may still have been modified: check it in \
                 TWS; the platform keeps its old terms"
            ),
        );
    }
}

/// The unit variants are their old consts and sentences; a nested refusal renders through its own words.
#[test]
fn every_unit_and_nested_variant_renders_back_to_its_words() {
    use RefusalIbkrOrder as R;
    for (refusal, old) in [
        (
            R::TrailingActivation,
            unsent(
                "a trailing order's activation is IB's price condition, and IB did not answer one on the paper \
                 gateway 2026-11-09 (a `TRAIL` behind its condition got no order status in 20 s; the same `TRAIL` \
                 with none was accepted at once): until a paper run shows IB takes it, this bridge refuses an \
                 activation; place the trailing order without one",
            ),
        ),
        (R::PegMissing, unsent("a pegged order needs its peg")),
        (R::AdjustTrailMissing, unsent("an adjustment to a trailing stop needs its trail")),
        (
            R::ReleaseWithPrice,
            unsent(
                "a release with a price condition is held by the core and never sent to IB (its `goodAfterTime` is \
                 a time alone); this one reached the bridge",
            ),
        ),
        (R::GtdWithoutExpiry, unsent("a good-till-date order needs its expiry (IB's `goodTillDate`)")),
        (R::ModifyNotSupported, "this IBKR backend has no way to modify a resting order".to_string()),
        (
            R::CpapiIceberg,
            cpapi(
                "IBKR's Web API order ticket has no display size field, so an iceberg would rest with its whole size \
                 shown; it goes through the socket backend only. Nothing was sent",
            ),
        ),
        (
            R::CpapiReplyHopsExceeded,
            cpapi(
                "cpapi reply-confirmation exceeded MAX_REPLY_HOPS: the last question was left unanswered, so the \
                 order was not placed",
            ),
        ),
        (R::CpapiCancelNoGatewayId, format!("cpapi cancel {NO_GATEWAY_ID}")),
        (R::CpapiModifyNoGatewayId, format!("cpapi modify {NO_GATEWAY_ID}")),
        (
            R::CpapiModifyUnconfirmed,
            "cpapi modify unconfirmed: the gateway accepted the request but this bridge has not seen the order \
             hold the asked terms (the reply carries none, and the order list shows only a limit order's), so the \
             platform keeps the old terms; the order may nevertheless have been modified - check it in the client portal"
                .to_string(),
        ),
        (
            R::CpapiLiveHeld,
            "ibkr: cpapi LIVE orders are held — the Client Portal stream has no observed live fill path, so a real \
             order's fill could go unseen; nothing was sent (decision 0140, stage A)"
                .to_string(),
        ),
        (
            R::OrderKey { why: RefusalExecutionOrder::OrderKeyNotInTable },
            vike_execution::ORDER_KEY_NOT_IN_TABLE.to_string(),
        ),
    ] {
        check(&refusal, &old);
    }
    // The rest are their literal, unchanged (the consts and sentences they replaced were copied in byte for byte).
    for refusal in [
        R::NoServerLink,
        R::Unlearned,
        R::UnknownOrder,
        R::CancelStreamDead,
        R::OrderIdsSpent,
        R::ModifyStreamDead,
        R::ModifyMarket,
        R::ModifyAdjustableStop,
        R::ModifyStopLimitTermsUnknown,
        R::ModifyMarketToLimit,
        R::ModifyTakeProfitTermsUnknown,
        R::ModifyMarketIfTouchedLimit,
        R::ModifyStillWaiting,
    ] {
        let words = refusal.id().template();
        check(&refusal, words);
    }
    for why in [
        RefusalOrderTerms::GtdWithoutExpiry,
        RefusalOrderTerms::GtdExpiryPast { deadline: i64::MIN, now_ms: i64::MAX },
    ] {
        let old = unsent(&why.to_string());
        check(&R::OrderTerms { why }, &old);
    }
    // a symbol refusal at the word edges (the rows that wrote a const out: `every_symbol_row_that_held_a_const_...`)
    for name in WORDS {
        let why = RefusalIbkrSymbol::NoContractForTicker {
            name: name.to_string(),
            ticker: name.to_string(),
        };
        let old = format!(
            "ibkr: the symbol does not name one contract ({why}); the resting order is UNCHANGED"
        );
        // a submit's carries the symbol refusal's words alone
        check(&R::SubmitContractNotOne { why: Box::new(why.clone()) }, &why.to_string());
        check(&R::ModifyContractNotOne { why: Box::new(why) }, &old);
    }
}

/// **Each order refusal declares the outcome its events' catalog id said** (SPEC_NO_TEXT §5): one row per pair a
/// producer of this crate wrote, the error with the id beside it, so the error alone says what the call did.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalIbkrOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Core;
    use vike_model::RefusalOrderId::{
        ModifyRefused, NotSent, OutcomeUnknown, VenueCapability, VenueRefused,
    };
    let shared = [
        (Core::TooOldToSend, NotSent), // `crate::execution`'s submit arm (`too_old_to_send`)
        (Core::TooOldToModify, NotSent), // `crate::execution::commands`'s `modify`
        (Core::Said, VenueRefused), // `EventMapper::on_error`: an order's reject or `Refused` end, a cancel's no
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let own = [
        // `crate::execution`'s submit arm (`rejection`, `refuse_unsent`)
        (Id::OrderTerms, NotSent),
        (Id::DelayedPegged, NotSent), // `crate::execution::delayed_order::refusal`
        (Id::DelayedMarket, NotSent),
        (Id::DelayedOffBand, NotSent),
        (Id::DelayedOffBandUnknown, NotSent),
        (Id::PegOffsetOffGrid, NotSent), // `crate::instrument::tick_grid::distance_refusal`
        (Id::DistanceOffGrid, NotSent),
        (Id::DeliveryOpeningInWindow, NotSent), // `forex_future::delivery_refusal`
        (Id::DeliveryPastLastDay, NotSent),
        (Id::StreamDead, NotSent), // `crate::execution::upkeep::submit_refusal`
        (Id::NoServerLink, NotSent),
        (Id::StreamDiedInHandshake, NotSent),
        (Id::HandshakeIncomplete, NotSent),
        (Id::Unlearned, NotSent),
        (Id::SubmitContractNotOne, NotSent), // `typed_contract_of_user_name`'s refusal
        (Id::LateClose, NotSent),            // `crate::execution::late_close::refuse_close`
        (Id::LateCloseWithOut, NotSent),
        (Id::NeverSized, NotSent), // `never_sized`: a cancel of a parked close, `ParkedCloses::refuse_all`
        (Id::OrderIdsSpent, NotSent), // `crate::execution::late_close::write_order`
        // `map_order_request`'s refusals: `write_order` and `modify`, both under `VenueCapability`
        (Id::OrderKey, VenueCapability),
        (Id::AuctionKind, VenueCapability),
        (Id::AuctionProduct, VenueCapability),
        (Id::LimitOnOpenProduct, VenueCapability),
        (Id::TrailingActivation, VenueCapability),
        (Id::StockOnly, VenueCapability),
        (Id::MarketToLimitProduct, VenueCapability),
        (Id::NoStartingStop, VenueCapability),
        (Id::PegMissing, VenueCapability),
        (Id::PegUnproven, VenueCapability),
        (Id::KindNotBuilt, VenueCapability),
        (Id::TimeInForceNotBuilt, VenueCapability),
        (Id::DisplayNotOnPlainLimit, VenueCapability),
        (Id::DisplaySizeNotWhole, VenueCapability),
        (Id::AttributeNotOnPlainLimit, VenueCapability),
        (Id::AdjustNotOnStop, VenueCapability),
        (Id::AdjustTrailMissing, VenueCapability),
        (Id::ReleaseWithPrice, VenueCapability),
        (Id::GtdWithoutExpiry, VenueCapability),
        // a backend's refusal of a place (`EventMapper::on_refused`, by `RefusalIbkrOrder::refusal`)
        (Id::OvernightRefused, NotSent), // the socket's `place_order`
        (Id::DisplayNotLotMultiple, NotSent),
        (Id::ActivationNoContractId, NotSent),
        (Id::SubmitWriteFailed, NotSent),
        (Id::CpapiNoOrderType, NotSent), // the cpapi `place_order` (`order_json`)
        (Id::CpapiTrailing, NotSent),
        (Id::CpapiIceberg, NotSent),
        (Id::CpapiNoField, NotSent),
        (Id::CpapiPostOutOfHold, NotSent),
        (Id::CpapiPlaceNotSent, NotSent), // `place_failed`
        (Id::CpapiPlaceRefused, VenueRefused),
        (Id::CpapiReplyHopsExceeded, VenueRefused),
        (Id::CpapiReplyOutOfHold, VenueRefused),
        // IB's status word ending an unacked order (`EventMapper::on_order_status`'s `reject`)
        (Id::IbOrderOver, VenueRefused),
        (Id::IbOrderOverUndocumented, VenueRefused),
        // ... and ending an ACCEPTED order: an `OrderCanceled` of cause `Refused` (`CancelEnd::of_status`)
        (Id::IbOrderOver, VenueRefused),
        (Id::CpapiLiveHeld, NotSent), // `crate::adapter::orders_held::held`: the shared hold, nothing sent
        // a cancel: the loop's own (`crate::execution`'s cancel arm) and the backend's (`send_cancel`, by its outcome)
        (Id::CancelStreamDead, NotSent),
        (Id::UnknownOrder, NotSent), // the cancel and the modify arm
        (Id::CancelWriteFailed, NotSent),
        (Id::CpapiCancelNoGatewayId, NotSent),
        (Id::CpapiCancelRefused, VenueRefused),
        (Id::CpapiCancelUnknown, OutcomeUnknown),
        (Id::CpapiCancelNotSent, NotSent),
        (Id::CpapiCancelRefusedCoded, VenueRefused),
        (Id::CancelStreamDied, OutcomeUnknown), // `IbkrInbound::StreamDead`'s unanswered cancels
        // a modify (`crate::execution::commands`'s `modify`)
        (Id::ModifyStreamDead, NotSent),
        (Id::ModifyMarket, ModifyRefused),
        (Id::ModifyAdjustableStop, VenueCapability),
        (Id::ModifyStopLimitTermsUnknown, ModifyRefused),
        (Id::ModifyMarketToLimit, VenueCapability),
        (Id::ModifyTakeProfitTermsUnknown, ModifyRefused),
        (Id::ModifyTermsUnknown, ModifyRefused),
        (Id::ModifyTermsUnknownNotSent, VenueCapability),
        (Id::ModifyTermsUnknownRestored, ModifyRefused),
        (Id::ModifyTermsUnknownRestoredNotSent, VenueCapability),
        (Id::ModifyNoTrigger, VenueCapability),
        (Id::ModifyMarketIfTouchedLimit, VenueCapability),
        (Id::ModifyContractNotOne, NotSent),
        // `crate::execution::modify::PendingModifies`
        (Id::ModifyStillWaiting, ModifyRefused), // `note`
        (Id::ModifyRefusalUnattributed, VenueRefused), // `refuse_unattributed`
        (Id::ModifyRefusedByTws, VenueRefused),  // `refuse_for_order`
        (Id::ModifyUnconfirmed, OutcomeUnknown), // `sweep`
        // a backend's `ModifyOutcome::Refused`
        (Id::ModifyNotSupported, VenueCapability), // `IbkrTransport::modify_order`'s default
        (Id::OvernightRefused, VenueCapability),   // the socket's `modify_order`
        (Id::ModifyWriteFailed, NotSent),
        (Id::CpapiModifyNoGatewayId, NotSent), // the cpapi `modify_order`
        (Id::CpapiNoOrderType, VenueCapability), // its `order_json`
        (Id::CpapiTrailing, VenueCapability),
        (Id::CpapiIceberg, VenueCapability),
        (Id::CpapiNoField, VenueCapability),
        (Id::CpapiModifyUnknown, OutcomeUnknown),
        (Id::CpapiModifyNotSent, NotSent),
        (Id::CpapiModifyRefusedCoded, VenueRefused),
        (Id::CpapiModifyUnconfirmed, OutcomeUnknown), // `modify_outcome_of`
        (Id::CpapiModifyRefused, VenueRefused),
        (Id::CpapiModifyQuestion, VenueRefused),
        (Id::CpapiModifyUnreadable, OutcomeUnknown),
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let rows: Vec<_> = shared.into_iter().chain(own).collect();
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}

/// A refusal of a place or a cancel says its record's id by its outcome: our own never-sent words are
/// `order.not_sent` (the backend's pre-send refusals once read as the venue's), a reply lost after the send
/// `order.outcome_unknown`, and the gateway's answer to a POST the venue's refusal.
#[test]
fn a_refusal_says_its_records_id_by_its_outcome() {
    use RefusalIbkrOrder as R;
    use vike_model::RefusalOrderId::{NotSent, OutcomeUnknown, VenueRefused};
    let s = || "x".to_string();
    for (refusal, id) in [
        (R::OvernightRefused { what: s() }, NotSent),
        (R::DisplayNotLotMultiple { shown: 1, symbol: s(), lot: 40.0 }, NotSent),
        (R::ActivationNoContractId { words: s() }, NotSent),
        (R::SubmitWriteFailed { words: s() }, NotSent),
        (R::CpapiNoOrderType { code: s() }, NotSent),
        (R::CpapiPostOutOfHold { hold_s: 35 }, NotSent),
        (R::CpapiPlaceNotSent { words: s() }, NotSent),
        (R::CpapiCancelNoGatewayId, NotSent),
        (R::CancelWriteFailed { words: s() }, NotSent),
        (R::CancelStreamDied { words: s() }, OutcomeUnknown),
        (R::CpapiCancelUnknown { key: s(), words: s() }, OutcomeUnknown),
        (R::CpapiPlaceRefused { words: s() }, VenueRefused),
        (R::CpapiReplyHopsExceeded, VenueRefused),
        (R::CpapiReplyOutOfHold { hold_s: 35 }, VenueRefused),
        (R::CpapiCancelRefused { words: s() }, VenueRefused),
        (R::CpapiCancelRefusedCoded { code: 400, words: s() }, VenueRefused),
    ] {
        assert_eq!(refusal.refusal(), id, "{refusal:?}");
    }
}

/// **The symbol rows that held a const in their text render back to its words** (decision 0319): each literal writes
/// the const out, so it carries an `error`, and its `Display` is still the `format!` over the const, spelled here; an
/// order refusal that wraps one (`ModifyContractNotOne`) renders back too.
#[test]
fn every_symbol_row_that_held_a_const_renders_back_to_its_words() {
    use crate::instrument::any_symbol::forex_future::{IDEALPRO, OPTION_REFUSAL};
    use crate::instrument::any_symbol::{FOREX_REFUSAL, MAX_MARKET_RULES, ROUTE, STOCK_NAME_HINT};
    use RefusalIbkrOrder as R;
    use RefusalIbkrSymbol as S;
    use vike_execution::MAX_QUOTE_RATE_STEP;
    use vike_model::DEFAULT_CURRENCY;
    let renders = |why: &S, old: &str| {
        assert!(why.checked_error().is_some(), "{why:?} does not render back to {why}");
        assert_eq!(why.to_string(), old, "{why:?}");
        let modify = R::ModifyContractNotOne { why: Box::new(why.clone()) };
        assert!(modify.checked_error().is_some(), "{modify:?} does not render back to {modify}");
    };
    for w in WORDS {
        let s = || w.to_string();
        renders(
            &S::ForexIsNotAStock { name: s() },
            &format!("`{w}` is not an IBKR stock name ({STOCK_NAME_HINT}). {FOREX_REFUSAL}"),
        );
        renders(
            &S::StockContractIdNotPositive { name: s(), id: s() },
            &format!(
                "`{w}` is not an IBKR stock name: the contract id {w:?} is not a positive whole number \
                 ({STOCK_NAME_HINT})"
            ),
        );
        renders(
            &S::NotAStockName { name: s() },
            &format!("`{w}` is not an IBKR stock name ({STOCK_NAME_HINT})"),
        );
        for (count, first) in [(0, i32::MIN), (2, 265_598), (usize::MAX, i32::MAX)] {
            renders(
                &S::AmbiguousStock {
                    name: s(),
                    ticker: s(),
                    count,
                    currency: s(),
                    listed: s(),
                    first,
                },
                &format!(
                    "{w} is ambiguous: the ticker {w} names {count} stocks in {w} ({w}); an order on it would \
                     draw TWS error 200, so it is refused and not picked from. Name the one you mean by its \
                     contract id: `{w}.{ROUTE}.{w}.STK.<conId>`, for example `{w}.{ROUTE}.{w}.STK.{first}`"
                ),
            );
            renders(
                &S::TooManyMarketRules { name: s(), count },
                &format!(
                    "{w}: the contract names {count} distinct market rules (more than {MAX_MARKET_RULES}); \
                     its price grid is not read"
                ),
            );
        }
        renders(&S::OptionNotAdmitted { name: s() }, &format!("`{w}`: {OPTION_REFUSAL}"));
        renders(
            &S::ForexNotOnIdealpro { name: s(), exchange: s() },
            &format!("`{w}`: a forex pair is admitted on {IDEALPRO} only, not on {w}"),
        );
        renders(
            &S::LedgerCurrency { name: s(), money: s() },
            &format!(
                "ibkr: `{w}` counts its money in {w} and this account's ledger is {DEFAULT_CURRENCY}: only a node \
                 that converts a quote currency admits it"
            ),
        );
        for (now, step) in [(0.0, 0.0), (-0.0, 1.25), (1e300, 12.35)] {
            renders(
                &S::RateMovedTooFar {
                    pair: s(),
                    now,
                    currency: s(),
                    age_secs: u64::MAX,
                    was: now,
                    previous_pair: s(),
                    step,
                },
                &format!(
                    "the {w} read gives {now} ledger units per {w} where the read {} s ago gave {now} ({w}): a \
                     move of {step:.1} times in one read is past the engine's {MAX_QUOTE_RATE_STEP}x step, so it is \
                     a flipped or frozen quote and not a rate",
                    u64::MAX
                ),
            );
        }
    }
}

/// **Every link note renders back to the words `crate::transport::link_watch` wrote before it was typed** (decision
/// 0319; the observe spec's §3 row L): at the edges its holes take (`WORDS`), its checked code is its code (the
/// renderer the screens' table runs writes its `Display` byte for byte), and its `Display` is the old literal, kept
/// here; every id is built.
#[test]
fn every_link_note_renders_back_to_its_words() {
    use NoteIbkrLink as N;
    let mut built = std::collections::BTreeSet::new();
    let mut renders = |note: N, old: &str| {
        assert_eq!(note.checked_error(), Some(note.error_code()), "{note:?}");
        assert_eq!(note.to_string(), old, "{note:?}: its words are the old ones");
        built.insert(note.id().word());
    };
    for words in WORDS {
        renders(N::Broken { parts: words.to_string() }, words);
        renders(N::Ended { words: words.to_string() }, words);
    }
    let refused = "every order is refused, not sent, until IB Gateway says its link to IBKR is back \
                   (1101/1102); after 5 minutes the bridge closes this connection";
    renders(N::RefusedUntilBack, refused);
    let unsure = "orders are not refused here but may not reach IBKR: one the socket cannot write comes \
                  back rejected, one the gateway never answers is ended by the stuck-order ladder; after \
                  5 minutes the bridge closes this connection";
    renders(N::MayNotReach, unsure);
    renders(N::RefusedUntilRebuilt, "every order is refused until this connection is built again");
    let every: std::collections::BTreeSet<_> =
        NoteIbkrLinkId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}
