//! **Every venue-table refusal renders back to its words** (decision 0319): each [`RefusalVenuesOrder`] variant and
//! each `crate::venue_caps::PreflightDeny` variant, built at the edges its holes take, has a `checked_error()`, and
//! its `Display` is the sentence its `format!` wrote before, spelled out inline here.

use super::*;
use crate::venue_caps::{ORDER_ATTRIBUTES, PreflightDeny};
use vike_model::orders::order::TimeInForce;

/// Words a hole may hold: empty, braces (never a hole), non-ASCII.
const WORDS: [&str; 4] = ["", "binance", "{venue} is {not} a hole", "ЖЁЛТЫЙ ❌"];

fn kinds() -> Vec<OrderType> {
    let mut kinds = OrderType::KNOWN.to_vec();
    kinds.push(OrderType::Unrecognized("iceberg".into()));
    kinds.push(OrderType::Unrecognized(String::new()));
    kinds
}

#[test]
fn every_venues_order_refusal_renders_back_to_its_words() {
    let lifetimes = [TimeInForce::Fok, TimeInForce::PostOnly, TimeInForce::Gtd];
    for word in WORDS {
        for order_type in kinds() {
            let r = RefusalVenuesOrder::PostOnlyNeedsLimit {
                venue: word.into(),
                order_type: order_type.clone(),
            };
            assert!(r.checked_error().is_some(), "{r:?}");
            assert_eq!(
                r.to_string(),
                format!(
                    "time_in_force PostOnly needs a limit order on {word} (a {order_type} order would take \
                     liquidity) — order refused, never silently sent as a taker"
                )
            );
        }
        for tif in lifetimes {
            let r = RefusalVenuesOrder::TimeInForceUnsupported {
                tif: format!("{tif:?}"),
                venue: word.into(),
            };
            assert!(r.checked_error().is_some(), "{r:?}");
            assert_eq!(
                r.to_string(),
                format!(
                    "time_in_force {tif:?} is not supported on {word} — order refused, never silently coerced"
                )
            );
        }
    }
    for &name in vike_model::VENUES {
        let venue = crate::venue_of(name);
        for kind in kinds() {
            for leg in [0, 1, usize::MAX] {
                let k = || kind.clone();
                for (r, old) in [
                    (
                        RefusalVenuesOrder::ListReduceOnly { leg, kind: k(), venue },
                        format!("REDUCE_ONLY_UNSUPPORTED: leg={leg} kind={kind} venue={venue}"),
                    ),
                    (
                        RefusalVenuesOrder::ListOuoAmendRefused { leg, kind: k(), venue },
                        format!(
                            "OUO_AMEND_REFUSED: leg={leg} kind={kind} venue={venue}: the venue cannot change \
                             this kind of resting order, so a sibling's fill could not shrink it"
                        ),
                    ),
                    (
                        RefusalVenuesOrder::ListOuoAmendNotInPlace { leg, kind: k(), venue },
                        format!(
                            "OUO_TARGET_AMEND_NOT_IN_PLACE: leg={leg} kind={kind} venue={venue}: the venue \
                             changes this kind of resting order only by cancelling it first, so a \
                             sibling's fill could not shrink it in place"
                        ),
                    ),
                    (
                        RefusalVenuesOrder::KindNotBuilt { venue, kind: k() },
                        format!("{venue} builds no `{kind}` order; refused, nothing was sent"),
                    ),
                ] {
                    assert!(r.checked_error().is_some(), "{r:?}");
                    assert_eq!(r.to_string(), old);
                }
            }
        }
        for why in WORDS {
            let r = RefusalVenuesOrder::ListOuoWholeExit { leg: 1, venue, why };
            assert!(r.checked_error().is_some(), "{r:?}");
            assert_eq!(r.to_string(), format!("OUO_WHOLE_EXIT: leg=1 venue={venue}: {why}"));
        }
        let r = RefusalVenuesOrder::ExerciseNoOption { venue };
        assert!(r.checked_error().is_some(), "{r:?}");
        assert_eq!(
            r.to_string(),
            format!("{venue} trades no option in this build, so there is nothing to exercise")
        );
    }
    for (r, old) in [
        (
            RefusalVenuesOrder::ExerciseDeribit,
            "deribit's options are European and cash settled: each one exercises itself at expiry and none is \
             exercised before it (decision 0233)",
        ),
        (
            RefusalVenuesOrder::ExerciseIbkr,
            "an ibkr option stays refused with its design (decision 0234), so no option is held there to exercise",
        ),
        (RefusalVenuesOrder::ExerciseAlpaca, "alpaca is deferred: its exercise call is not built"),
    ] {
        assert!(r.checked_error().is_some(), "{r:?}");
        assert_eq!(r.to_string(), old);
    }
}

/// The FX gate's refusal is the sentence `crate::session::fx_login_closed_words` always wrote, at the edges of the
/// clock (the epoch, the instant before it, a Sunday open, the year 2100), and it renders back to it.
#[test]
fn the_fx_gates_refusal_renders_back_to_its_words() {
    for open_ms in [0, -1, 1_763_240_400_000, 4_102_444_800_000] {
        let r = crate::session::fx_login_closed(open_ms);
        assert!(r.checked_error().is_some(), "{r:?}");
        let open = vike_model::time::epoch_ms_to_utc_timestamp(open_ms);
        assert_eq!(r.to_string(), format!("FX market closed: login at {open}"));
        assert_eq!(crate::session::fx_login_closed_words(open_ms), r.to_string());
    }
    let r = RefusalVenuesOrder::FxLoginClosed { open: WORDS[2].into() };
    assert!(r.checked_error().is_some(), "{r:?}");
}

/// The preflight's words, as its hand-written `Display` wrote them, each variant's error rendering back to them.
#[test]
fn every_preflight_deny_renders_back_to_its_words() {
    for (at, word) in WORDS.iter().enumerate() {
        let w = || word.to_string();
        // a venue is typed (a code that renders as its word); every roster venue in turn
        let v = vike_model::Venue::ALL[at % vike_model::Venue::ALL.len()];
        for (deny, old) in [
            (
                PreflightDeny::OrderKind { kind: w(), venue: w() },
                format!("ORDER_KIND_UNSUPPORTED: kind={word} venue={word}"),
            ),
            (
                PreflightDeny::Trigger { kind: w(), venue: v },
                format!("TRIGGER_UNSUPPORTED: kind={word} venue={v}"),
            ),
            (
                PreflightDeny::ReduceOnly { kind: w(), venue: v },
                format!("REDUCE_ONLY_UNSUPPORTED: kind={word} venue={v}"),
            ),
            (
                PreflightDeny::PostOnlyNeedsLimit { kind: w(), venue: v },
                format!("POST_ONLY_NEEDS_LIMIT: kind={word} venue={v}"),
            ),
            (
                PreflightDeny::DisplayQuantity { venue: v },
                format!("DISPLAY_QTY_UNSUPPORTED: venue={v}"),
            ),
        ] {
            assert!(deny.checked_error().is_some(), "{deny:?}");
            assert_eq!(deny.to_string(), old);
        }
        for tif in [TimeInForce::Fok, TimeInForce::Ioc, TimeInForce::PostOnly] {
            for becomes in [TimeInForce::Gtc, TimeInForce::Ioc] {
                let deny = PreflightDeny::IbapiTimeInForce { tif: format!("{tif:?}"), venue: v };
                assert!(deny.checked_error().is_some(), "{deny:?}");
                assert_eq!(deny.to_string(), format!("TIF_UNSUPPORTED: tif={tif:?} venue={v}"));
                let deny = PreflightDeny::TimeInForceCoerced {
                    tif: format!("{tif:?}"),
                    becomes: format!("{becomes:?}"),
                    venue: v,
                };
                assert!(deny.checked_error().is_some(), "{deny:?}");
                assert_eq!(
                    deny.to_string(),
                    format!("TIF_COERCED: tif={tif:?} would run as {becomes:?} venue={v}")
                );
            }
        }
        for mode in [vike_model::MarginMode::Cross, vike_model::MarginMode::Isolated] {
            let deny = PreflightDeny::MarginMode { mode: format!("{mode:?}"), venue: v };
            assert!(deny.checked_error().is_some(), "{deny:?}");
            assert_eq!(
                deny.to_string(),
                format!("MARGIN_MODE_UNSUPPORTED: mode={mode:?} venue={v}")
            );
        }
        for &attribute in ORDER_ATTRIBUTES {
            let deny = PreflightDeny::Attribute { attribute, venue: v };
            assert!(deny.checked_error().is_some(), "{deny:?}");
            assert_eq!(
                deny.to_string(),
                format!("ATTRIBUTE_UNSUPPORTED: venue={v} attribute={attribute}")
            );
        }
    }
}
