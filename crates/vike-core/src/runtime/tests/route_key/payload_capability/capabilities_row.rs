//! Residual 2: the capabilities row is the routed engine's, never the payload's route key.

use super::*;

// -------------------------------------------------------------------------------------------
// RESIDUAL 2 — the ORDER payload's venue is doubly loaded, and the CAPABILITY half now asks the
// routed ENGINE instead of the payload.
//
// `OrderRequest::venue` is what `engine_index_for_route_key` routes on AND what
// `vike_venues::preflight_order` selected the caps row by. Those are the two jobs the split
// separated on `Engine`; the payload has one field, so a per-ACCOUNT routing key on it
// used to reach `preflight_order` — where a string outside `vike_model::VENUES` does NOT fail
// closed to `VenueCapabilities::UNSUPPORTED` but returns `Ok(())`, i.e. every check skipped (order kind,
// TIF, margin mode) for one account of one exchange, silently.
//
// `CoreThread::capabilities_venue` resolves it from the engine the request routed to instead. Inert while
// every engine's route key IS its venue, because the routed engine's `venue` is then the same
// string the request already carried.
// -------------------------------------------------------------------------------------------

/// A decorated per-account routing key for `venue` — the second-account spelling, applied to every
/// roster venue in turn below.
fn sub_account_key(venue: &str) -> String {
    format!("{venue}#SUB2")
}

/// EXHAUSTIVE over `vike_model::VENUES`: a ticket addressed by a second account's ROUTING KEY
/// reaches that account's engine, and the capability lookup for it still resolves the REAL venue
/// row. Both halves asserted for every roster venue, with no skip arm — a venue joining the roster
/// is covered the day it joins.
///
/// The last assertion is what makes this about money rather than tidiness: the routing key is NOT a
/// roster id, and `preflight_order`'s unknown-venue affordance answers `Ok(())` for a non-roster
/// string. Reading the routing string here is therefore not a conservative miss — it is the
/// preflight not running at all.
#[test]
fn a_ticket_addresses_the_right_engine_while_capabilities_resolve_the_real_venue_row() {
    for v in vike_model::VENUES {
        let key = sub_account_key(v);
        let core = core_of(
            engine(vike_model::Venue::from_word(v).expect("a venue word"), v, SYMBOL),
            vec![(
                0.0,
                engine(vike_model::Venue::from_word(v).expect("a venue word"), &key, SYMBOL),
            )],
            CoreConfig::default(),
        );

        let routed = core.engine_index_for_route_key(vike_execution::testing::account_key(&key));
        assert_eq!(routed, Some(1), "{v}: the ticket must address the SECOND account");

        // a payload venue that is not the engine's: the routed engine answers, never the payload
        let capabilities_venue = core.capabilities_venue(routed, vike_model::Venue::User);
        assert_eq!(
            capabilities_venue.to_string(),
            *v,
            "{v}: the caps row must be the routed ENGINE's canonical venue"
        );
        assert_eq!(
            capabilities_venue.row(),
            vike_venues::capabilities_for(vike_model::Venue::from_word(v).unwrap()),
            "{v}"
        );
        assert_ne!(capabilities_venue.row(), vike_venues::VenueCapabilities::UNSUPPORTED, "{v}");

        // The precondition that makes the whole thing bite — a fact about the roster and the
        // chosen string, independent of anything this test exercises.
        assert!(
            !vike_model::VENUES.contains(&key.as_str()),
            "{v}: a routing key is not a roster id, so keying caps on it SKIPS preflight entirely"
        );
    }
}

/// …and an UNROUTED payload keeps its own venue. Attributing it to the primary engine's row instead
/// would start refusing traffic that flows today — the one way this change could have moved
/// behaviour, pinned so it cannot.
#[test]
fn an_unrouted_payload_keeps_its_own_venue_for_the_capabilities_lookup() {
    let core = two_accounts_of_one_venue();
    let payload = vike_model::Venue::Deribit;
    let routed = core.engine_index_for_route_key(
        vike_model::accounts::account_keys::AccountRef::sole_account_of(payload),
    );
    assert_eq!(routed, None, "precondition: nothing answers for this venue");
    let capabilities_venue = core.capabilities_venue(routed, payload);
    assert_eq!(capabilities_venue.to_string(), "deribit");
    assert_eq!(capabilities_venue.row(), vike_venues::capabilities_for(payload));
}

/// END TO END through the real submit path: an order kind the venue's declared row does NOT
/// support, addressed to a second account (its venue typed, its account named on the payload), is
/// REFUSED — it never reaches the client.
///
/// The (venue, kind) pair is DERIVED from the live caps table rather than written down, and the
/// derivation `expect`s rather than skipping, so a table that stopped declining anything fails here
/// instead of quietly passing.
#[test]
fn an_unsupported_order_kind_is_still_refused_for_a_second_account() {
    let (venue, kind) = vike_model::VENUES
        .iter()
        .find_map(|v| {
            vike_model::OrderType::KNOWN
                .iter()
                .find(|k| {
                    !vike_venues::capabilities_for(vike_model::Venue::from_word(v).unwrap())
                        .supported_order_kinds
                        .contains(k)
                })
                .map(|k| (*v, k.as_str()))
        })
        .expect("some roster venue declines some declared order kind");

    let key = sub_account_key(venue);
    let mut core = core_of(
        engine(vike_model::Venue::from_word(venue).expect("a venue word"), venue, SYMBOL),
        vec![(
            0.0,
            engine(vike_model::Venue::from_word(venue).expect("a venue word"), &key, SYMBOL),
        )],
        CoreConfig::default(),
    );
    let req = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("c-1"),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        account: Some(
            vike_model::accounts::account_keys::AccountLabel::parse("SUB2").expect("a legal label"),
        ),
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::from_stored(kind),
        price: Some(100.0),
        trigger_price: Some(100.0),
        ..Default::default()
    };
    core.apply_intent(OrderIntent::Submit(Box::new(req)), 0);

    assert_eq!(
        core.engine(1).client.submissions.len(),
        0,
        "{venue}/{kind}: the venue's real row declines this kind, so it must never reach the client"
    );
    assert_eq!(
        core.engine(0).client.submissions.len(),
        0,
        "{venue}/{kind}: …nor the other account's"
    );
}

/// The CONTROL for the test above, and what makes it non-vacuous: the same order, same engine, same
/// routing key, but a kind the venue DOES support — which must reach the client. A preflight that
/// refused everything (or a routing that reached no engine at all) would pass the test above and
/// fail this one.
#[test]
fn a_supported_order_kind_still_reaches_the_second_accounts_client() {
    let (venue, kind) = vike_model::VENUES
        .iter()
        .find_map(|v| {
            vike_venues::capabilities_for(vike_model::Venue::from_word(v).unwrap())
                .supported_order_kinds
                .iter()
                .find(|k| matches!(k, vike_model::OrderType::Market | vike_model::OrderType::Limit))
                .map(|k| (*v, k.as_str()))
        })
        .expect("some roster venue supports market or limit");

    let key = sub_account_key(venue);
    let mut core = core_of(
        engine(vike_model::Venue::from_word(venue).expect("a venue word"), venue, SYMBOL),
        vec![(
            0.0,
            engine(vike_model::Venue::from_word(venue).expect("a venue word"), &key, SYMBOL),
        )],
        CoreConfig::default(),
    );
    let req = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("c-2"),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        account: Some(
            vike_model::accounts::account_keys::AccountLabel::parse("SUB2").expect("a legal label"),
        ),
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::from_stored(kind),
        price: Some(100.0),
        ..Default::default()
    };
    core.apply_intent(OrderIntent::Submit(Box::new(req)), 0);

    assert_eq!(
        core.engine(1).client.submissions.len(),
        1,
        "{venue}/{kind}: a supported kind must still reach the addressed account's client"
    );
}
