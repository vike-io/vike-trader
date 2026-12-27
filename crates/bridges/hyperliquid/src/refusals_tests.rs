//! **Every hyperliquid order refusal renders back to its words** (decision 0319): each [`RefusalHyperliquidOrder`]
//! variant, built at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for
//! byte), and its `Display` is the sentence its site wrote before it was typed, spelled out inline here.

use super::*;
use vike_model::OrderType;

/// Words a venue (or a reader of ours) may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{words} is {not} a hole", "hyperliquid REFUSES \"BTC\"", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const FIGURES: [f64; 7] = [-0.0, 3.0, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

fn renders(refusal: &RefusalHyperliquidOrder) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
}

#[test]
fn every_words_variant_renders_back_to_its_old_words() {
    for words in WORDS {
        let w = || words.to_string();
        let testnet = format!(
            "unknown symbol {words}: Hyperliquid's testnet list has no such coin (the network this \
             account trades on; the testnet list is not mainnet's)"
        );
        let mainnet = format!(
            "unknown symbol {words}: Hyperliquid's mainnet list has no such coin (the network this \
             account trades on)"
        );
        for (refusal, old) in [
            (RefusalHyperliquidOrder::UnknownSymbolTestnet { symbol: w() }, testnet.clone()),
            (
                RefusalHyperliquidOrder::UnknownSymbolTestnetUnnamed { symbol: w(), why: w() },
                format!("{testnet}; {words}"),
            ),
            (RefusalHyperliquidOrder::UnknownSymbolMainnet { symbol: w() }, mainnet.clone()),
            (
                RefusalHyperliquidOrder::UnknownSymbolMainnetUnnamed { symbol: w(), why: w() },
                format!("{mainnet}; {words}"),
            ),
            (
                RefusalHyperliquidOrder::TriggerByNotMark { source: w() },
                format!(
                    "trigger_by {words} is not supported on hyperliquid — triggers evaluate \
                     against MARK by venue law; order refused, never silently coerced"
                ),
            ),
            (
                RefusalHyperliquidOrder::StopWithoutTrigger { symbol: w() },
                format!("stop order for {words} without a trigger_price"),
            ),
            (
                RefusalHyperliquidOrder::NoMid { symbol: w() },
                format!("no mid available to emulate a market order for {words}"),
            ),
            (
                RefusalHyperliquidOrder::CrossSwitchFailed {
                    coin: w(),
                    why: vike_bridge_core::refusals::CarriedReason::of(
                        &vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said { words: w() },
                    ),
                },
                format!(
                    "{words} is held in ISOLATED margin on this account and the switch to cross \
                     failed ({words}); the engine margins cross, so the order was not sent. Set \
                     {words} to cross margin in the Hyperliquid app, or retry"
                ),
            ),
            (
                RefusalHyperliquidOrder::CrossSwitchNotOk { answer: w() },
                format!("the venue's answer was not `ok`: {words}"),
            ),
            (
                RefusalHyperliquidOrder::CrossSwitchTimedOut { words: w() },
                format!(
                    "the request timed out after it was sent, so whether it applied is unknown ({words})"
                ),
            ),
            (
                RefusalHyperliquidOrder::WireCancelUnknownCoin { coin: w() },
                format!(
                    "the order rests on coin {words}, which the loaded symbology does not know, so its \
                     asset is unknown; cancel it at the venue"
                ),
            ),
            (
                RefusalHyperliquidOrder::CancelTimedOut { words: w() },
                format!(
                    "cancel outcome unknown (timed out after send; the venue may have applied it): {words}"
                ),
            ),
        ] {
            renders(&refusal);
            assert_eq!(refusal.to_string(), old);
        }
    }
    // The trigger source travels as its `Debug` word, as the old `{source:?}` wrote it.
    for source in [vike_model::TriggerBy::Last, vike_model::TriggerBy::Index] {
        let refusal = RefusalHyperliquidOrder::TriggerByNotMark { source: format!("{source:?}") };
        renders(&refusal);
        assert!(
            refusal.to_string().starts_with(&format!("trigger_by {source:?} is not supported"))
        );
    }
}

#[test]
fn every_kind_variant_renders_back_to_its_old_words() {
    let mut kinds = OrderType::KNOWN.to_vec();
    kinds.extend(WORDS.iter().map(|w| OrderType::Unrecognized(w.to_string())));
    for kind in kinds {
        let order_type = || kind.clone();
        for (refusal, old) in [
            (
                RefusalHyperliquidOrder::UnsupportedKind { order_type: order_type() },
                format!("unsupported order_type `{kind}` on hyperliquid; order refused"),
            ),
            (
                RefusalHyperliquidOrder::StopLimitNeedsBothPrices { order_type: order_type() },
                format!(
                    "{kind} needs a trigger_price and a limit price on hyperliquid; order refused, never sent \
                     as a plain limit or a stop-market"
                ),
            ),
            (
                RefusalHyperliquidOrder::PostOnlyNeedsLimit { order_type: order_type() },
                format!(
                    "time_in_force PostOnly needs a plain limit order on hyperliquid (a {kind} order would \
                     take liquidity); order refused"
                ),
            ),
            (
                RefusalHyperliquidOrder::NoPrice { order_type: order_type() },
                format!("{kind} order without a price"),
            ),
        ] {
            renders(&refusal);
            assert_eq!(refusal.to_string(), old);
        }
    }
}

#[test]
fn every_figure_variant_renders_back_to_its_old_words() {
    for qty in FIGURES {
        for sz_decimals in [0, 5, u32::MAX] {
            let refusal = RefusalHyperliquidOrder::SizeBelowStep { qty, sz_decimals };
            renders(&refusal);
            assert_eq!(
                refusal.to_string(),
                format!("size {qty} rounds below the {sz_decimals}-dp step")
            );
        }
    }
}

/// The unit variants: the sentences their sites wrote inline.
#[test]
fn every_fixed_variant_renders_back_to_its_old_words() {
    for (refusal, old) in [
        (RefusalHyperliquidOrder::SideZero, "order side is 0 (neither buy nor sell)"),
        (
            RefusalHyperliquidOrder::TrailingNoCloid,
            "trailing is not placed on hyperliquid: its trailingStop action carries no order client id \
             (cloid), so the order's updates, fills, cancel and restart could not be tied to this \
             order; order refused",
        ),
        (
            RefusalHyperliquidOrder::NoTrailingLimit,
            "hyperliquid has no trailing limit order (its trailing stop fires a market order); \
             trailing_limit refused",
        ),
        (RefusalHyperliquidOrder::TriggerRoundsToZero, "trigger price rounds to zero"),
        (RefusalHyperliquidOrder::CrossSwitchNoReason, "the venue refused it without a reason"),
        (RefusalHyperliquidOrder::PriceRoundsToZero, "price rounds to zero"),
        (RefusalHyperliquidOrder::NoCancelMapping, "no local order mapping to cancel"),
        (
            RefusalHyperliquidOrder::WireCancelListUnread,
            "the venue's open-order list could not be read, so the order was not cancelled",
        ),
        (
            RefusalHyperliquidOrder::WireCancelNotListed,
            "no resting order of this account carries that cloid (already gone or \
             filled?); nothing was sent",
        ),
        (
            RefusalHyperliquidOrder::WireCancelListedTwice,
            "that cloid is listed more than once, so which order it names is unknown; \
             nothing was sent, cancel it at the venue",
        ),
        (RefusalHyperliquidOrder::CancelRequestFailed, "cancel request failed"),
        (RefusalHyperliquidOrder::CancelNotConfirmed, "cancel not confirmed"),
        (RefusalHyperliquidOrder::NoRestingOrder, "no resting venue order to modify"),
        (
            RefusalHyperliquidOrder::PreviousModifyUnknown,
            "modify refused: outcome of the previous modify unknown, requery pending",
        ),
        (RefusalHyperliquidOrder::ModifyRequestFailed, "modify request failed"),
        (RefusalHyperliquidOrder::ModifyRejectedNoWords, "modify rejected"),
        (RefusalHyperliquidOrder::OrderRequestFailed, "order request failed"),
        (RefusalHyperliquidOrder::OrderRejectedNoWords, "order rejected"),
        (
            RefusalHyperliquidOrder::ConfirmSendsNoOrders,
            "the hyperliquid confirm client sends no orders",
        ),
        (
            RefusalHyperliquidOrder::ConfirmSendsNoCancels,
            "the hyperliquid confirm client sends nothing",
        ),
    ] {
        renders(&refusal);
        assert_eq!(refusal.to_string(), old);
    }
}

/// **Each order refusal declares the outcome the catalog id its events carried said** (SPEC_NO_TEXT §5: beside an
/// `error` the id is no longer written, so the error alone says whether the order may be live): one row per producer
/// pair, the variant and the id its event carried there.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalHyperliquidOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    let ours = [
        // `crate::execution::state`'s `build_order_wire`, refused unsent by `ExecutionState::submit` and `modify`
        (Id::SideZero, Was::NotSent),
        (Id::UnknownSymbolTestnet, Was::NotSent),
        (Id::UnknownSymbolTestnetUnnamed, Was::NotSent),
        (Id::UnknownSymbolMainnet, Was::NotSent),
        (Id::UnknownSymbolMainnetUnnamed, Was::NotSent),
        (Id::SizeBelowStep, Was::NotSent),
        (Id::TrailingNoCloid, Was::NotSent),
        (Id::NoTrailingLimit, Was::NotSent),
        (Id::UnsupportedKind, Was::NotSent),
        (Id::StopLimitNeedsBothPrices, Was::NotSent),
        (Id::PostOnlyNeedsLimit, Was::NotSent),
        (Id::TriggerByNotMark, Was::NotSent),
        (Id::StopWithoutTrigger, Was::NotSent), // `build_trigger_kind`
        (Id::TriggerRoundsToZero, Was::NotSent),
        (Id::NoMid, Was::NotSent),
        (Id::NoPrice, Was::NotSent),
        (Id::PriceRoundsToZero, Was::NotSent),
        (Id::CrossSwitchFailed, Was::NotSent), // `submit`'s `ensure_cross`
        // Not rows: `CrossSwitchNoReason`, `CrossSwitchNotOk` and `CrossSwitchTimedOut` are only ever
        // `CrossSwitchFailed`'s `why`, never the id an event carries.
        (Id::NoCancelMapping, Was::NotSent), // `ExecutionState::cancel`
        // `ExecutionState::refuse_wire_cancel`
        (Id::WireCancelListUnread, Was::NotSent),
        (Id::WireCancelNotListed, Was::NotSent),
        (Id::WireCancelListedTwice, Was::NotSent),
        (Id::WireCancelUnknownCoin, Was::NotSent),
        (Id::CancelTimedOut, Was::OutcomeUnknown), // `send_cancels`
        // `map_cancel_response`
        (Id::CancelRequestFailed, Was::VenueRefused),
        (Id::CancelNotConfirmed, Was::OutcomeUnknown),
        // `ExecutionState::modify`, and its `parse_modify_reply`
        (Id::NoRestingOrder, Was::ModifyRefused),
        (Id::PreviousModifyUnknown, Was::ModifyRefused),
        (Id::ModifyRequestFailed, Was::VenueRefused),
        (Id::ModifyRejectedNoWords, Was::VenueRefused),
        // `crate::execution::event_mapper`'s `map_order_response` and `map_order_status`
        (Id::OrderRequestFailed, Was::VenueRefused),
        (Id::OrderRejectedNoWords, Was::VenueRefused),
        // `crate::execution::confirm`'s `OrderStatusRead`: `refused`, and `VenueFailure::own` coded `0`
        (Id::ConfirmSendsNoOrders, Was::NotSent),
        (Id::ConfirmSendsNoCancels, Was::NotSent),
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let shared = [
        // `submit`'s definite place failure (`words_of`, by its code: `0` unsent, else the venue's)
        (Shared::Unreached, Was::NotSent),
        // the same; `map_order_response`, `map_order_status`, `map_order_update`, `map_cancel_response`, `modify`
        (Shared::Said, Was::VenueRefused),
        // `submit`'s `too_old_to_post`, `crate::execution::actor`'s `refused_too_old`
        (Shared::TooOldToSend, Was::NotSent),
        (Shared::TooOldToModify, Was::NotSent), // `modify`'s `too_old_to_modify`
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    // Not a row: `submit` refuses a key its table did not give with vike-execution's
    // `RefusalExecutionOrder::OrderKeyNotInTable` (unmarked: Refused) under not_sent; another crate's variant, reported.
    let rows: Vec<_> = ours.into_iter().chain(shared).collect();
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
