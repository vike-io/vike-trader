//! **Every binance order refusal renders back to its words** (decision 0319): each [`RefusalBinanceOrder`] variant,
//! built at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for byte), and
//! its `Display` is the sentence its `format!` wrote before it was typed, spelled out inline here.

use super::*;
use vike_marketdata::Symbol;
use vike_model::TimeInForce;

/// Words a venue (or a read) may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{msg} is {not} a hole", "Order's \"side\" mismatch", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const FIGURES: [f64; 8] = [-0.0, 0.0, 3.0, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// Whole numbers at their edges.
const WHOLE: [i64; 5] = [i64::MIN, -1, 0, 600_000, i64::MAX];

fn renders(refusal: &RefusalBinanceOrder, old: &str) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
    assert_eq!(refusal.to_string(), old, "{refusal:?}");
}

fn kinds() -> Vec<OrderType> {
    vec![
        OrderType::Market,
        OrderType::Stop,
        OrderType::StopLimit,
        OrderType::TakeProfit,
        OrderType::MarketToLimit,
        OrderType::TrailingLimit,
        OrderType::Pegged,
        OrderType::TrailingTakeProfit,
        OrderType::Unrecognized("odd {kind} ❌".into()),
    ]
}

#[test]
fn every_unit_variant_renders_back_to_its_old_words() {
    for (refusal, old) in [
        (
            RefusalBinanceOrder::GtdNoExpiry,
            "GTD on binance-perp requires gtd_expiry (fapi goodTillDate is mandatory) — a good-till date is never \
             invented client-side; order refused",
        ),
        (
            RefusalBinanceOrder::PerpNoIceberg,
            "binance's perpetual has no iceberg: it shows every order whole (`display_qty` was asked); order refused",
        ),
        (RefusalBinanceOrder::NoQuantoBook, crate::execution::rest::coin_m::NO_QUANTO_BOOK),
        (
            RefusalBinanceOrder::NoQuantoBook,
            "binance has no quanto futures book (its books are USDⓈ-M, linear, and COIN-M, inverse): nothing was sent",
        ),
        (RefusalBinanceOrder::NoQuantoBookNotSent, crate::execution::rest::coin_m::NO_QUANTO_BOOK),
        (
            RefusalBinanceOrder::NoAlgoService,
            "binance COIN-M (dapi) has no Algo Service: a conditional order is not built on this book, nothing was \
             sent",
        ),
        (
            RefusalBinanceOrder::CoinMNoGtd,
            "binance COIN-M has no good-till-date: its instrument rows list GTC, IOC, FOK and GTX; order refused",
        ),
        (
            RefusalBinanceOrder::StopModify,
            "binance: a conditional (stop) order cannot be modified in place (Algo Service: modification of \
             untriggered conditional orders is not supported); cancel it and place a new one",
        ),
        (RefusalBinanceOrder::AlgoRejected, "algo order REJECTED"),
        (
            RefusalBinanceOrder::AlgoRejectedInGap,
            "reconcile: algo order rejected during reconnect gap",
        ),
        (
            RefusalBinanceOrder::SpotModifyLimitOnly,
            "binance spot modify supports LIMIT orders only (cancel and re-submit instead)",
        ),
        (
            RefusalBinanceOrder::SpotModifyNotPositive,
            "binance spot modify needs a positive finite quantity and price",
        ),
        (RefusalBinanceOrder::ReportedRejected, "venue reports the order REJECTED"),
        (RefusalBinanceOrder::BatchReject, "batch order reject"),
    ] {
        renders(&refusal, old);
    }
}

#[test]
fn every_figure_variant_renders_back_to_its_old_words() {
    for expiry in WHOLE {
        renders(
            &RefusalBinanceOrder::GtdPastMax { expiry },
            &format!(
                "gtd_expiry {expiry} is at/after the venue maximum {} (fapi -5040 bound) — order refused",
                crate::execution::rest::perp::GTD_MAX_MS
            ),
        );
        for now_ms in WHOLE {
            renders(
                &RefusalBinanceOrder::GtdTooSoon { expiry, now_ms },
                &format!(
                    "gtd_expiry {expiry} is less than 600s ahead of now ({now_ms}) — fapi requires goodTillDate > \
                     now + 600s (-5040); order refused"
                ),
            );
        }
    }
    for symbol in [Symbol::new("BTCUSDT_250926.P"), Symbol::new("ЖЁЛТЫЙ_PERP.P")] {
        for hours in WHOLE {
            renders(
                &RefusalBinanceOrder::DeliveryWindow { symbol, hours },
                &format!(
                    "binance: {symbol} is delivered in {hours} h and takes no OPENING order inside its last 24 h: \
                     the venue settles a position at the delivery and the engine books no settlement, so it would \
                     hold a position the venue closed. A reduce-only order is still taken; open the next expiry \
                     instead; order refused"
                ),
            );
        }
        renders(
            &RefusalBinanceOrder::Delivered { symbol },
            &format!(
                "binance: {symbol} was delivered at its expiry and no longer trades; order refused"
            ),
        );
    }
    for x in FIGURES {
        renders(
            &RefusalBinanceOrder::TrailByPrice { trail: x },
            &format!(
                "binance trails by a percent, never by a price (a trail of {x} was asked); order refused"
            ),
        );
        renders(
            &RefusalBinanceOrder::SpotTrailNotBips { percent: x },
            &format!(
                "binance spot trails in whole basis points (0.01%): a trail of {x}% is not one; order refused"
            ),
        );
        let range = crate::execution::rest::algo::CALLBACK_RATE_RANGE;
        renders(
            &RefusalBinanceOrder::PerpTrailOutside { percent: x },
            &format!(
                "binance's perpetual trails by {}% to {}% (`callbackRate`): a trail of {x}% is outside it; order \
                 refused",
                range.start(),
                range.end()
            ),
        );
        renders(
            &RefusalBinanceOrder::DisplayQtyNotPositive { shown: x },
            &format!("the display quantity {x} is not a number above zero; order refused"),
        );
    }
}

#[test]
fn every_kind_and_lifetime_variant_renders_back_to_its_old_words() {
    let tifs = [TimeInForce::Gtd, TimeInForce::Ioc, TimeInForce::Fok, TimeInForce::Day];
    for tif in tifs.map(TimeInForce::as_word) {
        renders(
            &RefusalBinanceOrder::StopLimitGtcOnly { tif },
            &format!("binance rests a stop_limit GTC only (`{tif}` was asked); order refused"),
        );
        renders(
            &RefusalBinanceOrder::TakeProfitLimitGtcOnly { tif },
            &format!(
                "binance rests a take_profit with a limit GTC only (`{tif}` was asked); order refused"
            ),
        );
    }
    for kind in kinds() {
        renders(
            &RefusalBinanceOrder::UnbuiltKind { kind: kind.clone() },
            &format!("binance builds no `{kind}` order; order refused"),
        );
        renders(
            &RefusalBinanceOrder::CoinMNoAlgo { kind: kind.clone() },
            &format!(
                "binance COIN-M builds no `{kind}` order: dapi has no Algo Service and its own conditional types \
                 are unmeasured; order refused"
            ),
        );
        for tif in tifs.map(TimeInForce::as_word) {
            renders(
                &RefusalBinanceOrder::SpotIcebergGtcLimitOnly { kind: kind.clone(), tif },
                &format!(
                    "binance spot shows part of a LIMIT, STOP_LOSS_LIMIT or TAKE_PROFIT_LIMIT resting GTC only (an \
                     iceberg `{kind}` `{tif}` was asked); order refused"
                ),
            );
        }
    }
    let terms =
        vike_model::order_terms_refusal(&OrderType::Stop, None, None, None, None, None, None)
            .expect("a stop with no trigger is refused on its terms");
    renders(
        &RefusalBinanceOrder::TermsRefused { why: terms.clone() },
        &format!("{terms}; order refused"),
    );
}

#[test]
fn every_words_variant_renders_back_to_its_old_words() {
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &RefusalBinanceOrder::CoinMUnmounted { symbol: w(), why: w() },
            &format!(
                "binance: cannot mount the COIN-M (coin-margined) contract {words:?}: {words}. Its grid, its face \
                 (contractSize US dollars a contract) and its settle coin are its row's, and a guess would size \
                 every order wrong, so nothing is sent (the account is retried at its next start)"
            ),
        );
        renders(
            &RefusalBinanceOrder::ReplaceUnread { cause: w(), why: w() },
            &format!("{words} (order state unknown, status query failed: {words}; resync pending)"),
        );
        renders(
            &RefusalBinanceOrder::ReplaceGone { cause: w() },
            &format!("cancel-replace: the order is gone at the venue ({words})"),
        );
        renders(
            &RefusalBinanceOrder::ReplaceCancelLanded { cause: w() },
            &format!("cancel-replace: the cancel landed, the replacement did not ({words})"),
        );
        for (venue, this, other) in [("binance", "perp", "spot"), ("aster", "spot", "perp")] {
            renders(
                &RefusalBinanceOrder::OtherLane { venue, label: w(), this, other },
                &format!(
                    "{venue}: cannot sign {words:?}: this account's engine runs the {this} lane and {words:?} is \
                     a {other} symbol; the {other} lane has no user-data stream here, so its fills would never \
                     arrive. The order was not sent"
                ),
            );
        }
        renders(
            &RefusalBinanceOrder::NoGrid { label: w() },
            &format!(
                "binance: cannot sign {words:?}: exchangeInfo has no usable grid for it (unknown symbol, a symbol \
                 this account's network does not list (the demo list is shorter than mainnet's, TradFi \
                 perpetuals above all), or the venue was unreachable); the order was not sent"
            ),
        );
        let ours = vike_model::Asset::from_word("BTC").expect("a coin word");
        renders(
            &RefusalBinanceOrder::OtherSettleCoin { label: w(), theirs: w(), ours },
            &format!(
                "binance: {words:?} settles in {words} but this engine keeps its books in BTC, and one engine \
                 holds one settle coin (the venue keeps one wallet per coin), so the order was not sent. Use an \
                 account mounted on a contract of that coin"
            ),
        );
        renders(
            &RefusalBinanceOrder::NotCoinM { label: w(), ours },
            &format!(
                "binance: {words:?} is not a COIN-M contract, but this engine is mounted on one and keeps its \
                 books in BTC: an engine counts money one way, so the order was not sent. Use an account mounted \
                 on a USDⓈ-M contract"
            ),
        );
        renders(
            &RefusalBinanceOrder::CoinMOnLinear { label: w(), theirs: w() },
            &format!(
                "binance: {words:?} is a COIN-M (coin-margined, {words}) contract and this engine is mounted on a \
                 USDⓈ-M one: an engine counts money one way, so the order was not sent. Use an account mounted \
                 on a COIN-M contract of that coin"
            ),
        );
        renders(
            &RefusalBinanceOrder::HedgeLive { msg: w() },
            &format!(
                "binance: the account is in HEDGE position mode and this adapter orders ONE-WAY (positionSide \
                 BOTH), so the venue refuses the order (-4061: {words}). The bridge changes no LIVE account's \
                 mode: choose One-way Mode in the Binance Futures preferences (Binance allows it only while the \
                 account holds no position and no resting order on any symbol), then send the order again"
            ),
        );
        renders(
            &RefusalBinanceOrder::HedgeDemo { msg: w() },
            &format!(
                "binance: the account is in HEDGE position mode and this adapter orders ONE-WAY (positionSide \
                 BOTH), so the venue refuses the order (-4061: {words}). The bridge switches the account to one-way \
                 by itself at start when it holds no position and no resting order on any symbol; this one still \
                 is in hedge mode, so something blocked the switch (see the start's log): close the positions and \
                 cancel the orders, then set the account's `active` off and on (or choose One-way Mode in the \
                 Binance Futures preferences)"
            ),
        );
        renders(
            &RefusalBinanceOrder::HedgeSwitched { msg: w() },
            &format!(
                "binance: the venue refused this order because the account was in HEDGE position mode and this \
                 adapter orders ONE-WAY (positionSide BOTH) (-4061: {words}). The bridge has switched the account \
                 to one-way just now (it held no position and no resting order): send the order again"
            ),
        );
        renders(
            &RefusalBinanceOrder::HedgeNowOneWay { msg: w() },
            &format!(
                "binance: the venue refused this order because the account was in HEDGE position mode and this \
                 adapter orders ONE-WAY (positionSide BOTH) (-4061: {words}). The account reads ONE-WAY now (it \
                 was switched a moment ago): send the order again"
            ),
        );
        renders(
            &RefusalBinanceOrder::HedgeSwitchRefused { why: w(), msg: w() },
            &format!("{words} (this order: -4061: {words})"),
        );
        renders(
            &RefusalBinanceOrder::TradfiAgreement { symbol: w(), msg: w() },
            &format!(
                "binance: Binance requires the TradFi-Perps agreement for {words} (-4411: {words}): accept it once \
                 in the Binance app (Futures → TradFi), then send again. The bridge never signs it, on a demo \
                 account either"
            ),
        );
        let reached = |fix: &str| {
            format!(
                "binance: the venue refused the order (-2027: {words}). On an account that never traded the symbol \
                 this is the venue's default leverage being above the symbol's own maximum (a TradFi equity \
                 perpetual is capped near 5x): {fix}"
            )
        };
        renders(
            &RefusalBinanceOrder::PositionAtLeverageDemo { msg: w() },
            &reached(
                "a DEMO account's symbol is given a leverage by the bridge before its first order, so this order is \
                 bigger than the symbol's current leverage allows: send it smaller, or lower the leverage",
            ),
        );
        renders(
            &RefusalBinanceOrder::PositionAtLeverageLive { msg: w() },
            &reached(
                "set a leverage for the symbol in the Binance app (the bridge writes no LIVE account's leverage for \
                 a symbol it never traded), or, if the symbol has traded, send the order smaller or lower the \
                 leverage",
            ),
        );
    }
}

/// The COIN-M transport's own refusals ride a `VenueApiError` to the submit path and come back as OUR variants,
/// never the venue's `Said`; a venue's words with the same code stay the venue's.
#[test]
fn the_coin_m_transports_own_words_are_never_the_venues() {
    use crate::execution::rest::coin_m::{E_NO_ALGO_SERVICE, E_NO_QUANTO_BOOK, NO_QUANTO_BOOK};
    use vike_venues::venue_urls::UrlType;
    let own =
        |code, msg: &str| crate::account::modes::order_reject_reason(code, msg, UrlType::Demo);
    let quanto = own(E_NO_QUANTO_BOOK, NO_QUANTO_BOOK);
    assert_eq!(quanto.to_string(), NO_QUANTO_BOOK);
    assert_eq!(quanto.checked_error(), RefusalBinanceOrder::NoQuantoBook.checked_error());
    let algo = RefusalBinanceOrderId::NoAlgoService.template();
    assert_eq!(
        own(E_NO_ALGO_SERVICE, algo).checked_error(),
        RefusalBinanceOrder::NoAlgoService.checked_error()
    );
    let said = own(E_NO_ALGO_SERVICE, "other words");
    assert_eq!(said.to_string(), "other words");
    assert_eq!(
        said.checked_error(),
        vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said { words: "other words".into() }
            .checked_error()
    );
}

/// **Every order refusal this crate's producers (aster's, through `crate::family`) put on an event declares the outcome
/// the catalog id beside it said** (`vike_bridge_core::error_table::outcome_of_refusal_id`): with the id no longer
/// written beside an `error`, the error alone says whether the order may be live. One row per producer pair; a variant
/// produced under two ids is two rows. Another crate's variant under a differing id is not here: vike-execution's
/// `OrderKeyNotInTable` (`order.not_sent` at `crate::family::execution::signed_rest::unnamed_refusal` and the two
/// modifies' `modify_not_sent`, declared `Refused`) is that crate's to settle.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use crate::execution::rest::coin_m::{E_NO_ALGO_SERVICE, E_NO_QUANTO_BOOK, own_refusal};
    use RefusalBinanceOrderId as Id;
    use vike_bridge_core::refusals::{RefusalBridgeCoreOrder, RefusalBridgeCoreOrderId as Core};
    use vike_bridge_core::transport::E_TIMEOUT_AMBIGUOUS;
    use vike_model::RefusalOrderId as Was;
    use vike_venues::venue_urls::UrlType;
    let mut rows: Vec<(&str, vike_utility::errors::FailureOutcome, Was)> = [
        (Id::GtdNoExpiry, Was::NotSent), // `crate::execution::rest::perp::deny_invalid_gtd`
        (Id::GtdPastMax, Was::NotSent),
        (Id::GtdTooSoon, Was::NotSent),
        (Id::DeliveryWindow, Was::NotSent), // `crate::execution::rest::perp::deny_delivery`
        (Id::Delivered, Was::NotSent),
        (Id::TermsRefused, Was::NotSent), // `crate::execution::rest::perp::deny_unbuilt_kind`: a trigger's terms
        (Id::TermsRefused, Was::VenueCapability), // the same gate: a trailing order's terms
        (Id::StopLimitGtcOnly, Was::VenueCapability),
        (Id::TakeProfitLimitGtcOnly, Was::VenueCapability),
        (Id::TrailByPrice, Was::VenueCapability),
        (Id::SpotTrailNotBips, Was::VenueCapability),
        (Id::PerpTrailOutside, Was::VenueCapability),
        (Id::UnbuiltKind, Was::VenueCapability),
        (Id::PerpNoIceberg, Was::VenueCapability),
        (Id::DisplayQtyNotPositive, Was::VenueCapability),
        (Id::SpotIcebergGtcLimitOnly, Was::VenueCapability),
        (Id::NoQuantoBookNotSent, Was::VenueCapability), // `crate::execution::rest::coin_m::deny_unbuilt`
        (Id::CoinMNoAlgo, Was::VenueCapability),
        (Id::CoinMNoGtd, Was::VenueCapability),
        (Id::CoinMUnmounted, Was::NotSent), // `VenueRestRefusing`'s submit (`crate::execution`)
        (Id::CoinMUnmounted, Was::VenueCapability), // `VenueRestRefusing`'s modify
        (Id::StopModify, Was::NotSent),     // `refuse_stop_modify`: `modify_not_sent`
        (Id::AlgoRejected, Was::VenueRefused), // `crate::execution::rest::algo`'s `terminal_event`
        (Id::AlgoRejectedInGap, Was::VenueRefused),
        (Id::SpotModifyLimitOnly, Was::VenueCapability), // `VenueRestBinanceSpot::modify_order`
        (Id::SpotModifyNotPositive, Was::NotSent),
        (Id::ReplaceUnread, Was::OutcomeUnknown), // `settle_replace`
        // `settle_replace`'s `OrderCanceled` ends (no id: the order is over, so unmarked `Refused`)
        (Id::ReplaceGone, Was::VenueRefused),
        (Id::ReplaceCancelLanded, Was::VenueRefused),
        // a per-symbol client factory's failure (`VenueFailure::own` coded `0`): the router's submit (`refused`),
        // modify (`modify_not_sent`) and cancel (`cancel_rejected_by`) all said `order.not_sent`
        (Id::OtherLane, Was::NotSent), // `crate::family::execution::dispatch::lane_symbol`
        (Id::NoGrid, Was::NotSent),    // `crate::execution`'s `no_grid_reason`
        (Id::OtherSettleCoin, Was::NotSent), // `crate::execution`'s `coin_fence`
        (Id::NotCoinM, Was::NotSent),
        (Id::CoinMOnLinear, Was::NotSent),
        (Id::ReportedRejected, Was::VenueRefused), // `crate::family::execution::confirm::found_events`
        (Id::BatchReject, Was::VenueRefused), // `crate::family::execution::signed_rest::send_batch_run`
        // the perp submit's refusal of a venue code (`crate::account::modes::reject_reason`)
        (Id::HedgeLive, Was::VenueRefused),
        (Id::HedgeDemo, Was::VenueRefused),
        (Id::HedgeSwitched, Was::VenueRefused),
        (Id::HedgeNowOneWay, Was::VenueRefused),
        (Id::HedgeSwitchRefused, Was::VenueRefused),
        (Id::TradfiAgreement, Was::VenueRefused),
        (Id::PositionAtLeverageDemo, Was::VenueRefused),
        (Id::PositionAtLeverageLive, Was::VenueRefused),
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    .collect();
    // `VenueRestRefusing` of a name with no lane name (submit, modify), and a per-symbol client factory's
    // `FamilyExecutionSpec::lane_name` (submit, modify, cancel: `order.not_sent` each)
    let name = RefusalBinanceNameId::NotKept;
    rows.extend(
        [Was::NotSent, Was::VenueCapability].map(|was| (name.word(), name.failure_outcome(), was)),
    );
    for (id, was) in [
        (Core::RejectedInGap, Was::VenueRefused), // `crate::family::execution::resync`'s two replays
        (Core::Said, Was::VenueRefused), // the spot stream's `REJECTED`, a stop's `rm`, a batch element's words
        (Core::SaidOutcomeUnknown, Was::OutcomeUnknown), // `settle_replace`: a read that settles nothing
    ] {
        rows.push((id.word(), id.failure_outcome(), was));
    }
    // The transport's own refusals, read back under their local codes (`own_refusal`): a modify's
    // (`crate::transport::error_codes::modify_failed`), a cancel's (`VenueFailure::own` in the perp's
    // `cancel_order_typed`) and a submit's (`crate::account::modes::order_reject_reason`), each under `err.refusal()`.
    for (code, id) in [(E_NO_QUANTO_BOOK, Id::NoQuantoBook), (E_NO_ALGO_SERVICE, Id::NoAlgoService)]
    {
        let err = VenueApiError { code, msg: id.template().to_string(), http_status: None };
        let why = own_refusal(err.code, &err.msg).expect("the transport's own words");
        assert_eq!(why.id(), id);
        rows.push((why.id().word(), why.id().failure_outcome(), err.refusal()));
    }
    // A failed call's words by its code, under the id its code names (the submit's and the batch's error arms through
    // each client's `refusal`, the spot modify's refusal, `settle_replace`'s cause): `0` never reached the venue, a
    // venue code is its answer, a cause left open is OUTCOME UNKNOWN.
    for code in [0, -2010, -2021, -2022, E_TIMEOUT_AMBIGUOUS] {
        let err = VenueApiError { code, msg: "m".into(), http_status: None };
        let words = RefusalBridgeCoreOrder::words_of(&err);
        rows.push((words.id().word(), words.id().failure_outcome(), err.refusal()));
        if code != E_TIMEOUT_AMBIGUOUS {
            // the perp's own reading of a venue code it has no sentence for is the same carrier
            let perp = crate::account::modes::order_reject_reason(code, "m", UrlType::Demo);
            assert_eq!(perp.checked_error(), words.checked_error(), "{code}");
        }
    }
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
