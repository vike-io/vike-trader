//! **Every polymarket order refusal renders back to its words** (decision 0319): each [`RefusalPolymarketOrder`]
//! variant, built at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for
//! byte), and its `Display` is the sentence its `format!` wrote before it was typed, spelled out inline here.

use super::*;
use vike_model::PolymarketTokenId;

/// Words a venue (or a reader of ours) may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{words} is {not} a hole", "polymarket REFUSES \"0xabc\"", "ЗАКАЗ ❌", "a\nb"];

/// Waits a `{x:.1}` hole renders: an age in milliseconds over a thousand, always finite.
const WAITED: [f64; 5] = [0.0, 20.05, 25.001, 26.5, 1e15];

/// Seconds and milliseconds at their edges.
const INTEGERS: [i64; 5] = [0, 180, -1, i64::MIN, i64::MAX];

fn renders(refusal: &RefusalPolymarketOrder) {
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
        for (refusal, old) in [
            (
                RefusalPolymarketOrder::NotATokenId { symbol: w() },
                format!(
                    "polymarket: `{}` is no outcome token id (a decimal uint256), so there is                              no token to sign the order on. The order was NOT sent",
                    words
                ),
            ),
            (RefusalPolymarketOrder::MarketNameNotToken { words: w() }, w()),
            (RefusalPolymarketOrder::PreflightRefused { words: w() }, w()),
            (RefusalPolymarketOrder::SignFailed { words: w() }, w()),
            (
                RefusalPolymarketOrder::NoVenueOrderId { order: w() },
                format!("no venue order id for {words}"),
            ),
            (RefusalPolymarketOrder::NotCanceled { words: w() }, format!("not canceled: {words}")),
        ] {
            renders(&refusal);
            assert_eq!(refusal.to_string(), old);
        }
    }
}

#[test]
fn every_figure_variant_renders_back_to_its_old_words() {
    for waited_s in WAITED {
        for max_s in INTEGERS {
            let refusal = RefusalPolymarketOrder::TooOldToSign { waited_s, max_s };
            renders(&refusal);
            assert_eq!(
                refusal.to_string(),
                format!(
                    "polymarket: this order was NOT sent. It waited {:.1} s behind earlier calls to the venue \
                     (is the proxy slow or down?), past the {} s an order may wait, so nothing was signed. \
                     Send it again if it is still wanted.",
                    waited_s, max_s
                )
            );
        }
        for id in WORDS {
            let refusal =
                RefusalPolymarketOrder::LateFindCanceled { id: id.to_string(), age_s: waited_s };
            renders(&refusal);
            assert_eq!(
                refusal.to_string(),
                format!(
                    "polymarket: this order's POST timed out and the venue held it as {id} {:.1} s \
                     after it was placed, so late that the node may have stopped waiting for it. It \
                     was canceled at the venue; any fill it took before that stands.",
                    waited_s
                )
            );
        }
    }
    for deadline_secs in INTEGERS {
        let refusal = RefusalPolymarketOrder::GtdNotTimestamp { deadline_secs };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!("gtd_expiry {deadline_secs} is not a valid unix timestamp")
        );
        for earliest in INTEGERS {
            let lead_secs = 180;
            let refusal =
                RefusalPolymarketOrder::GtdInsideLead { deadline_secs, lead_secs, earliest };
            renders(&refusal);
            assert_eq!(
                refusal.to_string(),
                format!(
                    "gtd_expiry {deadline_secs} is inside polymarket's minimum GTD lead of \
                     {lead_secs}s (earliest accepted expiration: {earliest})"
                )
            );
        }
    }
    for retry_ms in INTEGERS {
        let refusal = RefusalPolymarketOrder::CancelShed { retry_ms };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!("routine cancel shed to protect the flatten reserve (retry in {retry_ms}ms)")
        );
    }
    let max = "115792089237316195423570985008687907853269984665640564039457584007913129639935";
    for word in ["0", "111", max] {
        let token_id = PolymarketTokenId::from_word(word).expect("an outcome token id");
        let refusal = RefusalPolymarketOrder::NegRiskUnresolved { token_id };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!("cannot resolve the NegRisk signing domain for token {token_id}")
        );
    }
}

#[test]
fn every_fixed_variant_renders_back_to_its_old_words() {
    for (refusal, old) in [
        (
            RefusalPolymarketOrder::MarketTakesNoPrice,
            "polymarket: a market order takes no price (every order here is a signed limit at its price, so it \
             would rest or fill at that number): send a limit order, or drop the price",
        ),
        (
            RefusalPolymarketOrder::GtdNoExpiry,
            "time_in_force GTD requires gtd_expiry — polymarket needs a wire expiration and \
             will not rest an order without one",
        ),
        (RefusalPolymarketOrder::RejectedNoWords, "order rejected"),
        (RefusalPolymarketOrder::NoModify, "polymarket has no order modify; cancel and re-place"),
        (RefusalPolymarketOrder::NotCanceledNoWords, "not canceled: order not canceled"),
        (
            RefusalPolymarketOrder::CancelAllSilent,
            "not canceled: the venue's cancel-all did not name this order (it may \
             have just filled); its final state follows",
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
    use RefusalPolymarketOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    let ours = [
        // `crate::execution`'s exec loop, its `Submit` arm's `reject`: refused before anything is sent
        (Id::MarketTakesNoPrice, Was::NotSent),
        (Id::TooOldToSign, Was::NotSent), // `too_old_to_sign`
        (Id::GtdNoExpiry, Was::NotSent),  // `expiration_secs_of`
        (Id::GtdInsideLead, Was::NotSent),
        (Id::GtdNotTimestamp, Was::NotSent),
        (Id::NotATokenId, Was::NotSent),
        (Id::MarketNameNotToken, Was::NotSent),
        (Id::NegRiskUnresolved, Was::NotSent),
        (Id::PreflightRefused, Was::NotSent),
        (Id::SignFailed, Was::NotSent),
        // the `Submit` arm's venue refusal: `accept_outcome`'s `VenueFailure::own(200, ..)`, its id the code's
        (Id::RejectedNoWords, Was::VenueRefused),
        // the `Cancel` and `CancelBatch` arms: `gate_cancel_shared`'s shed, the reserve floor's hold, no CLOB id
        (Id::CancelShed, Was::NotSent),
        (Id::NoVenueOrderId, Was::NotSent),
        // `cancel_failure_answer`'s `CancelFailure::Ours` (`check_cancel_reply`, `cancel_orders`' cancel-all)
        (Id::NotCanceled, Was::VenueRefused),
        (Id::NotCanceledNoWords, Was::VenueRefused),
        (Id::CancelAllSilent, Was::VenueRefused),
        (Id::NoModify, Was::VenueCapability), // the `Modify` arm
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let shared = [
        (Shared::PropertiesNotLoaded, Was::NotSent), // the `Submit` arm's `tick_unknown`
        (Shared::Said, Was::VenueRefused), // `cancel_failure_answer`'s `CancelFailure::Refused`
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let rows: Vec<_> = ours.into_iter().chain(shared).collect();
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
