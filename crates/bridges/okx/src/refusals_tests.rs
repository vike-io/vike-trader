//! **Every okx order refusal renders back to its words** (decision 0319): each [`RefusalOkxOrder`] variant (and the
//! two mount refusals that left `crate::execution::inverse_swap_refusal`'s `format!`), built at the edges its holes
//! take, has a `checked_error()` (the renderer writes its `Display` byte for byte), and its `Display` is the sentence
//! its `format!` wrote before it was typed, spelled out inline here.

use super::*;

/// Words a venue (or a read) may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{msg} is {not} a hole", "Order's \"side\" mismatch", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const FIGURES: [f64; 8] =
    [-0.0, 0.0, 0.04, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

fn renders(refusal: &dyn vike_errors::ErrorEnum, old: &str) {
    assert!(refusal.checked_error().is_some(), "{refusal} does not render back");
    assert_eq!(refusal.to_string(), old);
}

fn kinds() -> Vec<OrderType> {
    vec![
        OrderType::Market,
        OrderType::Stop,
        OrderType::StopLimit,
        OrderType::TakeProfit,
        OrderType::Trailing,
        OrderType::TrailingLimit,
        OrderType::Unrecognized("odd {kind} ❌".into()),
    ]
}

#[test]
fn every_unit_variant_renders_back_to_its_old_words() {
    for (refusal, old) in [
        (
            RefusalOkxOrder::ModifyFailed,
            "the venue accepted the modify and then failed it (amendResult -1): the order keeps its terms",
        ),
        (RefusalOkxOrder::BatchReject, "batch reject"),
        (
            RefusalOkxOrder::CashOnSwap,
            "okx: margin_mode=Cash denied — tdMode \"cash\" is spot-only, this adapter trades SWAP (cross/isolated)",
        ),
        (
            RefusalOkxOrder::IsolatedOnSpot,
            "okx: margin_mode=Isolated is denied on a spot pair: isolated spot margin borrows, and the engine books \
             a spot pair fully funded (cross or cash)",
        ),
        (
            RefusalOkxOrder::NoTrailingLimit,
            "okx has no trailing limit order: its trailing order (move_order_stop) places a market order when it \
             fires; a trailing_limit is refused",
        ),
        (
            RefusalOkxOrder::SpotBuyTrailing,
            "okx counts a spot market buy's size in the quote coin and documents `tgtCcy` (the base) for \
             conditional orders only; a spot BUY trailing order is refused",
        ),
    ] {
        renders(&refusal, old);
    }
}

#[test]
fn every_words_variant_renders_back_to_its_old_words() {
    for words in WORDS {
        renders(
            &RefusalOkxOrder::AlgoFailed { fail_code: words.to_string() },
            &format!("algo order failed at the trigger (failCode {words})"),
        );
        renders(
            &RefusalOkxOrder::PosSideLive { msg: words.to_string() },
            &format!(
                "{words} (usually the account is in long/short position mode and this adapter orders net \
                 positions; the bridge changes no LIVE account's mode: switch the account to Net mode \
                 in OKX's trading settings, Position mode, which OKX allows only while the account \
                 holds no position and no order, then send the order again)"
            ),
        );
        renders(
            &RefusalOkxOrder::PosSideTestnet { msg: words.to_string() },
            &format!(
                "{words} (usually the account is in long/short position mode and this adapter orders net \
                 positions; the bridge switches the account to net mode when its engine starts while the \
                 account is flat, so close the positions, cancel the orders and switch this account off \
                 and on)"
            ),
        );
        for retried in [
            RefusalOkxOrder::CashRetryRefused {
                again: words.to_string(),
                first: words.to_string(),
            },
            RefusalOkxOrder::CashRetryRefusedNotSent {
                again: words.to_string(),
                first: words.to_string(),
            },
        ] {
            renders(&retried, &format!("{words} (the same order as tdMode cross: {words})"));
        }
        renders(
            &RefusalOkxOrder::Delivered { symbol: words.to_string() },
            &format!(
                "okx: {words} was delivered at its expiry (08:00 UTC of the date in its name) and no \
                 longer trades; the order was not sent"
            ),
        );
        for hours in [i64::MIN, -1, 0, 23, i64::MAX] {
            renders(
                &RefusalOkxOrder::DeliveryWindow { symbol: words.to_string(), hours },
                &format!(
                    "okx: {words} is delivered in {hours} h and takes no OPENING order inside the last 24 h: \
                     the venue settles a position at the delivery and the engine books no settlement, so it \
                     would hold a position the venue closed. A reduce-only order is still taken; open the next \
                     expiry instead"
                ),
            );
        }
        renders(
            &RefusalOkxOrder::TakeProfitNoLimit { order: words.to_string() },
            &format!(
                "okx: this take_profit is market-if-touched (no limit price), so it has no limit to move; \
                 cancel it and place a limit-if-touched (order {words})"
            ),
        );
        renders(
            &RefusalOkxOrder::AlgoNotCanceled {
                order: words.to_string(),
                state: words.to_string(),
            },
            &format!(
                "stop {words} was not cancelled: cancel-algos did not know it but order-algo \
                 holds it in state {words}"
            ),
        );
        renders(
            &RefusalOkxMount::LinearRowUnread { symbol: words.to_string() },
            &format!(
                "okx exec REFUSES {words:?}: the instrument row could not be fetched, so its ctType is \
                 unknown and an inverse swap (a contract counted in USD) would be sized in the wrong \
                 unit — nothing is being sent until the row can be read"
            ),
        );
        renders(
            &RefusalOkxMount::NotLinearContract {
                symbol: words.to_string(),
                ct_type: words.to_string(),
            },
            &format!(
                "okx exec REFUSES {words:?}: the venue reports ctType {words:?}, a contract counted in \
                 the QUOTE currency (`ctVal` is USD on an inverse swap) and settled in the COIN (MEASURED on \
                 the demo account, 2026-10-30: a BTC-USD-SWAP round trip paid its commission in BTC and moved the \
                 account's BTC balance while its USDT balance did not move at all). This engine's ledger \
                 and the balance the reconcile pass seeds it from are USDT, so the PnL of such a contract \
                 would never reach the engine's equity — nothing is being sent. The market-data side of \
                 this instrument works. Trading it needs an engine whose ledger is that coin (decision \
                 0170's inverse engine, mounted on the inverse contract), not an admission into a USDT one."
            ),
        );
    }
}

#[test]
fn every_kind_variant_renders_back_to_its_old_words() {
    use vike_model::TimeInForce;
    for kind in kinds() {
        renders(
            &RefusalOkxOrder::NotMarketOrLimit { kind: kind.clone() },
            &format!(
                "okx's order endpoint takes market and limit orders only; a {kind} order is not \
                 built here"
            ),
        );
        for tif in [TimeInForce::Ioc, TimeInForce::Fok, TimeInForce::PostOnly, TimeInForce::Gtd] {
            renders(
                &RefusalOkxOrder::ConditionalLifetime { kind: kind.clone(), tif: tif.as_word() },
                &format!(
                    "okx places a {} as a conditional algo order whose triggered order is a \
                     good-till-cancel limit; time in force `{}` cannot be written",
                    kind,
                    tif.as_word()
                ),
            );
        }
        for order in WORDS {
            renders(
                &RefusalOkxOrder::TrailingModify { kind: kind.clone(), order: order.to_string() },
                &format!(
                    "okx cannot modify a {kind} order in place (amend-algos excludes move_order_stop); \
                     cancel it and place a new one (order {order})"
                ),
            );
        }
        renders(
            &RefusalOkxOrder::NotTriggerModify { kind: kind.clone() },
            &format!("okx's amend-algos modifies trigger orders; a {kind} order is not one"),
        );
    }
}

#[test]
fn every_figure_and_source_variant_renders_back_to_its_old_words() {
    for trail in FIGURES {
        for tick in FIGURES {
            renders(
                &RefusalOkxOrder::TrailBelowTick { trail, tick },
                &format!(
                    "okx: the trail {trail} rounds to nothing on the {tick} price grid; a trailing order \
                     needs a trail of at least one tick"
                ),
            );
        }
    }
    for source in [vike_model::TriggerBy::Mark, vike_model::TriggerBy::Index] {
        renders(
            &RefusalOkxOrder::TrailTriggerSource { source: format!("{source:?}") },
            &format!(
                "okx's trailing order states no trigger-price type (it tracks the market price); \
                 trigger_by {source:?} cannot be written"
            ),
        );
    }
    let why = vike_model::order_terms_refusal(&OrderType::Stop, None, None, None, None, None, None)
        .expect("a stop with no trigger is refused");
    renders(
        &RefusalOkxOrder::ModifiedTerms { why: why.clone() },
        &format!("okx: the modified order cannot be written: {why}"),
    );
}

/// The refusals of an instrument that gets no signing client (`crate::execution`'s `foreign_rest`, `coin_fence`): the
/// sentences each `format!` wrote, spelled out.
#[test]
fn every_sign_refusal_renders_back_to_its_old_words() {
    for words in WORDS {
        let w = || words.to_string();
        for class in ["SPOT", "FUTURES"] {
            renders(
                &RefusalOkxSign::NoClassRow { instrument: w(), class },
                &format!(
                    "okx: cannot sign {words:?}: public/instruments lists no {class} row for it (unknown, not \
                     live on this network, or the list was unreachable); the order was not sent"
                ),
            );
            renders(
                &RefusalOkxSign::TypeMismatch { instrument: w(), class, word: w() },
                &format!(
                    "okx: cannot sign {words:?}: its name reads as a {class} instrument and the venue's row says \
                     {words}; the order was not sent"
                ),
            );
        }
        renders(
            &RefusalOkxSign::NoSwapRow { instrument: w() },
            &format!(
                "okx: cannot sign {words:?}: no SWAP instrument row for it (unknown instrument, not a \
                 SWAP — this adapter trades SWAP only — or public/instruments was unreachable); the \
                 order was not sent"
            ),
        );
        renders(
            &RefusalOkxSign::NoInstType { instrument: w() },
            &format!(
                "okx: cannot sign {words:?}: the venue's row states no instType; the order was not sent"
            ),
        );
        renders(
            &RefusalOkxSign::NotLive { instrument: w(), state: w() },
            &format!(
                "okx: cannot sign {words:?}: the venue lists it as {words}, not live; the order was not sent"
            ),
        );
        renders(
            &RefusalOkxSign::QuotedOff { instrument: w(), quote: w(), ledger: w() },
            &format!(
                "okx: cannot sign {words:?}: it is quoted in {words}, and the engine's ledger is {words}, so only a \
                 {words}-quoted pair is traded; the order was not sent"
            ),
        );
        renders(
            &RefusalOkxSign::SettlesOff { instrument: w(), settle: w(), ledger: w() },
            &format!(
                "okx: cannot sign {words:?}: it settles in {words}, and only a {words}-settled future is traded \
                 (the engine's ledger is {words}); the order was not sent"
            ),
        );
        renders(
            &RefusalOkxSign::OtherCoin { instrument: w(), coin: w(), kind: w(), settles: w() },
            &format!(
                "okx: cannot sign {words:?} on this engine: it is mounted on a coin-margined contract and keeps its \
                 books in {words}, and {words} is {words} settled in {words}; one engine holds one settle coin of one \
                 kind (decision 0258). Trade it from an account mounted on it; the order was not sent"
            ),
        );
        for x in FIGURES {
            renders(
                &RefusalOkxSign::NoUsableGrid { instrument: w(), ct_val: x, lot: x, tick: x },
                &format!(
                    "okx: cannot sign {words:?}: its instrument row has no usable ctVal/lotSz/tickSz \
                     ({x}/{x}/{x}); the order was not sent"
                ),
            );
            renders(
                &RefusalOkxSign::Multiplied { instrument: w(), ct_mult: x },
                &format!(
                    "okx: cannot sign {words:?}: its contract multiplier ctMult is {x} (this adapter sizes \
                     a contract by ctVal alone); the order was not sent"
                ),
            );
        }
    }
}

/// **Every refusal an order, a cancel or a modify of this bridge carries declares the outcome the catalog id beside it
/// said** (`vike_bridge_core::error_table::assert_outcomes_kept`): an event with an `error` no longer writes that id,
/// so the error alone says whether the order may be live. One row per producer pair; a variant produced under two ids
/// is two rows.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalOkxOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    let mut rows: Vec<_> = [
        (Id::ModifyFailed, Was::VenueRefused), // `crate::execution::event_mapper`'s `modify_failed_events`
        (Id::AlgoFailed, Was::VenueRefused),   // its `map_okx_algo_order`
        (Id::BatchReject, Was::VenueRefused),  // `crate::execution::rest::batch`'s `submit_batch`
        // `crate::account::modes::explain_refusal`: a venue's code, and the cash retry coded `0` (never sent)
        (Id::PosSideLive, Was::VenueRefused),
        (Id::PosSideTestnet, Was::VenueRefused),
        (Id::CashRetryRefused, Was::VenueRefused),
        (Id::CashRetryRefusedNotSent, Was::NotSent),
        // `crate::instrument::expiry_refusal`: `crate::execution::rest`'s `submit_as`, `submit_batch`
        (Id::Delivered, Was::NotSent),
        (Id::DeliveryWindow, Was::NotSent),
        // `crate::execution::rest`'s `order_params`, `crate::execution::rest::stop_algo`'s `submit_stop_algo_as`
        (Id::CashOnSwap, Was::VenueCapability),
        (Id::IsolatedOnSpot, Was::VenueCapability),
        (Id::NotMarketOrLimit, Was::VenueCapability),
        // `crate::execution::rest::stop_algo`'s `trigger_order_refusal`, `trailing_order_refusal`
        (Id::ConditionalLifetime, Was::VenueCapability),
        (Id::NoTrailingLimit, Was::VenueCapability),
        (Id::TrailBelowTick, Was::NotSent),
        (Id::TrailTriggerSource, Was::VenueCapability),
        (Id::SpotBuyTrailing, Was::VenueCapability),
        // its `modify_algo_params` (`vike_bridge_core::rest::modify_refused`)
        (Id::TrailingModify, Was::VenueCapability),
        (Id::NotTriggerModify, Was::VenueCapability),
        (Id::TakeProfitNoLimit, Was::VenueCapability),
        (Id::ModifiedTerms, Was::NotSent),
        // its `confirm_algo_gone`: `VenueFailure::own` coded 51412, the venue's word
        (Id::AlgoNotCanceled, Was::VenueRefused),
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    .collect();
    // `crate::execution`'s `spawn_with_recorder`: `VenueRestRefusing`'s submit and modify; `not_signed`
    // (`VenueFailure::own` coded `0`); `order_params` and `submit_stop_algo_as` (an instId of no known form)
    rows.extend(
        [
            (RefusalOkxInstrumentId::NoKeptRow, Was::NotSent),
            (RefusalOkxInstrumentId::NoKeptRow, Was::VenueCapability),
            (RefusalOkxInstrumentId::UnknownForm, Was::NotSent),
            (RefusalOkxInstrumentId::UnknownForm, Was::VenueCapability),
        ]
        .map(|(id, was)| (id.word(), id.failure_outcome(), was)),
    );
    // `crate::execution`'s `foreign_rest` and `coin_fence`, through `not_signed` (coded `0`, never sent)
    rows.extend(
        [
            RefusalOkxSignId::NoClassRow,
            RefusalOkxSignId::NoSwapRow,
            RefusalOkxSignId::TypeMismatch,
            RefusalOkxSignId::NoInstType,
            RefusalOkxSignId::NotLive,
            RefusalOkxSignId::QuotedOff,
            RefusalOkxSignId::SettlesOff,
            RefusalOkxSignId::NoUsableGrid,
            RefusalOkxSignId::Multiplied,
            RefusalOkxSignId::OtherCoin,
        ]
        .map(|id| (id.word(), id.failure_outcome(), Was::NotSent)),
    );
    // `crate::execution`'s `run` (`mount_money`, `inverse_swap_refusal`): `VenueRestRefusing`'s submit and modify;
    // `foreign_rest`'s `inverse_swap_refusal` through `not_signed`
    for id in [
        RefusalOkxMountId::LinearMultiplied,
        RefusalOkxMountId::InverseRowUnread,
        RefusalOkxMountId::InverseNoSettleCoin,
        RefusalOkxMountId::InverseNoContractValue,
        RefusalOkxMountId::NotLinearContract,
    ] {
        for was in [Was::NotSent, Was::VenueCapability] {
            rows.push((id.word(), id.failure_outcome(), was));
        }
    }
    rows.extend(
        [
            // `crate::execution::event_mapper`'s `map_okx_order`, `modify_failed_events`; `submit_batch`'s row; and
            // `explain_refusal` of a venue's code
            (Shared::Said, Was::VenueRefused),
            (Shared::Unreached, Was::NotSent), // `explain_refusal` of a call coded `0`
        ]
        .map(|(id, was)| (id.word(), id.failure_outcome(), was)),
    );
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
