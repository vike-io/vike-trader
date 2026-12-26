//! **Every bybit order refusal renders back to its words** (decision 0319): each [`RefusalBybitOrder`] variant, built
//! at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for byte), and its
//! `Display` is the sentence its `format!` wrote before it was typed, spelled out inline here.

use super::*;
use vike_bridge_core::transport::VenueApiError;
use vike_marketdata::Symbol;

/// Words a venue (or a read) may say: empty, blank, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 6] =
    ["", "  ", "{msg} is {not} a hole", "order \"c1\" not exists", "ЗАКАЗ ❌", "a\nb"];

/// Whole numbers at their edges.
const WHOLE: [i64; 5] = [i64::MIN, -1, 0, 110_101, i64::MAX];

fn renders(refusal: &RefusalBybitOrder, old: &str) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
    assert_eq!(refusal.to_string(), old, "{refusal:?}");
}

fn kinds() -> Vec<OrderType> {
    vec![
        OrderType::Stop,
        OrderType::StopLimit,
        OrderType::TakeProfit,
        OrderType::MarketToLimit,
        OrderType::Trailing,
        OrderType::Unrecognized("odd {kind} ❌".into()),
    ]
}

/// `crate::transport::client::FailedRequest`'s words, as its `Display` wrote them before they were typed.
#[test]
fn a_failed_request_is_said_as_before() {
    for words in WORDS {
        for code in WHOLE {
            let failed = crate::transport::client::FailedRequest::new(
                "POST",
                "/v5/order/amend",
                &[("symbol", serde_json::json!(words)), ("qty", serde_json::json!(0.003))],
                VenueApiError { code, msg: words.to_string(), http_status: None },
            );
            let request = format!("bybit POST /v5/order/amend (symbol {words}, qty 0.003)");
            let old = if words.trim().is_empty() {
                format!("{request}: venue error {code} (empty message)")
            } else {
                format!("{request}: venue error {code}, message {words:?}")
            };
            renders(&failed.refusal(), &old);
            assert_eq!(failed.to_string(), old);
        }
    }
}

#[test]
fn every_kind_variant_renders_back_to_its_old_words() {
    for symbol in ["BTCUSDT", "ЖЁЛТЫЙUSDT", "{symbol}"] {
        for kind in kinds() {
            let (k, s) = (kind.clone(), symbol.to_string());
            renders(
                &RefusalBybitOrder::SpotStopUnbuilt { kind: k.clone(), symbol: s.clone() },
                &format!(
                    "bybit: a {kind} order on the spot pair {symbol} is not built (the spot book's conditional order \
                     is another wire than the derivatives'); nothing was sent. Rest a limit order, or trade the \
                     perpetual for a protective stop"
                ),
            );
            for by in [vike_model::TriggerBy::Mark, vike_model::TriggerBy::Index] {
                renders(
                    &RefusalBybitOrder::SpotTriggerSource {
                        kind: k.clone(),
                        symbol: s.clone(),
                        by: format!("{by:?}"),
                    },
                    &format!(
                        "bybit: a {kind} order on the spot pair {symbol} triggers on the last price only (the spot \
                         conditional order names no trigger source); a {by:?} price trigger is not built, nothing \
                         was sent"
                    ),
                );
            }
        }
    }
    for kind in kinds() {
        renders(
            &RefusalBybitOrder::UnbuiltKind { kind: kind.clone() },
            &format!("bybit: a {kind} order is not built by this bridge; nothing was sent"),
        );
        for tif in [
            vike_model::TimeInForce::Gtd,
            vike_model::TimeInForce::Day,
            vike_model::TimeInForce::AtOpen,
            vike_model::TimeInForce::AtClose,
        ] {
            let word = format!("{tif:?}");
            renders(
                &RefusalBybitOrder::ConditionalLimitLifetime {
                    kind: kind.clone(),
                    tif: word.clone(),
                },
                &format!(
                    "bybit: a {kind} order with the lifetime {tif:?} is not built (its conditional limit carries \
                     no such timeInForce, and it would rest GTC); nothing was sent"
                ),
            );
            renders(
                &RefusalBybitOrder::ConditionalAuction { kind: kind.clone(), tif: word },
                &format!(
                    "bybit: a {kind} order with the lifetime {tif:?} is not built (bybit has no auction, and it \
                     would fire as a plain conditional); nothing was sent"
                ),
            );
        }
    }
}

#[test]
fn every_delivery_variant_renders_back_to_its_old_words() {
    for symbol in [Symbol::new("BTCUSDT_261106"), Symbol::new("ЖЁЛТЫЙ_261106")] {
        for hours in WHOLE {
            renders(
                &RefusalBybitOrder::DeliveryWindow { symbol, hours },
                &format!(
                    "bybit: {symbol} delivers in {hours} h and takes no OPENING order inside its last day: the venue \
                     closes every position at delivery and this adapter does not fold that settlement. A reduce-only \
                     order is still taken; trade the next one. Nothing was sent"
                ),
            );
        }
        renders(
            &RefusalBybitOrder::Delivered { symbol },
            &format!("bybit: {symbol} was delivered and no longer trades; nothing was sent"),
        );
    }
}

#[test]
fn every_words_variant_renders_back_to_its_old_words() {
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &RefusalBybitOrder::HedgeLive { symbol: w(), msg: w() },
            &format!(
                "bybit: {words} is in HEDGE position mode and this adapter orders ONE-WAY (every order names \
                 positionIdx 0), so the venue refuses the order (10001: {words}). The bridge changes no LIVE \
                 account's mode: switch {words} to One-Way position mode in Bybit's contract trading settings \
                 (Bybit allows it only while the symbol holds no position and no resting order), then send the \
                 order again"
            ),
        );
        renders(
            &RefusalBybitOrder::CollateralOff { symbol: w(), coin: w(), answer: w() },
            &format!(
                "bybit: {words} is margined in {words}, and Bybit's unified account trades a coin-margined contract \
                 only with {words} switched on as collateral (the venue answers 110101). The venue's answer: \
                 {words}. Nothing was sent; switch {words} on as collateral in Bybit (Assets, Collateral) and send \
                 the order again"
            ),
        );
        for carrier in [
            RefusalBybitOrder::ModeRefused { why: w() },
            RefusalBybitOrder::NoClient { why: w() },
            RefusalBybitOrder::Unmounted { why: w() },
        ] {
            renders(&carrier, words);
        }
    }
}

/// **Every refusal an order, a cancel or a modify of this bridge carries declares the outcome the catalog id beside it
/// said** (`vike_bridge_core::error_table::assert_outcomes_kept`): an event with an `error` no longer writes that id,
/// so the error alone says whether the order may be live. One row per producer pair; a variant produced under two ids
/// is two rows. `FailedRequest`'s words are judged through the producer itself, by the failed call's code.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalBybitOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    let mut rows: Vec<_> = [
        // `crate::execution::rest::VenueRestBybit`'s `spot_stop_refusal`
        (Id::SpotStopUnbuilt, Was::VenueCapability),
        (Id::SpotTriggerSource, Was::VenueCapability),
        (Id::UnbuiltKind, Was::VenueCapability), // its `unbuilt_kind_refusal`
        // its `conditional_time_in_force_refusal`
        (Id::ConditionalLimitLifetime, Was::VenueCapability),
        (Id::ConditionalAuction, Was::VenueCapability),
        (Id::DeliveryWindow, Was::NotSent), // its `delivery_refusal`
        (Id::Delivered, Was::NotSent),
        // its `order_refused` (`crate::account::modes::order_reject_reason`): the venue's 10001, 110101
        (Id::HedgeLive, Was::VenueRefused),
        (Id::CollateralOff, Was::VenueRefused),
        // `crate::execution::rest::per_symbol`'s `submit_with` (`vike_bridge_core::rest::refused`)
        (Id::ModeRefused, Was::NotSent),
        (Id::NoClient, Was::NotSent),
        // `crate::execution`'s `no_client` (`foreign_rest_factory`): the router's modify
        // (`vike_bridge_core::rest::modify_not_sent`)
        (Id::NoClient, Was::NotSent),
        // `crate::execution`'s `spawn_with_recorder`: `VenueRestRefusing`'s submit and modify
        (Id::Unmounted, Was::NotSent),
        (Id::Unmounted, Was::VenueCapability),
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    .collect();
    // `crate::execution`'s `run`: `VenueRestRefusing`'s submit and modify
    rows.extend(
        [
            (RefusalBybitSymbolId::NotSigned, Was::NotSent),
            (RefusalBybitSymbolId::NotSigned, Was::VenueCapability),
            (RefusalBybitSymbolId::CoinMarginedRowUnknown, Was::NotSent),
            (RefusalBybitSymbolId::CoinMarginedRowUnknown, Was::VenueCapability),
        ]
        .map(|(id, was)| (id.word(), id.failure_outcome(), was)),
    );
    rows.extend(
        [
            // `crate::execution::event_mapper`'s `map_order`, `crate::execution::resync`'s replay: a `Rejected` row
            (Shared::Said, Was::VenueRefused),
            (Shared::TooOldToSend, Was::NotSent), // `submit_with`'s `too_old_to_post`
        ]
        .map(|(id, was)| (id.word(), id.failure_outcome(), was)),
    );
    // `crate::transport::client::FailedRequest`'s `refusal` beside its code's id (`VenueApiError::refusal`): a submit's
    // `order_refused` and a cancel's `cancel_order_typed` (any code but the lost reply), the modify's `amend` (a
    // venue's code). Never sent (`0`) always carries the transport's words; a venue's code may carry none.
    for (code, msg) in [
        (0, "network error: dns failed"),
        (10001, "params error"),
        (10001, ""),
        (404, "m"),
        (-9_001, "m"),
    ] {
        let error = VenueApiError { code, msg: msg.to_string(), http_status: None };
        let failed =
            crate::transport::client::FailedRequest::new("POST", "/v5/order/create", &[], error);
        let why = failed.refusal();
        rows.push((why.id().word(), why.id().failure_outcome(), failed.error.refusal()));
    }
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
