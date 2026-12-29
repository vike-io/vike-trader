use super::TimeInForceOutcome::{Coerced, Ignored, Mapped, NotEmitted};
use super::{OrderApiLane, TimeInForceOutcome, venue_time_in_force};
use vike_model::events::Event;
use vike_model::orders::order::TimeInForce::{
    self, AtClose, AtOpen, Day, Fok, Gtc, Gtd, Ioc, PostOnly,
};
use vike_order_sessions::test_support::key;

/// A pinned row's lane by its word: `binance-perp`, else the venue the word names (a word that is no venue is a
/// broken pin, never a fallback).
fn lane(word: &str) -> OrderApiLane {
    if word == OrderApiLane::BinancePerp.word() {
        OrderApiLane::BinancePerp
    } else {
        crate::venue_of(word).into()
    }
}

/// The CURRENT matrix, verbatim — any drift in a venue row is loud here. THE CONTRADICTION,
/// pinned on purpose: polymarket's `Ioc -> FOK` row coerces UP (partial fills forbidden)
/// while hyperliquid's `Fok -> Ioc` row coerces DOWN (partial fills allowed) — the same
/// Ioc/Fok pair folded in OPPOSITE directions. Step 2 resolves that per venue behind demo
/// smokes; until then this test IS the documentation of record.
#[test]
fn current_time_in_force_matrix_is_pinned() {
    #[rustfmt::skip]
        let rows: &[(&str, TimeInForce, TimeInForceOutcome)] = &[
            // polymarket — maps/coerces every TIF; Ioc coerced UP to FOK (contradiction, side A)
            ("polymarket", Gtc, Mapped("GTC")),
            ("polymarket", Ioc, Coerced { from: Ioc, to: Fok, wire: "FOK" }),
            ("polymarket", Fok, Mapped("FOK")),
            ("polymarket", Gtd, Mapped("GTD")), // + a real wire `expiration`; not yet live-proven
            ("polymarket", Day, Coerced { from: Day, to: Gtc, wire: "GTC" }),
            ("polymarket", PostOnly, TimeInForceOutcome::Unsupported), // venue flag exists; never proven (no orders)
            ("polymarket", AtOpen, TimeInForceOutcome::Unsupported),
            ("polymarket", AtClose, TimeInForceOutcome::Unsupported),
            // hyperliquid — Fok coerced DOWN to Ioc (contradiction, side B — same pair!)
            ("hyperliquid", Gtc, Mapped("Gtc")),
            ("hyperliquid", Ioc, Mapped("Ioc")),
            ("hyperliquid", Fok, Coerced { from: Fok, to: Ioc, wire: "Ioc" }),
            ("hyperliquid", Gtd, Coerced { from: Gtd, to: Gtc, wire: "Gtc" }),
            ("hyperliquid", Day, Coerced { from: Day, to: Gtc, wire: "Gtc" }),
            ("hyperliquid", PostOnly, Mapped("Alo")),
            ("hyperliquid", AtOpen, TimeInForceOutcome::Unsupported), // 24/7: no session
            ("hyperliquid", AtClose, TimeInForceOutcome::Unsupported),
            // binance SPOT lane — FLIPPED (smoke-proven): GTC/IOC/FOK map 1:1; GTD/Day loud-deny;
            // post-only is the order TYPE LIMIT_MAKER (no timeInForce beside it)
            ("binance", Gtc, Mapped("GTC")),
            ("binance", Ioc, Mapped("IOC")),
            ("binance", Fok, Mapped("FOK")),
            ("binance", Gtd, TimeInForceOutcome::Unsupported),
            ("binance", Day, TimeInForceOutcome::Unsupported),
            ("binance", PostOnly, Mapped("LIMIT_MAKER")),
            ("binance", AtOpen, TimeInForceOutcome::Unsupported),
            ("binance", AtClose, TimeInForceOutcome::Unsupported),
            // binance PERP lane (the "binance-perp" LANE sub-key — not a roster venue): native
            // fapi GTD is Mapped (goodTillDate rides from `gtd_expiry`, validity gated
            // venue-side); Day stays loud-denied; post-only is the TIF GTX.
            // Smoke-proven (`binance_tif_smoke.rs`).
            ("binance-perp", Gtc, Mapped("GTC")),
            ("binance-perp", Ioc, Mapped("IOC")),
            ("binance-perp", Fok, Mapped("FOK")),
            ("binance-perp", Gtd, Mapped("GTD")),
            ("binance-perp", Day, TimeInForceOutcome::Unsupported),
            ("binance-perp", PostOnly, Mapped("GTX")),
            ("binance-perp", AtOpen, TimeInForceOutcome::Unsupported),
            ("binance-perp", AtClose, TimeInForceOutcome::Unsupported),
            // the ignores — request TIF never read; LIMIT orders silently rest GTC
            ("aster", Gtc, Ignored { wire: "GTC" }), // shares binance's family builder, unflipped
            ("aster", Ioc, Ignored { wire: "GTC" }),
            ("aster", Fok, Ignored { wire: "GTC" }),
            ("aster", Gtd, Ignored { wire: "GTC" }),
            ("aster", Day, Ignored { wire: "GTC" }),
            ("aster", PostOnly, Ignored { wire: "GTC" }), // refused by name by the core preflight
            ("aster", AtOpen, Ignored { wire: "GTC" }), // so are the auctions, a market one included
            ("aster", AtClose, Ignored { wire: "GTC" }),
            // bybit — FLIPPED (smoke-proven): GTC/IOC/FOK map 1:1; GTD/Day loud-deny; post-only
            // is V5's timeInForce=PostOnly
            ("bybit", Gtc, Mapped("GTC")),
            ("bybit", Ioc, Mapped("IOC")),
            ("bybit", Fok, Mapped("FOK")),
            ("bybit", Gtd, TimeInForceOutcome::Unsupported),
            ("bybit", Day, TimeInForceOutcome::Unsupported),
            ("bybit", PostOnly, Mapped("PostOnly")),
            ("bybit", AtOpen, TimeInForceOutcome::Unsupported),
            ("bybit", AtClose, TimeInForceOutcome::Unsupported),
            ("ig", Gtc, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            ("ig", Ioc, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            ("ig", Fok, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            ("ig", Gtd, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            ("ig", Day, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            ("ig", PostOnly, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            ("ig", AtOpen, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            ("ig", AtClose, Ignored { wire: "GOOD_TILL_CANCELLED" }),
            // okx — FLIPPED (smoke-proven): TIF rides ordType (no separate field) — Gtc stays
            // NotEmitted (ordType "limit", byte-identical); Ioc/Fok map to the ioc/fok
            // ordTypes; Gtd/Day loud-deny; post-only is the ordType post_only
            ("okx", Gtc, NotEmitted),
            ("okx", Ioc, Mapped("ioc")),
            ("okx", Fok, Mapped("fok")),
            ("okx", Gtd, TimeInForceOutcome::Unsupported),
            ("okx", Day, TimeInForceOutcome::Unsupported),
            ("okx", PostOnly, Mapped("post_only")),
            ("okx", AtOpen, TimeInForceOutcome::Unsupported),
            ("okx", AtClose, TimeInForceOutcome::Unsupported),
            // deribit — FLIPPED (smoke-proven): Gtc stays NotEmitted (venue default,
            // byte-identical); Ioc/Fok/Day map to Deribit's TIF vocabulary; Gtd loud-deny;
            // post-only is the flag pair post_only + reject_post_only (no time_in_force)
            ("deribit", Gtc, NotEmitted),
            ("deribit", Ioc, Mapped("immediate_or_cancel")),
            ("deribit", Fok, Mapped("fill_or_kill")),
            ("deribit", Gtd, TimeInForceOutcome::Unsupported),
            ("deribit", Day, Mapped("good_til_day")),
            ("deribit", PostOnly, Mapped("post_only")),
            ("deribit", AtOpen, TimeInForceOutcome::Unsupported),
            ("deribit", AtClose, TimeInForceOutcome::Unsupported),
            // the genuine mappers — rows consumed by their venue fns (oanda: working arm only)
            ("oanda", Gtc, Mapped("GTC")),
            ("oanda", Ioc, Mapped("IOC")),
            ("oanda", Fok, Mapped("FOK")),
            ("oanda", Gtd, Mapped("GTD")),
            ("oanda", Day, Mapped("GFD")),
            ("oanda", PostOnly, TimeInForceOutcome::Unsupported),
            ("oanda", AtOpen, TimeInForceOutcome::Unsupported),
            ("oanda", AtClose, TimeInForceOutcome::Unsupported),
            ("alpaca", Gtc, Mapped("gtc")),
            ("alpaca", Ioc, Mapped("ioc")),
            ("alpaca", Fok, Mapped("fok")),
            ("alpaca", Gtd, Coerced { from: Gtd, to: Gtc, wire: "gtc" }),
            ("alpaca", Day, Mapped("day")),
            ("alpaca", PostOnly, TimeInForceOutcome::Unsupported),
            ("alpaca", AtOpen, TimeInForceOutcome::Unsupported), // `opg`/`cls` not wired (deferred)
            ("alpaca", AtClose, TimeInForceOutcome::Unsupported),
            ("ibkr", Gtc, Mapped("GTC")),
            ("ibkr", Ioc, Mapped("IOC")),
            ("ibkr", Fok, Mapped("FOK")),
            ("ibkr", Gtd, Mapped("GTD")), // `goodTillDate` on the socket, behind the attributes smoke
            ("ibkr", Day, Mapped("DAY")),
            ("ibkr", PostOnly, TimeInForceOutcome::Unsupported),
            ("ibkr", AtOpen, Mapped("OPG")), // TIF `OPG` on the socket, behind the w2 auction smoke
            ("ibkr", AtClose, Mapped("DAY")), // `MOC`/`LOC` sent DAY, likewise
        ];
    for (venue, tif, want) in rows {
        assert_eq!(venue_time_in_force(lane(venue), *tif), *want, "{venue}/{tif:?}");
    }
    // completeness: every table venue (incl. the binance-perp lane sub-key) is covered for
    // every TIF (one row each)
    let venues = [
        "polymarket",
        "hyperliquid",
        "binance",
        "binance-perp",
        "aster",
        "bybit",
        "ig",
        "okx",
        "deribit",
        "oanda",
        "alpaca",
        "ibkr",
    ];
    for v in venues {
        assert_eq!(
            rows.iter().filter(|(rv, _, _)| rv == &v).count(),
            TimeInForce::ALL.len(),
            "{v}"
        );
    }
    assert_eq!(rows.len(), venues.len() * TimeInForce::ALL.len());
}

/// The Ioc/Fok contradiction, spelled out as its own gate so it cannot be "fixed" silently:
/// resolving EITHER side is a step-2 wire change that must flip this test deliberately.
#[test]
fn polymarket_and_hyperliquid_coerce_the_same_pair_in_opposite_directions() {
    assert_eq!(
        venue_time_in_force(lane("polymarket"), Ioc),
        Coerced { from: Ioc, to: Fok, wire: "FOK" }
    );
    assert_eq!(
        venue_time_in_force(lane("hyperliquid"), Fok),
        Coerced { from: Fok, to: Ioc, wire: "Ioc" }
    );
}

/// Completeness vs the canonical roster (`vike_model::VENUES`): every roster venue is
/// classified exactly once — either it has an explicit `venue_time_in_force` arm (pinned verbatim in
/// `current_time_in_force_matrix_is_pinned` above) or it is in the DECLARED tif-less set (its protocol
/// carries no TIF, so it deliberately rides the `NotEmitted` fallthrough). Adding a venue to
/// the roster fails here until it is classified one way or the other.
#[test]
fn every_roster_venue_is_classified() {
    // ROSTER venues with an explicit arm in `venue_time_in_force` (the pinned matrix additionally
    // covers the non-roster "binance-perp" LANE sub-key — lane keys are not classified
    // here because they are not roster ids)
    const MAPPED: &[&str] = &[
        "polymarket",
        "hyperliquid",
        "binance",
        "aster",
        "bybit",
        "ig",
        "okx",
        "deribit",
        "oanda",
        "alpaca",
        "ibkr",
    ];
    // venues whose protocol carries no TIF — the declared `NotEmitted` fallthrough set
    #[rustfmt::skip]
        const TIFLESS: &[&str] = &[
            "ctrader", "fxcm", "dukascopy",
            // vike:new-venue:row "{venue}", // TODO(new-venue: {venue}): if the protocol DOES carry a TIF, delete this and add a
            // vike:new-venue:row // `venue_time_in_force` arm + five `current_time_in_force_matrix_is_pinned` rows instead. Leaving it here
            // vike:new-venue:row // declares `NotEmitted` for all five TIFs, which is what `venue_caps`' scaffolded
            // vike:new-venue:row // `supported_tifs`/`accepted_tifs` of `&[Gtc]` cross-pins against.
        ];
    assert_eq!(
        MAPPED.len() + TIFLESS.len(),
        vike_model::VENUES.len(),
        "every roster venue classified exactly once"
    );
    for &v in vike_model::VENUES {
        let mapped = MAPPED.contains(&v);
        let tifless = TIFLESS.contains(&v);
        assert!(
            mapped ^ tifless,
            "roster venue {v} must be classified exactly once (explicit venue_time_in_force arm or \
                 declared tif-less)"
        );
        if tifless {
            for &t in TimeInForce::ALL {
                assert_eq!(
                    venue_time_in_force(lane(v), t),
                    NotEmitted,
                    "{v}/{t:?} declared tif-less"
                );
            }
        }
    }
}

/// CROSS-PIN with the sibling `venue_caps` registry (w2-task-5): the TWO TIF authorities
/// — this table (what each adapter DOES per TIF) and each venue's `VenueCapabilities` row (what a
/// caller may offer/submit) — are derived views of the same reality, so they must never
/// drift. Per roster venue, for every TIF:
///
/// - `supported_tifs` (the HONORED set) == `Mapped` rows plus the venue-default `Gtc` of an
///   `Ignored`/`NotEmitted` row (a GTC request matches what actually rests). Binance is the
///   lane INTERSECTION (spot ∧ perp — the single-keyed registry must not offer perp-only
///   GTD); polymarket's `Gtd` is the ONE declared exception (Mapped here, and it now DOES
///   emit a real wire `expiration`, but that path has never been exercised against the live
///   CLOB — so the caps row still refuses to ADVERTISE it on a mainnet money venue).
/// - `accepted_tifs` (the core-preflight ADMIT set) == `Mapped` ∪ `Coerced` rows plus the
///   same default-Gtc rule; binance is the lane UNION (perp GTD must not be core-refused).
///   No stub exception: a stub TIF is still ACCEPTED today, and the preflight refuses
///   nothing a venue accepts.
#[test]
fn venue_capabilities_cross_pin_the_time_in_force_table() {
    let honored = |venue: &str, t: TimeInForce| match venue_time_in_force(lane(venue), t) {
        TimeInForceOutcome::Mapped(_) => true,
        TimeInForceOutcome::Ignored { .. } | TimeInForceOutcome::NotEmitted => t == Gtc,
        TimeInForceOutcome::Coerced { .. } | TimeInForceOutcome::Unsupported => false,
    };
    let accepted = |venue: &str, t: TimeInForce| match venue_time_in_force(lane(venue), t) {
        TimeInForceOutcome::Mapped(_) | TimeInForceOutcome::Coerced { .. } => true,
        TimeInForceOutcome::Ignored { .. } | TimeInForceOutcome::NotEmitted => t == Gtc,
        TimeInForceOutcome::Unsupported => false,
    };
    for &v in vike_model::VENUES {
        let capabilities = crate::venue_caps::capabilities_for(crate::venue_of(v));
        for &t in TimeInForce::ALL {
            let want_supported = if v == "binance" {
                honored("binance", t) && honored("binance-perp", t)
            } else {
                honored(v, t) && !(v == "polymarket" && t == Gtd) // declared: not live-proven
            };
            assert_eq!(
                capabilities.supported_tifs.contains(&t),
                want_supported,
                "{v}/{t:?}: supported_tifs drifted from the venue_time_in_force table"
            );
            let want_accepted = if v == "binance" {
                accepted("binance", t) || accepted("binance-perp", t)
            } else {
                accepted(v, t)
            };
            assert_eq!(
                capabilities.accepted_tifs.contains(&t),
                want_accepted,
                "{v}/{t:?}: accepted_tifs drifted from the venue_time_in_force table"
            );
        }
    }
}

/// TIF-less protocols and the books with no venue behind them answer `NotEmitted`.
#[test]
fn tifless_and_unknown_venues_are_not_emitted() {
    for v in ["ctrader", "fxcm", "dukascopy", "user", "sim"] {
        for &t in TimeInForce::ALL {
            assert_eq!(venue_time_in_force(lane(v), t), NotEmitted, "{v}/{t:?}");
        }
    }
}

/// `wire()` — Some for Mapped/Coerced (the request TIF reaches the wire), None otherwise.
#[test]
fn wire_projection() {
    assert_eq!(Mapped("GTC").wire(), Some("GTC"));
    assert_eq!(Coerced { from: Ioc, to: Fok, wire: "FOK" }.wire(), Some("FOK"));
    assert_eq!(Ignored { wire: "GTC" }.wire(), None);
    assert_eq!(NotEmitted.wire(), None);
    assert_eq!(TimeInForceOutcome::Unsupported.wire(), None);
}

/// `sent()` — `wire()` plus the `Ignored` row's hardcoded word: what a builder that always writes the
/// field sends. Over the whole roster it differs from `wire()` on the `Ignored` rows alone.
#[test]
fn sent_projection() {
    assert_eq!(Mapped("GTC").sent(), Some("GTC"));
    assert_eq!(Coerced { from: Ioc, to: Fok, wire: "FOK" }.sent(), Some("FOK"));
    assert_eq!(Ignored { wire: "GTC" }.sent(), Some("GTC"));
    assert_eq!(NotEmitted.sent(), None);
    assert_eq!(TimeInForceOutcome::Unsupported.sent(), None);
    for venue in vike_model::VENUES {
        for tif in [Gtc, Ioc, Fok, Gtd, PostOnly, Day, AtOpen, AtClose] {
            let row = venue_time_in_force(lane(venue), tif);
            match row {
                Ignored { wire } => assert_eq!(row.sent(), Some(wire), "{venue} {tif:?}"),
                _ => assert_eq!(row.sent(), row.wire(), "{venue} {tif:?}"),
            }
        }
    }
}

/// The submit-side deny gate fires ONLY on `(limit, Unsupported-row)` pairs: every
/// non-Unsupported row passes through (`None`), and non-limit order types never deny (their
/// path carries no TIF axis). The per-venue `Some` cases are pinned in each flipped venue's
/// own tests next to its adapter.
#[test]
fn deny_gate_passes_supported_rows_and_non_limit_paths() {
    let req =
        |venue: &str, order_type: &str, tif: TimeInForce| vike_model::orders::order::OrderRequest {
            order_client_id: key("c-deny"),
            // the gate judges the word it is given; a word no venue holds (a route word too) books as the user's
            venue: vike_model::Venue::from_word(venue).unwrap_or(vike_model::Venue::User),
            symbol: "X".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::from_stored(order_type),
            price: Some(1.0),
            time_in_force: tif,
            ..Default::default()
        };
    for v in ["polymarket", "hyperliquid", "oanda", "alpaca", "ibkr", "ig", "user"] {
        for &t in TimeInForce::ALL {
            // denied exactly where the limit row is Unsupported (post-only on polymarket / oanda /
            // alpaca / ibkr): those venues never send it, never coerce it
            assert_eq!(
                super::deny_unsupported_time_in_force(lane(v), &req(v, "limit", t)).is_some(),
                venue_time_in_force(lane(v), t) == TimeInForceOutcome::Unsupported,
                "{v}/{t:?}: the gate follows the Unsupported rows and nothing else"
            );
        }
    }
    // non-limit paths never deny, even where the venue's limit row is Unsupported
    for v in ["binance", "bybit", "deribit", "okx", "binance-perp"] {
        for ot in ["market", "stop"] {
            assert!(
                super::deny_unsupported_time_in_force(lane(v), &req(v, ot, Gtd)).is_none(),
                "{v}/{ot}"
            );
        }
    }
    // ...but post-only is the one TIF with a meaning off the limit path: on a market or stop order
    // it would be dropped silently and the order would TAKE liquidity, so it is refused on every
    // venue that maps it (the rest refuse it by the row above or by the core preflight)
    for v in ["binance", "bybit", "deribit", "okx", "binance-perp", "hyperliquid"] {
        for ot in ["market", "stop"] {
            let deny =
                super::deny_unsupported_time_in_force(lane(v), &req(v, ot, PostOnly)).expect(v);
            let Event::OrderRejected(r) = deny else { panic!("{v}/{ot}: not a rejection") };
            let want = crate::refusals::RefusalVenuesOrder::PostOnlyNeedsLimit {
                venue: lane(v).to_string(),
                order_type: req(v, ot, PostOnly).order_type,
            };
            assert_eq!(
                r.error,
                want.checked_error().map(vike_errors::NestedError::new),
                "{v}/{ot}"
            );
        }
        assert!(
            super::deny_unsupported_time_in_force(lane(v), &req(v, "limit", PostOnly)).is_none(),
            "{v}/limit"
        );
    }
    // ...and an auction lifetime is the second: on a MARKET order it is judged against the row as a
    // limit order's is (a market-on-open the venue cannot express would execute now), on every
    // venue whose row is Unsupported; a stop with one is not this gate's (the doors refuse it)
    for v in ["binance", "bybit", "deribit", "okx", "binance-perp", "hyperliquid", "oanda"] {
        for t in [AtOpen, AtClose] {
            assert_eq!(
                venue_time_in_force(lane(v), t),
                TimeInForceOutcome::Unsupported,
                "{v}/{t:?}"
            );
            let deny =
                super::deny_unsupported_time_in_force(lane(v), &req(v, "market", t)).expect(v);
            let Event::OrderRejected(r) = deny else { panic!("{v}/{t:?}: not a rejection") };
            let want = crate::refusals::RefusalVenuesOrder::TimeInForceUnsupported {
                tif: format!("{t:?}"),
                venue: lane(v).to_string(),
            };
            assert_eq!(
                r.error,
                want.checked_error().map(vike_errors::NestedError::new),
                "{v}/{t:?}"
            );
            assert!(
                super::deny_unsupported_time_in_force(lane(v), &req(v, "limit", t)).is_some(),
                "{v}/{t:?}"
            );
            // a market-to-limit at the open is IB's `AUC`: on the same path as the market order
            let mtl = req(v, "market_to_limit", t);
            assert!(super::deny_unsupported_time_in_force(lane(v), &mtl).is_some(), "{v}/{t:?}");
            assert!(
                super::deny_unsupported_time_in_force(lane(v), &req(v, "stop", t)).is_none(),
                "{v}/{t:?}"
            );
        }
    }
    // ibkr maps both (the w2 auction smoke): an auction market or limit order passes the gate
    for t in [AtOpen, AtClose] {
        for ot in ["market", "limit"] {
            assert!(
                super::deny_unsupported_time_in_force(lane("ibkr"), &req("ibkr", ot, t)).is_none(),
                "{ot}/{t:?}"
            );
        }
    }
    // the binance lane split: the perp lane's Gtd row is Mapped so the Unsupported gate
    // passes it (date VALIDITY is gated venue-side, `vike_binance::execution::rest::perp::deny_invalid_gtd`);
    // its Day row — and the spot lane's Gtd — still deny.
    assert!(
        super::deny_unsupported_time_in_force(lane("binance-perp"), &req("binance", "limit", Gtd))
            .is_none()
    );
    assert!(
        super::deny_unsupported_time_in_force(lane("binance-perp"), &req("binance", "limit", Day))
            .is_some()
    );
    assert!(
        super::deny_unsupported_time_in_force(lane("binance"), &req("binance", "limit", Gtd))
            .is_some()
    );
}

/// **The gate's refusals declare the outcome the event's catalog id says** (SPEC_NO_TEXT 4c: an event's `error` alone
/// will say what the call DID). [`super::deny_unsupported_time_in_force`] writes `order.venue_capability` ("refused
/// before anything was sent"), so each variant it carries declares `NotSent`, never the unmarked `Refused` (an order
/// the venue had).
#[test]
fn each_tif_refusal_declares_the_outcome_its_id_said() {
    use crate::refusals::RefusalVenuesOrder;
    use vike_utility::errors::FailureOutcome;
    let req = |order_type: vike_model::OrderType, tif: TimeInForce| {
        vike_model::orders::order::OrderRequest {
            order_client_id: key("c-outcome"),
            venue: vike_model::Venue::Binance,
            symbol: "X".into(),
            side: 1,
            qty: 1.0,
            order_type,
            price: Some(1.0),
            time_in_force: tif,
            ..Default::default()
        }
    };
    let venue = lane("binance").to_string();
    let post_only = req(vike_model::OrderType::Market, PostOnly);
    let gtd = req(vike_model::OrderType::Limit, Gtd);
    // (the request the gate refuses, the refusal its `error` is)
    let rows = [
        (
            &post_only,
            RefusalVenuesOrder::PostOnlyNeedsLimit {
                venue: venue.clone(),
                order_type: post_only.order_type.clone(),
            },
        ),
        (
            &gtd,
            RefusalVenuesOrder::TimeInForceUnsupported {
                tif: format!("{:?}", gtd.time_in_force),
                venue,
            },
        ),
    ];
    for (request, why) in rows {
        let deny =
            super::deny_unsupported_time_in_force(lane("binance"), request).expect("refused");
        let Event::OrderRejected(r) = deny else { panic!("{why:?}: not a rejection") };
        // the event carries no words: the error is all a screen has, so it must be there
        assert!(why.checked_error().is_some(), "{why:?}: renders back to its words");
        assert_eq!(r.error.map(vike_errors::NestedError::written), why.checked_error(), "{why:?}");
        assert_eq!(why.id().failure_outcome(), FailureOutcome::NotSent, "{why:?}");
    }
}
