//! The real wire's venue-tagged fills, and a foreign fill routed by the gateway ring it arrived on.

use super::*;

// -------------------------------------------------------------------------------------------
// THE REAL WIRE: a venue-tagged payload carries the CANONICAL venue, never a route key
// -------------------------------------------------------------------------------------------
//
// Every test above drives `route_event` with a payload whose `venue` field IS a route key, which is
// what the reconcile lane can now do (its payload carries both) and what a venue's own WS pump can
// NOT: a Binance fill says `"binance"`, and nothing on that wire says which binance account it
// belongs to. So with two accounts mounted, the venue lookup resolves the FIRST engine forever and
// the second account's fills fold into the first account's book — the exact defect
// `Engine::route_key` exists to make impossible, reintroduced one layer up.
//
// `CoreThread::route_event`'s `multi_account` branch closes it with the two handles a payload CAN
// carry, in order of exactness: the order-client-id (resolved through the submit-time `order_client_id_venue`
// map — exact for every order this process placed, and needing nothing on any wire) and then the
// SYMBOL, which answers only while exactly ONE engine of the venue claims it.
//
// ⚠ That last qualifier is a correction. This comment used to say the symbol was exact "because
// `vike_config::symbol_conflicts` refuses to ARM two active accounts of one venue on one symbol" —
// and that refusal is GONE: two accounts on one instrument is an ordinary spread. So the order client id moved
// ahead of the symbol, and `engine_index_for_venue_symbol` answers `None` on ambiguity rather than
// picking the first match.

/// **THE GATE: a wire fill reaches the account that trades its symbol**, even though the payload
/// names only the exchange.
#[test]
fn a_venue_tagged_fill_reaches_the_account_that_trades_its_symbol() {
    let mut core = two_accounts_on_two_symbols();
    assert!(
        core.rare & RARE_MULTI_ACCOUNT != 0,
        "the harness must actually be two accounts of one exchange"
    );

    let a = wire_fill(SYMBOL, "w-a", 3.0);
    let b = wire_fill(SYMBOL_B, "w-b", 7.0);
    assert_eq!(core.route_event(&a), Some(0), "the primary account's symbol");
    assert_eq!(core.route_event(&b), Some(1), "the second account's symbol");

    let (index_a, index_b) =
        (core.route_event(&a).expect("attributed"), core.route_event(&b).expect("attributed"));
    core.publish_to(index_a, a);
    core.publish_to(index_b, b);

    assert_eq!(held_at(&core, 0, CANON.word(), SYMBOL), 3.0);
    assert_eq!(held_at(&core, 1, CANON.word(), SYMBOL_B), 7.0);
    assert_eq!(
        held_at(&core, 0, CANON.word(), SYMBOL_B),
        0.0,
        "the second account's fill must not fold into the first account's book"
    );
}

/// ⚠ **§5.4 CLOSED THIS RESIDUAL, and this test used to pin it the other way.** It was called
/// `an_order_client_id_less_wire_fill_on_a_shared_symbol_lands_on_the_default_account` and asserted that both
/// fills folded into the primary book — the account-routing spec's last-rung misroute, stated as a
/// property.
///
/// An order-client-id-LESS wire fill on a symbol two accounts of one exchange both trade is, by construction, a
/// fill naming no order this process placed (`order_client_id_venue` records the index at every submit) — a
/// FOREIGN fill. `engine_index_for_venue_symbol`'s own doc already said what to do with one: *"that
/// is reconcile's territory, not this lane's."* So it is UNATTRIBUTED now — `route_event` answers
/// `None` and NEITHER book moves — rather than booking a stranger's size and price into a book
/// that never traded them, which no later reconcile pass can tell apart from a real position.
#[test]
fn an_order_client_id_less_wire_fill_on_a_shared_symbol_is_unattributed() {
    let core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![(0.0, engine_with_account_venue(CANON, ACCOUNT_B, CANON, SYMBOL))],
        CoreConfig::default(),
    );
    // The SYMBOL lookup declines rather than guessing — two engines claim the pair.
    assert_eq!(core.engine_index_for_venue_symbol(CANON, SYMBOL), None);

    let a = wire_fill(SYMBOL, "c-a", 3.0);
    let b = wire_fill(SYMBOL, "c-b", 7.0);
    assert_eq!(
        core.route_event(&a),
        None,
        "no key, no order client id, an ambiguous symbol: nothing folds"
    );
    assert_eq!(core.route_event(&b), None);

    // …and the harness still SEES the ambiguity, which is the job the negative control was
    // written for: the very same payloads route exactly once either of them names an order of
    // ours (`a_shared_symbol_routes_by_order_client_id_not_by_first_match`), and once only ONE account of
    // the venue is mounted the venue lookup answers as it always has.
    let single = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        Vec::new(),
        CoreConfig::default(),
    );
    assert_eq!(
        single.route_event(&wire_fill(SYMBOL, "c-c", 3.0)),
        Some(0),
        "ONE account of the venue: byte-identical to before §5.4"
    );

    assert_eq!(held_at(&core, 0, CANON.word(), SYMBOL), 0.0, "neither book moved");
    assert_eq!(held_at(&core, 1, CANON.word(), SYMBOL), 0.0);
}

/// **THE FIX for the case above: a fill naming one of OUR orders routes by its ORDER CLIENT ID**, exactly,
/// with nothing added to any wire.
///
/// `order_client_id_venue` records the routing index at SUBMIT time — when the engine was unambiguous, because
/// the submitting caller knew which account it was trading. So a venue-tagged fill on a symbol two
/// accounts share still finds its own book, and the symbol is never consulted. This is what lets the
/// symbol-collision refusal be deleted without reopening the one-book bug for real orders.
#[test]
fn a_shared_symbol_routes_by_order_client_id_not_by_first_match() {
    let mut core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![(0.0, engine_with_account_venue(CANON, ACCOUNT_B, CANON, SYMBOL))],
        CoreConfig::default(),
    );
    // …as `apply_intent_routed` records it for every order lowered onto a non-primary engine.
    core.set_row_of_name(&oid("ours-on-b"), 1);

    let mut b = wire_fill(SYMBOL, "order-client-id-b", 7.0);
    if let Event::Fill(f) = &mut b {
        f.order_client_id = key("ours-on-b");
    }
    assert_eq!(core.route_event(&b), Some(1), "the SECOND account's own order's fill");

    let index = core.route_event(&b).expect("attributed");
    core.publish_to(index, b);
    assert_eq!(held_at(&core, 1, CANON.word(), SYMBOL), 7.0);
    assert_eq!(
        held_at(&core, 0, CANON.word(), SYMBOL),
        0.0,
        "…and nothing of it reached the default account's book"
    );

    // An order client id this process never submitted is NOT invented into an answer, and §5.4 sharpened what
    // that means: it used to fall through to the venue's DEFAULT account, and it is UNATTRIBUTED
    // now. The fill names an order nobody here placed, on a symbol two of this venue's accounts
    // both trade — the one case `engine_index_for_venue_symbol`'s doc assigns to reconcile.
    let mut foreign = wire_fill(SYMBOL, "order-client-id-f", 1.0);
    if let Event::Fill(f) = &mut foreign {
        f.order_client_id = key("somebody-elses");
    }
    assert_eq!(core.route_event(&foreign), None);
}

/// **The INERTNESS half: a MULTI-VENUE, single-account process never takes the new branch at all.**
///
/// `multi_account` is what gates it, and this is the shape `vike_tradehub_core::assemble_runtime` actually builds —
/// one engine per venue, no two sharing an exchange. The flag is false, so every venue-tagged
/// payload takes the identical `return` it always took, and the VENUE decides even where the symbol
/// would point elsewhere.
#[test]
fn one_account_per_venue_never_consults_the_symbol() {
    let core = one_account_per_venue();

    // A BINANCE fill carrying the symbol only the BYBIT engine mounts still routes to binance: the
    // venue decides, and the symbol is not consulted.
    assert_eq!(core.route_event(&wire_fill(SYMBOL_B, "i-1", 2.0)), Some(0));

    // …and bybit's own fills still reach bybit.
    let mut b = wire_fill(SYMBOL_B, "i-2", 2.0);
    if let Event::Fill(f) = &mut b {
        f.venue = vike_model::Venue::Bybit;
    }
    assert_eq!(core.route_event(&b), Some(1));
}

// -------------------------------------------------------------------------------------------
// THE RING'S ROUTE KEY — a FOREIGN fill is routed by the gateway ring it arrived on.
//
// The shape of the incident: two accounts of ONE exchange (live and testnet hyperliquid), the
// symbol only the second one claims. A manual trade in the LIVE ring carries no order client id of ours and a
// venue label that is the same for both accounts, so the SYMBOL decided and the live account's
// fill folded into the testnet book. The ring names the account; `route_event_via` asks it
// between the order client id and the symbol.
// -------------------------------------------------------------------------------------------

/// A foreign fill on the symbol ONLY account B claims, arriving in ACCOUNT A's ring, is A's: the
/// ring outranks the symbol. And the reverse. A ring that names no engine, and no ring at all,
/// keep today's answer (the symbol), so the rung adds an answer and removes none.
#[test]
fn a_foreign_fill_routes_by_its_ring_ahead_of_the_symbol() {
    // Account A claims `SYMBOL`, account B claims `SYMBOL_B` only (the ETH-on-testnet shape).
    let core = two_accounts_on_two_symbols();
    let on_b_symbol = wire_fill(SYMBOL_B, "r-1", 2.0);
    let on_a_symbol = wire_fill(SYMBOL, "r-2", 2.0);

    assert_eq!(
        core.route_event_via(&on_b_symbol, ring(ACCOUNT_A)),
        Some(0),
        "A's ring, B's symbol"
    );
    assert_eq!(
        core.route_event_via(&on_a_symbol, ring(ACCOUNT_B)),
        Some(1),
        "B's ring, A's symbol"
    );
    assert_eq!(core.route_event_via(&on_b_symbol, ring(ACCOUNT_B)), Some(1));
    assert_eq!(core.route_event_via(&on_a_symbol, ring(ACCOUNT_A)), Some(0));

    // Fallbacks: the symbol still answers when the ring names nothing mounted, or is absent.
    assert_eq!(core.route_event_via(&on_b_symbol, ring("binance#NEVERMOUNTED")), Some(1));
    assert_eq!(core.route_event_via(&on_b_symbol, None), Some(1));
    assert_eq!(core.route_event(&on_b_symbol), Some(1));
}

/// The symbol two accounts BOTH claim is unattributed without a ring (§5.4) and exact with one.
#[test]
fn a_shared_symbol_foreign_fill_is_attributed_when_its_ring_is_known() {
    let core = two_accounts_of_one_venue();
    let foreign = wire_fill(SYMBOL, "r-3", 1.0);
    assert_eq!(core.route_event_via(&foreign, None), None, "no ring: still unattributed");
    assert_eq!(core.route_event_via(&foreign, ring("binance#NEVERMOUNTED")), None);
    assert_eq!(core.route_event_via(&foreign, ring(ACCOUNT_A)), Some(0));
    assert_eq!(core.route_event_via(&foreign, ring(ACCOUNT_B)), Some(1));
}

/// Our own order's fill keeps routing by its ORDER CLIENT ID, whatever ring carried it.
#[test]
fn the_order_client_id_still_outranks_the_ring() {
    let mut core = two_accounts_on_two_symbols();
    core.set_row_of_name(&oid("ours-on-b"), 1);
    let mut ours = wire_fill(SYMBOL_B, "r-4", 1.0);
    if let Event::Fill(f) = &mut ours {
        f.order_client_id = key("ours-on-b");
    }
    assert_eq!(core.route_event_via(&ours, ring(ACCOUNT_A)), Some(1));
}

/// A ring never claims a fill of another exchange: a binance fill in the bybit ring is routed as
/// before (by the symbol).
#[test]
fn a_ring_of_another_exchange_does_not_claim_the_fill() {
    let core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![
            (0.0, engine_with_account_venue(CANON, ACCOUNT_B, CANON, SYMBOL_B)),
            (0.0, engine_with_account_venue(Venue::Bybit, "bybit", Venue::Bybit, SYMBOL_B)),
        ],
        CoreConfig::default(),
    );
    assert_eq!(core.route_event_via(&wire_fill(SYMBOL_B, "r-5", 1.0), ring("bybit")), Some(1));
}

/// END TO END through `dispatch`, the incident itself: the LIVE ring's foreign fill on a symbol only
/// the TESTNET engine claims must NOT fold into the testnet book (and the reverse). It is routed to
/// the ring's own engine, which does not trade the symbol and so drops the fill
/// (`Engine::accepts_symbol_key`): neither book moves, and reconcile re-converges the live one.
/// The CONTROL is the plain-`Event` door (no ring), which still books by symbol, so the assertion
/// above it cannot pass by the fill never folding at all.
#[test]
fn a_gateway_foreign_fill_never_folds_into_the_other_accounts_book() {
    let mut core = two_accounts_on_two_symbols();

    core.dispatch(from_ring(wire_fill(SYMBOL_B, "d-1", 3.0), ACCOUNT_A, 1));
    assert_eq!(
        held_at(&core, 1, CANON.word(), SYMBOL_B),
        0.0,
        "A's ring, B's symbol: not the testnet book"
    );
    assert_eq!(
        held_at(&core, 0, CANON.word(), SYMBOL_B),
        0.0,
        "…A does not trade it, so nothing folds"
    );

    core.dispatch(from_ring(wire_fill(SYMBOL, "d-2", 5.0), ACCOUNT_B, 1));
    assert_eq!(held_at(&core, 0, CANON.word(), SYMBOL), 0.0, "the reverse: B's ring, A's symbol");
    assert_eq!(held_at(&core, 1, CANON.word(), SYMBOL), 0.0);

    core.dispatch(Ingest::Event(wire_fill(SYMBOL_B, "d-3", 7.0)));
    assert_eq!(
        held_at(&core, 1, CANON.word(), SYMBOL_B),
        7.0,
        "control, no ring: the symbol, as before"
    );
    assert_eq!(held_at(&core, 0, CANON.word(), SYMBOL_B), 0.0);
}

/// END TO END, the case the ring now ANSWERS: both accounts trade the symbol, so the fill was
/// unattributed (nothing folded); with its ring known it folds into exactly that account's book.
#[test]
fn a_gateway_foreign_fill_on_a_shared_symbol_folds_into_its_rings_book() {
    let mut core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![(0.0, engine_with_account_venue(CANON, ACCOUNT_B, CANON, SYMBOL))],
        CoreConfig::default(),
    );

    core.dispatch(from_ring(wire_fill(SYMBOL, "s-1", 3.0), ACCOUNT_A, 1));
    assert_eq!(held_at(&core, 0, CANON.word(), SYMBOL), 3.0, "A's ring: A's book");
    assert_eq!(held_at(&core, 1, CANON.word(), SYMBOL), 0.0);

    core.dispatch(from_ring(wire_fill(SYMBOL, "s-2", 5.0), ACCOUNT_B, 1));
    assert_eq!(held_at(&core, 1, CANON.word(), SYMBOL), 5.0, "B's ring: B's book");
    assert_eq!(held_at(&core, 0, CANON.word(), SYMBOL), 3.0);

    core.dispatch(Ingest::Event(wire_fill(SYMBOL, "s-3", 9.0)));
    assert_eq!(
        held_at(&core, 0, CANON.word(), SYMBOL),
        3.0,
        "no ring, two claimants: still unattributed"
    );
    assert_eq!(held_at(&core, 1, CANON.word(), SYMBOL), 5.0);
}
