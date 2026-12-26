//! The VENUE gate: an addressed submit reaches the engine it names, an unmatched address is refused.

use super::*;
use std::time::Duration;
use vike_log::poll::wait_until;

// ---------------------------------------------------------------------------------------------
// The assertion that would have caught this
// ---------------------------------------------------------------------------------------------

/// **Two addresses, two books.** Each submit names its own venue and appears in the snapshot owned
/// by THAT venue's engine — `OrderView::venue` is the OWNING ENGINE's venue (`vike_core::snapshot::build`
/// zips each registry with the engine it came from), so this discriminates the engine that handled
/// the order rather than echoing the string the request carried.
///
/// The binance half is the load-bearing one: polymarket is the PRIMARY, so an order that failed to
/// route would land there, and this assertion fails naming the wrong owner.
#[test]
fn each_addressed_submit_reaches_the_engine_it_names() {
    vike_log::test_init();
    let (mount, _halt_dir, _publisher, addr) = spawn_two_venue_hub("reaches");
    let (mut control, _features) = control_stream(addr);

    for (order_client_id, venue, symbol) in
        [("vr-primary", PRIMARY_VENUE, PRIMARY_SYMBOL), ("vr-second", SECOND_VENUE, SECOND_SYMBOL)]
    {
        write_frame(&mut control, &command(resting_submit(order_client_id, venue, symbol)))
            .expect("command");
        match read_frame::<_, Response>(&mut control).expect("ack") {
            Response::Ack { order_client_id: echoed, .. } => assert_eq!(echoed, order_client_id),
            other => panic!("expected Ack{{{order_client_id}}}, got {other:?}"),
        }
    }

    let observer = TradehubCoreHandle::connect(addr, OBSERVE_KEY).expect("observe connect");
    assert!(
        wait_until(Duration::from_secs(10), || {
            let s = observer.snapshot();
            ["vr-primary", "vr-second"]
                .iter()
                .all(|c| s.orders.iter().any(|o| Some(o.order_client_id) == named_order(c)))
        }),
        "both control-submitted orders must reach the pushed snapshot"
    );
    let snap = observer.snapshot();
    let owner = |order_client_id: &str| {
        snap.orders
            .iter()
            .find(|o| Some(o.order_client_id) == named_order(order_client_id))
            .unwrap_or_else(|| panic!("order {order_client_id} present"))
            .venue
    };
    assert_eq!(
        owner("vr-primary"),
        vike_model::Named::from_word(PRIMARY_VENUE),
        "the order naming the primary venue is owned by the primary engine"
    );
    assert_eq!(
        owner("vr-second"),
        vike_model::Named::from_word(SECOND_VENUE),
        "the order naming the SECOND venue must be owned by the SECOND engine — owned by \
         `{PRIMARY_VENUE}` here would be exactly the misroute this suite exists for"
    );

    mount.handle.shutdown_and_join();
}

// ---------------------------------------------------------------------------------------------
// The refusal
// ---------------------------------------------------------------------------------------------

/// **An address this node cannot match is REFUSED, and the refusal names what it does have.**
/// Nothing is booked — on either engine — so the operator's retry is against a node whose state is
/// exactly what it was.
#[test]
fn an_unmatched_address_is_refused_naming_the_venues_this_node_runs() {
    vike_log::test_init();
    let (mount, _halt_dir, _publisher, addr) = spawn_two_venue_hub("unmatched");
    let (mut control, _features) = control_stream(addr);

    write_frame(&mut control, &command(resting_submit("vr-nowhere", UNMOUNTED_VENUE, "ANY")))
        .expect("command");
    let msg = match read_frame::<_, Response>(&mut control).expect("reply") {
        Response::Error(msg) => msg,
        other => panic!("expected Error for an unmatched venue, got {other:?}"),
    };
    assert!(msg.contains(UNMOUNTED_VENUE), "the refusal names the venue that was asked for: {msg}");
    assert!(msg.contains(PRIMARY_VENUE), "...and the venues this node DOES run: {msg}");
    assert!(msg.contains(SECOND_VENUE), "...both of them: {msg}");

    // The connection SURVIVES a refusal (it is not fatal), so the same peer can immediately send a
    // correctly-addressed command — which is what makes "refusing costs one retry" true rather
    // than merely claimed.
    write_frame(&mut control, &command(resting_submit("vr-retry", SECOND_VENUE, SECOND_SYMBOL)))
        .expect("retry");
    match read_frame::<_, Response>(&mut control).expect("ack") {
        Response::Ack { order_client_id, .. } => assert_eq!(order_client_id, "vr-retry"),
        other => panic!("expected Ack after the refusal, got {other:?}"),
    }

    let observer = TradehubCoreHandle::connect(addr, OBSERVE_KEY).expect("observe connect");
    assert!(
        wait_until(Duration::from_secs(10), || observer
            .snapshot()
            .orders
            .iter()
            .any(|o| Some(o.order_client_id) == named_order("vr-retry"))),
        "the retry must book (so the absence below is a real absence, not an un-drained snapshot)"
    );
    assert!(
        !observer
            .snapshot()
            .orders
            .iter()
            .any(|o| Some(o.order_client_id) == named_order("vr-nowhere")),
        "the refused order must exist on NO engine — refusing means refusing, not re-addressing: \
         {:?}",
        observer
            .snapshot()
            .orders
            .iter()
            .map(|o| (&o.order_client_id, &o.venue))
            .collect::<Vec<_>>()
    );

    mount.handle.shutdown_and_join();
}

/// The risk-REDUCING venue verbs are refused on an unmatched address too, and the UNSCOPED panic
/// button never is.
///
/// ⚠ The judgment here is deliberate and goes the same way as the submit: a `close-all okx`
/// against a node with no okx engine used to reach `exit_scope_engines`' empty-set fallback and act
/// on engine 0 — it would CANCEL the resting orders of a book the operator was not talking about.
/// Refusing costs a retry; acting cancels the wrong quotes. The unscoped form (`venue: None`) names
/// the whole set and is the one shape that must never need an argument, so the gate cannot see it
/// at all (`CommandWire::addressed_venue` answers `None`).
#[test]
fn a_scoped_exit_is_refused_on_an_unmatched_venue_while_the_unscoped_panic_button_is_not() {
    vike_log::test_init();
    let (mount, _halt_dir, _publisher, addr) = spawn_two_venue_hub("exit");
    let (mut control, _features) = control_stream(addr);

    write_frame(
        &mut control,
        &command(CommandWire::MarketExit {
            venue: Some(UNMOUNTED_VENUE.to_string()),
            account: None,
        }),
    )
    .expect("command");
    match read_frame::<_, Response>(&mut control).expect("reply") {
        Response::Error(msg) => {
            assert!(msg.contains(UNMOUNTED_VENUE), "the scoped exit refusal names it: {msg}")
        }
        other => panic!("expected Error for a scoped exit on an unmatched venue, got {other:?}"),
    }

    write_frame(&mut control, &command(CommandWire::MarketExit { venue: None, account: None }))
        .expect("command");
    match read_frame::<_, Response>(&mut control).expect("reply") {
        // The account-wide convention: an empty order client id, and an Ack rather than a refusal.
        Response::Ack { order_client_id, .. } => {
            assert!(order_client_id.is_empty(), "account-wide verbs echo no order client id")
        }
        other => panic!(
            "the UNSCOPED panic button must never be refused by the routing gate, got {other:?}"
        ),
    }

    mount.handle.shutdown_and_join();
}

/// **A plain submit naming a symbol its engine does not trade is refused over the wire, on a Command
/// and on its Preview, and books nothing** when the engine is a PAPER one (this fixture's binance
/// engine): a paper account is one book, so `VR_OTHER_COIN` there would be filled on the wrong
/// instrument. (A `demo` or `live` engine of binance, bybit or aster admits the symbol instead:
/// `server/tests/admits_any_symbol.rs`.) The engine's own symbol is Acked as before, and so is a
/// foreign token on polymarket is refused the same way on its paper engine (its row was `PerOrder`, which let
/// it through, until the outcome-token door made it `Admits`).
#[test]
fn a_foreign_symbol_is_refused_on_a_paper_engine_of_every_venue() {
    vike_log::test_init();
    let (mount, _halt_dir, _publisher, addr) = spawn_two_venue_hub("foreign-symbol");
    let (mut control, _features) = control_stream(addr);

    write_frame(
        &mut control,
        &command(resting_submit("vr-foreign", SECOND_VENUE, "VR_OTHER_COIN")),
    )
    .expect("command");
    let msg = match read_frame::<_, Response>(&mut control).expect("reply") {
        Response::Error(msg) => msg,
        other => panic!("a foreign symbol on a welded engine must be REFUSED, got {other:?}"),
    };
    assert!(
        msg.contains("`VR_OTHER_COIN`") && msg.contains(&format!("`{SECOND_SYMBOL}`")),
        "{msg}"
    );

    write_frame(
        &mut control,
        &Request::Preview(resting_submit("vr-foreign-pv", SECOND_VENUE, "VR_OTHER_COIN")),
    )
    .expect("preview");
    match read_frame::<_, Response>(&mut control).expect("reply") {
        Response::Preview { accepted, reason, .. } => {
            assert!(!accepted, "the dry run agrees with the command");
            assert_eq!(reason.as_deref(), Some(msg.as_str()), "...in the same words");
        }
        other => panic!("expected Preview, got {other:?}"),
    }

    write_frame(&mut control, &command(resting_submit("vr-own", SECOND_VENUE, SECOND_SYMBOL)))
        .expect("command");
    match read_frame::<_, Response>(&mut control).expect("ack") {
        Response::Ack { order_client_id, .. } => assert_eq!(order_client_id, "vr-own"),
        other => panic!("the engine's own symbol is Acked as before: {other:?}"),
    }
    write_frame(&mut control, &command(resting_submit("vr-poly", PRIMARY_VENUE, "VR_OTHER_TOKEN")))
        .expect("command");
    match read_frame::<_, Response>(&mut control).expect("reply") {
        Response::Error(msg) => assert!(
            msg.contains("`VR_OTHER_TOKEN`")
                && msg.contains("trades only the symbol it was started on"),
            "{msg}"
        ),
        other => panic!("a foreign token on a paper polymarket engine must be REFUSED: {other:?}"),
    }

    let observer = TradehubCoreHandle::connect(addr, OBSERVE_KEY).expect("observe connect");
    assert!(
        wait_until(Duration::from_secs(10), || observer
            .snapshot()
            .orders
            .iter()
            .any(|o| Some(o.order_client_id) == named_order("vr-own"))),
        "the accepted order books (so the absence below is real)"
    );
    assert!(
        !observer
            .snapshot()
            .orders
            .iter()
            .any(|o| Some(o.order_client_id) == named_order("vr-foreign")),
        "the refused order exists on no engine"
    );
    mount.handle.shutdown_and_join();
}
