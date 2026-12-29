//! ExecutionClientDukascopy integration tests against the scripted fake bridge
//! (src/bin/fake_jforex_bridge.rs) — no Java, no network. The fake bridge speaks the
//! real stdio protocol, so these tests cover: handshake (ready/fatal/silent-death),
//! the Rust-emitted OrderSubmitted, venue-derived Accepted/Filled/Canceled flowing
//! through the ingest lane, dead-child synthetic rejection, and shutdown/reap.

use std::time::Duration;
use vike_model::Venue;
use vike_order_sessions::test_support::{key, table};

use crate::support::{BRIDGE, config, launches};
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::transport::ErrorKind;
use vike_dukascopy::ExecutionClientDukascopy;
use vike_dukascopy::refusals::RefusalDukascopyOrder;
use vike_dukascopy::test_support::order;
use vike_execution::testing::recv_event;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_model::OrderCancelIntent;
use vike_model::OrderRequest;
use vike_model::events::{CancelCause, Event};

#[test]
fn ladder_flows_submitted_accepted_filled_canceled() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready");

    client.submit(&order("c1"), &table()).unwrap();

    // Rust-side synchronous OrderSubmitted first…
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("c1")),
        other => panic!("expected OrderSubmitted, got {other:?}"),
    }
    // …then the venue-derived lifecycle from the (fake) sidecar.
    match recv_event(&mut rx) {
        Event::OrderAccepted(e) => {
            assert_eq!(e.order_client_id, key("c1"));
            assert!(e.venue_order_id.is_some());
        }
        other => panic!("expected OrderAccepted, got {other:?}"),
    }
    // Dual-publish contract: the bare FillEvent (which the core Account folds into
    // position/PnL) arrives FIRST, then the OrderFilled wrap (which the FSM applies).
    match recv_event(&mut rx) {
        Event::Fill(fill) => {
            assert_eq!(fill.order_client_id, key("c1"));
            assert_eq!(fill.venue, vike_model::Venue::Dukascopy); // core routes on this exact string
            assert_eq!(fill.symbol, "EURUSD"); // canonical, not EUR/USD
            assert_eq!(fill.side, 1);
            assert_eq!(fill.last_qty, 1000.0); // units, not JForex millions
        }
        other => panic!("expected bare Fill first, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderFilled(e) => {
            assert_eq!(e.order_client_id, key("c1"));
            assert_eq!(e.fill.venue, vike_model::Venue::Dukascopy);
            assert_eq!(e.fill.symbol, "EURUSD");
            assert_eq!(e.fill.side, 1);
            assert_eq!(e.fill.last_qty, 1000.0);
        }
        other => panic!("expected OrderFilled wrap, got {other:?}"),
    }

    client.cancel(key("c1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    match recv_event(&mut rx) {
        Event::OrderCanceled(e) => assert_eq!(e.order_client_id, key("c1")),
        other => panic!("expected OrderCanceled, got {other:?}"),
    }

    client.detach(); // shutdown + reap; must not hang or panic
}

/// **An order named by its USER name is filled under its user name** (decision 0290): the client sends the kept row's
/// WIRE name (`AAPL.US/USD` for the share CFD `AAPL.CFD`: `src/execution/mod.rs`'s
/// `the_sidecar_is_sent_the_kept_rows_wire_name`), the fake stamps its fill with what it was sent, which is what the
/// sidecar's `OrderMap.canonicalSymbol` writes for that instrument, and the reader books the fill under the user name
/// again. A pair's six letters are the same both ways.
#[test]
fn an_order_by_its_user_name_is_filled_under_its_user_name() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready");
    for (order_client_id, user) in [("cfd", "AAPL.CFD"), ("pair", "EURUSD")] {
        client
            .submit(&OrderRequest { symbol: user.into(), ..order(order_client_id) }, &table())
            .unwrap();
        assert!(
            matches!(recv_event(&mut rx), Event::OrderSubmitted(e) if e.order_client_id == key(order_client_id))
        );
        assert!(matches!(recv_event(&mut rx), Event::OrderAccepted(_)));
        match recv_event(&mut rx) {
            Event::Fill(fill) => {
                assert_eq!(fill.order_client_id, key(order_client_id));
                assert_eq!(fill.symbol, user, "the bare fill is booked under the user name");
            }
            other => panic!("expected the bare Fill, got {other:?}"),
        }
        match recv_event(&mut rx) {
            Event::OrderFilled(e) => assert_eq!(e.fill.symbol, user, "and so is the wrap"),
            other => panic!("expected OrderFilled, got {other:?}"),
        }
    }
    client.detach();
}

/// The error a spawn of the fake in `mode` fails with, `Debug`-printed (the spawn must fail).
fn spawn_failure(mode: &str) -> String {
    let (events, _rx) = event_channel(8);
    let spawned =
        ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[mode.into()], &config(), events);
    format!("{:?}", spawned.err().unwrap_or_else(|| panic!("{mode} must fail spawn")))
}

#[test]
fn fatal_handshake_is_unavailable() {
    // The fake's refusal names no network failure: a kind that parks.
    assert_eq!(spawn_failure("fatal"), "Unavailable(Unknown)");
}

/// **A first start that fails leaves its words on the account's cell**: `DukascopyError::Unavailable` carries none, and
/// the gatewayhub's refusal reads them there (`vike_dukascopy::feed::start_failure` of the route key), or `trade health`
/// could only point at the journal for why the account is down.
#[test]
fn a_refused_first_start_leaves_the_sidecars_words_on_the_cell() {
    const ROUTE: &str = "dukascopy#REFUSEDSTART";
    let (mut events, _rx) = event_channel(8);
    events.route_key =
        Some(vike_model::accounts::account_keys::AccountRef::from_word(ROUTE).expect("a key"));
    let spawned = ExecutionClientDukascopy::spawn_with_attempts_quoting(
        BRIDGE,
        &["fatal".into()],
        &config(),
        events,
        vike_dukascopy::feed::QuoteBus::new(),
        SHORT_WAIT,
        1,
    );
    assert!(spawned.is_err());
    let why = vike_dukascopy::feed::start_failure(
        vike_model::accounts::account_keys::AccountRef::from_word(ROUTE).expect("a key"),
    )
    .expect("a refused start reads down");
    assert!(why.contains("fatal"), "{why}");
}

#[test]
fn silent_child_death_is_unavailable() {
    // "silent" exits without printing anything: reader hits EOF, handshake channel
    // disconnects, spawn returns Unavailable immediately (not after the 300s timeout), of a kind
    // that parks: a sidecar dead without a word is not the venue's failure.
    assert_eq!(spawn_failure("silent"), "Unavailable(Unknown)");
}

#[test]
fn dead_child_synthesizes_order_rejected() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["ready-die".into()],
        &config(),
        events,
    )
    .expect("ready-die mode still handshakes ready");

    // The child exits right after `ready`. A submit refused once the sidecar is known down, or whose stdin write
    // failed, was NOT sent and is rejected ("bridge unavailable"). One whose write slipped into the pipe before the
    // death was never answered: its outcome is unknown, so the reader's EOF drain rejects it no more (decision 0303)
    // and it is left to the stuck-order ladder. So keep a modest retry until the refusal comes.
    let mut saw_rejected = false;
    'outer: for i in 0..10 {
        client.submit(&order(&format!("c{i}")), &table()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        // Drain whatever arrived; stop at the first OrderRejected.
        loop {
            match try_recv_event(&mut rx) {
                Some(Event::OrderRejected(e)) => {
                    // "bridge unavailable", NOT sent: known down (its words are the down state's), or the write failed.
                    let unavailable = [
                        RefusalDukascopyOrder::DownSubmit { words: String::new() }.error_code().id,
                        RefusalDukascopyOrder::WriteFailedSubmit.error_code().id,
                    ];
                    assert!(
                        e.error
                            .map(vike_errors::NestedError::written)
                            .as_ref()
                            .is_some_and(|code| unavailable.contains(&code.id)),
                        "unexpected rejection: {e:?}"
                    );
                    saw_rejected = true;
                    break 'outer;
                }
                Some(_) => continue, // OrderSubmitted etc.
                None => break,
            }
        }
    }
    assert!(saw_rejected, "dead child never produced a synthetic OrderRejected");
}

#[test]
fn pre_ready_ghost_events_are_dropped() {
    let (events, mut rx) = event_channel(64);
    // "ghost" emits an event envelope BEFORE `ready` — a protocol violation the
    // reader must drop (never pump into ingest), while the handshake still succeeds.
    let mut client =
        ExecutionClientDukascopy::spawn_with_program(BRIDGE, &["ghost".into()], &config(), events)
            .expect("ghost mode still handshakes ready");

    client.submit(&order("c1"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("c1")),
        other => panic!("expected OrderSubmitted, got {other:?}"),
    }
    // The very next event must be c1's Accepted — NOT the pre-ready ghost event.
    match recv_event(&mut rx) {
        Event::OrderAccepted(e) => assert_eq!(e.order_client_id, key("c1")),
        other => panic!("ghost event leaked into ingest: {other:?}"),
    }
    client.detach();
}

#[test]
fn reader_eof_rejects_accepted_but_unterminated_order() {
    let (events, mut rx) = event_channel(64);
    // "accept-die": the submit is Accepted (non-terminal) and the child then dies —
    // the reader's EOF drain must synthesize the terminal rejection for it. A resting LIMIT:
    // an accepted MARKET order ends canceled instead (`tests/sidecar/dukascopy_restart.rs`).
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["accept-die".into()],
        &config(),
        events,
    )
    .expect("accept-die mode still handshakes ready");

    client.submit(&resting_limit("c1"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("c1")),
        other => panic!("expected OrderSubmitted, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderAccepted(e) => assert_eq!(e.order_client_id, key("c1")),
        other => panic!("expected OrderAccepted, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderRejected(e) => {
            assert_eq!(e.order_client_id, key("c1"));
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                RefusalDukascopyOrder::BridgeDied.checked_error(),
                "{e:?}"
            );
        }
        other => panic!("expected synthetic OrderRejected from EOF drain, got {other:?}"),
    }
    client.detach();
}

/// **A fill the venue refuses AFTER it accepted the order ends the order `OrderCanceled`, in the venue's words, and the
/// order FSM takes it.** The defect (v0.1.96): the jar answers the venue's `ORDER_FILL_REJECTED` after its
/// `ORDER_SUBMIT_OK` with `OrderRejected`, which the FSM takes only from `Initialized`/`Submitted`: the core dropped it
/// and the order stayed `Accepted` for ever. The jar after v0.1.96 sends the cancel itself; the fake speaks the OLD
/// jar's shape, so this is the client's half, which holds for every jar. The control: an order the venue never
/// accepted (`refused`) keeps its rejection. Each event is folded through the real FSM (`OrderRecord::apply`).
#[test]
fn a_fill_the_venue_rejects_after_accepting_the_order_ends_it_canceled_in_its_words() {
    use vike_model::{OrderRecord, OrderStatus};
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["fill-reject".into()],
        &config(),
        events,
    )
    .expect("ready");
    for (order_client_id, end) in
        [("c1", OrderStatus::Canceled), ("refused", OrderStatus::Rejected)]
    {
        let req = order(order_client_id);
        let mut mo = OrderRecord::new(req.clone());
        client.submit(&req, &table()).unwrap();
        let mut last = None;
        while !mo.status.is_terminal() {
            let event = recv_event(&mut rx);
            if let Err(e) = mo.apply(&event) {
                panic!(
                    "{order_client_id}: the order FSM refused {event:?} ({e:?}): the order would stay {:?}",
                    mo.status
                );
            }
            last = Some(event);
        }
        assert_eq!(mo.status, end, "{order_client_id}");
        const WORDS: &str = "fill rejected: scripted venue refusal";
        match last {
            Some(Event::OrderCanceled(c)) => {
                assert_eq!(c.cause, CancelCause::Refused, "{order_client_id}: {c:?}");
                let why = RefusalDukascopyOrder::EndedAfterAccepting { words: WORDS.into() };
                assert_eq!(
                    c.error.map(vike_errors::NestedError::written),
                    why.checked_error(),
                    "{order_client_id}: in the venue's words: {c:?}"
                );
            }
            Some(Event::OrderRejected(r)) => {
                // the jar's relayed refusal (`jar_said`): the error of its line's words, byte for byte
                let said = RefusalBridgeCoreOrder::Said { words: WORDS.into() };
                assert_eq!(
                    r,
                    vike_model::events::OrderRejected {
                        error: said.checked_error().map(vike_errors::NestedError::new),
                        ..r.clone()
                    },
                    "{order_client_id}: in the venue's words"
                );
            }
            other => panic!("{order_client_id}: ended by {other:?}"),
        }
    }
    client.detach();
}

/// **Every cancel the jar relays reaches the node typed** (`Proto.java`'s `orderCanceled`, read by `crate::execution`'s
/// `jar_canceled`): one row per reason the jar ends an accepted order with, its line as the jar writes it, and the
/// cause and the error the node holds. JForex's own refusal is its words (`Said`); a refusal or a guard of the jar's
/// own is its code's catalog id, rendering the line's sentence; a JForex reason the jar cannot name, a jar from before
/// the cause and a newer jar's word are the venue's unmapped words (`CancelCause::VenueUnknown`, the words said at WARN
/// and carried by no record). An error renders the line's words, byte for byte, in every row that has one.
#[test]
fn every_cancel_the_jar_relays_reaches_the_node_typed() {
    use RefusalDukascopyOrder as R;
    let said = |w: &str| RefusalBridgeCoreOrder::Said { words: w.into() }.checked_error();
    let own = |r: R, w: &str| {
        assert_eq!(r.to_string(), w, "{r:?} renders the line's sentence");
        r.checked_error()
    };
    // the words are on the WARN line alone
    let unmapped = |_words: &str| CancelCause::VenueUnknown;
    const UNASKED: &str = "venue closed/canceled unfilled remainder";
    const FILL: &str = "fill rejected: no margin";
    const NO_LEG: &str = "net-close failed: no close leg accepted";
    const SUBMIT: &str = "net remainder submit failed: com.dukascopy.api.JFException: no";
    const NOT_SET: &str = "stop-loss not set on order 11: Dukascopy rejected the stop-loss: no (the stop-loss \
                           set on 1 other order(s) was taken back)";
    const UNANSWERED: &str = "stop-loss not set on order 11: no answer from Dukascopy within 2s; the stop-loss \
                              may still have been changed - check the order in JForex";
    // (order client id, the line's words, its cause word, its code word, the cause and the error the node holds)
    let rows = [
        ("user", "", Some("user"), None, CancelCause::User, None),
        ("venue", UNASKED, Some("venue"), None, CancelCause::Venue, None),
        ("venue_unnamed", UNASKED, None, None, unmapped(UNASKED), None),
        (
            "oco",
            "the protected order was closed by its stop-loss, which takes this take-profit with it",
            Some("oco"),
            None,
            CancelCause::Oco,
            None,
        ),
        (
            "reduce_only",
            "the protected order was closed by another request",
            Some("reduce_only"),
            None,
            CancelCause::ReduceOnly,
            None,
        ),
        ("fill_rejected", FILL, Some("refused"), None, CancelCause::Refused, said(FILL)),
        (
            "remainder_rejected",
            "net remainder rejected: no liquidity",
            Some("refused"),
            None,
            CancelCause::Refused,
            said("net remainder rejected: no liquidity"),
        ),
        (
            "remainder_fill_rejected",
            "net remainder fill rejected: no margin",
            Some("refused"),
            None,
            CancelCause::Refused,
            said("net remainder fill rejected: no margin"),
        ),
        (
            "close_rejected",
            "close rejected: market closed",
            Some("refused"),
            None,
            CancelCause::Refused,
            said("close rejected: market closed"),
        ),
        (
            "no_leg",
            NO_LEG,
            Some("refused"),
            Some("net_close_no_leg"),
            CancelCause::Refused,
            own(R::NetCloseNoLeg, NO_LEG),
        ),
        (
            "submit_failed",
            SUBMIT,
            Some("refused"),
            Some("net_remainder_submit_failed"),
            CancelCause::Refused,
            own(R::NetRemainderSubmitFailed { words: SUBMIT.into() }, SUBMIT),
        ),
        (
            "not_set",
            NOT_SET,
            Some("refused"),
            Some("protection_not_set"),
            CancelCause::Refused,
            own(R::ProtectionNotSet { words: NOT_SET.into() }, NOT_SET),
        ),
        (
            "unanswered",
            UNANSWERED,
            Some("node"),
            Some("protection_unanswered"),
            CancelCause::Node,
            own(R::ProtectionUnanswered { words: UNANSWERED.into() }, UNANSWERED),
        ),
        // a jar from before the cause, and a newer jar's words this build does not read
        ("old_jar", FILL, None, None, unmapped(FILL), None),
        ("newer_cause", FILL, Some("a_newer_cause"), None, unmapped(FILL), None),
        (
            "newer_code",
            FILL,
            Some("refused"),
            Some("a_newer_code"),
            CancelCause::Refused,
            said(FILL),
        ),
        ("newer_guard", UNANSWERED, Some("node"), Some("a_newer_code"), CancelCause::Node, None),
    ];
    let dir =
        vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-jar-cancels")
            .expect("scratch dir for the cancel lines");
    let file = dir.path().join("cancels");
    let lines: Vec<String> = rows
        .iter()
        .map(|(id, words, cause, code, ..)| {
            // `Proto.java`'s `evt` fields, then `orderCanceled`'s
            let mut fields = serde_json::Map::new();
            fields.insert("type".into(), "OrderCanceled".into());
            fields.insert("order_client_id".into(), (*id).into());
            fields.insert("timestamp".into(), 1.into());
            fields.insert("reason".into(), (*words).into());
            if let Some(cause) = cause {
                fields.insert("cause".into(), (*cause).into());
            }
            if let Some(code) = code {
                fields.insert("code".into(), (*code).into());
            }
            format!("{id} {}", serde_json::json!({ "kind": "event", "event": fields }))
        })
        .collect();
    std::fs::write(&file, lines.join("\n")).expect("the cancel lines");

    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["jar-lines".into(), file.display().to_string()],
        &config(),
        events,
    )
    .expect("ready");
    for (id, _, _, _, cause, error) in rows {
        client.submit(&order(id), &table()).unwrap();
        let c = loop {
            match recv_event(&mut rx) {
                Event::OrderCanceled(c) => break c,
                Event::OrderSubmitted(_) | Event::OrderAccepted(_) => {}
                other => panic!("{id}: expected its OrderCanceled, got {other:?}"),
            }
        };
        assert_eq!(c.order_client_id, key(id));
        assert_eq!(c.cause, cause, "{id}");
        assert_eq!(c.error.map(vike_errors::NestedError::written), error, "{id}: {c:?}");
    }
    client.detach();
}

/// **A sidecar fill with no price or no quantity is never booked** (`vike_bridge_core::event_map::fill_is_bookable`):
/// the jar's two lines of a fill (`Proto.java`'s `orderFilled`, `OrderMap.fill`'s fields) at a price of 0 or with a
/// zero or negative quantity reach the node as neither the bare fill nor its wrap (and a pair with no price at all does
/// not decode); the same pair with a price and a quantity, sent after them on the same pipe, is booked as it always was.
#[test]
fn a_sidecar_fill_with_no_price_or_no_quantity_is_never_booked() {
    // `(order client id, last_qty, last_price)`: `None` writes the fill with no `last_price` field
    let rows: [(&str, f64, Option<f64>); 5] = [
        ("price_zero", 1000.0, Some(0.0)),
        ("qty_zero", 0.0, Some(1.1)),
        ("qty_negative", -1000.0, Some(1.1)),
        ("price_missing", 1000.0, None),
        ("whole", 1000.0, Some(1.1)),
    ];
    let dir =
        vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-jar-fills")
            .expect("scratch dir for the fill lines");
    let file = dir.path().join("fills");
    let mut lines = Vec::new();
    for (id, qty, price) in rows {
        let mut fill = serde_json::json!({
            "trade_id": format!("FAKE-1:{id}"), "order_client_id": id, "venue": "dukascopy",
            "symbol": "EURUSD", "side": 1, "last_qty": qty, "commission": 0.0,
            "liquidity_side": "taker", "timestamp": 1,
        });
        if let Some(price) = price {
            fill["last_price"] = price.into();
        }
        let mut bare = fill.clone();
        bare["type"] = "FillEvent".into();
        let wrap = serde_json::json!({
            "type": "OrderFilled", "order_client_id": id, "timestamp": 1, "fill": fill,
        });
        for event in [bare, wrap] {
            lines.push(format!("{id} {}", serde_json::json!({ "kind": "event", "event": event })));
        }
    }
    std::fs::write(&file, lines.join("\n")).expect("the fill lines");

    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["jar-lines".into(), file.display().to_string()],
        &config(),
        events,
    )
    .expect("ready");
    for (id, ..) in rows {
        client.submit(&order(id), &table()).unwrap();
    }
    // The reader is one ordered pipe: every refused fill's lines came before `whole`'s, so reaching its wrap proves
    // nothing else was sent.
    let mut booked = Vec::new();
    loop {
        match recv_event(&mut rx) {
            Event::OrderSubmitted(_) | Event::OrderAccepted(_) => {}
            Event::Fill(f) => booked.push(("Fill", f.order_client_id, f.last_qty, f.last_price)),
            Event::OrderFilled(w) => {
                booked.push(("OrderFilled", w.order_client_id, w.fill.last_qty, w.fill.last_price));
                if w.order_client_id == key("whole") {
                    break;
                }
            }
            other => panic!("expected only accepts and `whole`'s fill, got {other:?}"),
        }
    }
    assert_eq!(
        booked,
        [("Fill", key("whole"), 1000.0, 1.1), ("OrderFilled", key("whole"), 1000.0, 1.1)]
    );
    client.detach();
}

/// Non-blocking receive helper for the dead-child polling loop.
fn try_recv_event(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) -> Option<Event> {
    match rx.try_recv() {
        Ok(ingest) if ingest.venue_event().is_some() => ingest.into_venue_event(),
        Ok(other) => panic!("expected a venue event, got {other:?}"),
        Err(_) => None,
    }
}

// ---------------------------------------------------------------------------------------------
// The HALT sentinel on a BESPOKE client
// ---------------------------------------------------------------------------------------------
//
// This venue inherits nothing: it owns a child process rather than a `vike_bridge_core::ExecutionClientActor`,
// so the shared submit boundary every other venue's `submit` delegates to does not exist here and
// the sentinel had to be read by hand. `docs/ops/kill-switches.md` carried the absence as a LATENT
// gap — nothing in production started this venue then, so nothing could leak past an engaged switch
// today; what it could do is have somebody wire the venue and inherit the silence with it.
//
// The sentinel path is INJECTED (`with_halt_path`), never resolved: `halt_path_from_env`
// memoizes in a `OnceLock`, so a test that engaged the process-wide one would engage it for every
// other test in this binary. Same idiom, and same reason, as
// `crates/vike-bridge-core/tests/exec_actor_halt.rs`.

/// A self-deleting directory plus a not-yet-existing sentinel path inside it.
///
/// ⚠ Returns the `ScratchDir` ALONGSIDE the path and the caller must BIND it: dropping the guard
/// removes the directory the sentinel lives in, out from under a client still consulting it. The
/// guard is the point — `crates/vike-ops/tests/hygiene/journal_scratch_gate.rs` refuses a bare
/// `env::temp_dir().join(...)` that creates something, because a hand-rolled cleanup line does not
/// run on the panic path and this repo has measured what that leaks. `ScratchDir::create_in` is one
/// of the three shapes that gate accepts, and it needs no new dependency here: `vike-model` is
/// layer 10 and already a normal dep of this crate.
fn halt_sentinel(tag: &str) -> (vike_paths::scratch::ScratchDir, std::path::PathBuf) {
    let dir = vike_paths::scratch::ScratchDir::create_in(
        &std::env::temp_dir(),
        &format!("vike-duka-halt-{tag}"),
    )
    .expect("scratch dir for the sentinel");
    let path = dir.path().join("HALT");
    (dir, path)
}

/// `order`, with the caller-asserted reducing flag set — the ONE piece of evidence a boundary with
/// no position book has.
fn reducing(order_client_id: &str) -> OrderRequest {
    OrderRequest { reduce_only: true, ..order(order_client_id) }
}

/// THE regression test for this venue's half of kill-switch gap 3.
///
/// Three phases in ONE client, because each is the other's control:
///
///   1. engaged + OPENING → a terminal `OrderRejected` carrying the shared halt wording, and the
///      order never reaches the sidecar (no `OrderSubmitted`, which this client emits itself the
///      instant a submit is admitted — so its ABSENCE is the proof the refusal happened first);
///   2. still engaged + REDUCING → admitted, because a kill switch that traps an operator in a
///      position is the failure this whole exemption exists to prevent;
///   3. sentinel removed + the SAME opening order → admitted. Without this a client that had simply
///      stopped submitting anything at all would pass phase 1.
///
/// ⚠ Mutation proof: delete the `halt_engaged()` arm from `ExecutionClientDukascopy::submit` and
/// phase 1 goes red on the `OrderSubmitted` it then emits.
#[test]
fn an_engaged_sentinel_refuses_an_opening_submit_and_still_admits_a_reducing_one() {
    let (_dir, sentinel) = halt_sentinel("submit");
    std::fs::write(&sentinel, b"").expect("engage the sentinel");

    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready")
        .with_halt_path(sentinel.clone());

    // 1. OPENING, halted.
    client.submit(&order("opening"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderRejected(e) => {
            assert_eq!(e.order_client_id, key("opening"));
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                vike_model::RefusalOrderDenial::HaltFile.checked_error(),
                "the refusal is SHARED with every other enforcing client — a GUI or a test that \
                 recognises a halt rejection recognises it by this error: {e:?}"
            );
        }
        other => panic!(
            "an opening submit under an engaged sentinel must be REFUSED terminally, and must not \
             reach the sidecar. Got: {other:?}"
        ),
    }

    // 2. REDUCING, still halted. `OrderSubmitted` is this client's own synchronous half, so seeing
    //    it at all means the request went past the boundary; `OrderAccepted` comes from the sidecar.
    client.submit(&reducing("exit"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("exit")),
        other => panic!(
            "a reduce_only submit must still go out under a halt — halting may never trap an \
             operator in a position. Got: {other:?}"
        ),
    }
    match recv_event(&mut rx) {
        Event::OrderAccepted(e) => assert_eq!(e.order_client_id, key("exit")),
        other => {
            panic!("expected the sidecar's OrderAccepted for the admitted exit, got {other:?}")
        }
    }
    // ⚠ The sidecar then FILLS the exit — the bare `Fill` and the `OrderFilled` wrap, the way the
    // real one dual-publishes — and does it ASYNCHRONOUSLY. Left on the channel, those two can be
    // queued ahead of phase 3's `OrderSubmitted` (which this client emits synchronously at submit),
    // and phase 3 then read the exit's fill as its answer: a CI flake, first seen 2026-09-28.
    // Reading them here makes the order of the channel a fact rather than a race.
    match recv_event(&mut rx) {
        Event::Fill(f) => assert_eq!(f.order_client_id, key("exit")),
        other => panic!("expected the sidecar's Fill for the admitted exit, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderFilled(e) => assert_eq!(e.order_client_id, key("exit")),
        other => panic!("expected the sidecar's OrderFilled for the admitted exit, got {other:?}"),
    }

    // 3. Disengage: the SAME opening order now goes through.
    std::fs::remove_file(&sentinel).expect("disengage");
    client.submit(&order("opening-again"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("opening-again")),
        other => panic!(
            "with the sentinel gone the SAME opening order must go out — otherwise phase 1 proves \
             nothing about the halt. Got: {other:?}"
        ),
    }

    client.detach();
}

/// A CANCEL is never gated, on this client as on every other: a kill switch must let an operator
/// out. Its own test rather than a fourth phase above, because the property is unconditional —
/// there is no arm to add and this is what stops one being added.
#[test]
fn a_cancel_passes_straight_through_an_engaged_sentinel() {
    let (_dir, sentinel) = halt_sentinel("cancel");
    std::fs::write(&sentinel, b"").expect("engage the sentinel");

    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready")
        .with_halt_path(sentinel.clone());

    client.cancel(key("resting"), &table(), OrderCancelIntent::Unspecified).unwrap();
    match recv_event(&mut rx) {
        Event::OrderCanceled(e) => assert_eq!(e.order_client_id, key("resting")),
        other => panic!("a cancel is never halt-gated, got {other:?}"),
    }

    let _ = std::fs::remove_file(&sentinel);
    client.detach();
}

/// The fake bridge's report of the `user.home` it was given — `<user.home>/JForex/user-home.txt`.
///
/// Spelled here as well as in `crates/bridges/dukascopy/src/bin/fake_jforex_bridge.rs` because a
/// bin's constants are not importable from an integration test. Drift between the two makes the
/// test below FAIL (the file is looked for and not found), never pass quietly.
const JFOREX_FOLDER: &str = "JForex";
const USER_HOME_REPORT: &str = "user-home.txt";

/// **The sidecar is started with the PROJECT's JForex home** — the behavioural half of the
/// `-Duser.home=` fix, driven through a real child process.
///
/// # ⚠ What this proves, and what it does not
///
/// It PROVES: `ExecutionClientDukascopy::spawn` delivers `-Duser.home=<home>` to a real spawned
/// process as one intact argv element, positioned inside the section a JVM reads its own options
/// from (before `-jar`), with the path surviving the trip through the operating system's argument
/// marshalling byte-for-byte — the stub writes back the exact string it received and this compares
/// it. A flag dropped, mis-spelled, truncated, re-quoted, or moved after `-jar` fails it.
///
/// It does NOT itself prove that a JVM honours `-Duser.home`, nor that the JForex SDK builds its
/// working directory from that property — the stub MODELS both (see its module doc). Read the name
/// as *started with*, not as *the SDK obeyed*.
///
/// ⚠ **Those two halves ARE established, off-test and by measurement, so do not read the paragraph
/// above as an open question.** Taken on the CI box 2026-09-23 against the JRE this project actually
/// runs (`bin/jre/jdk-17.0.19+10-jre`) and the jar it actually ships:
///
/// | link | evidence |
/// |---|---|
/// | the SDK builds the folder path from `user.home` | `com/dukascopy/login/utils/NetworkUtil` — the ONE class of 12,329 bundled `com/dukascopy/**` that reads it, carrying `defaultJForexFolderPath`, `getDefaultJForexFolderPath` and `"Cannot create the JForex directory."` |
/// | `-Duser.home` really moves it in THIS JRE | `java -XshowSettings:properties -version` reports `user.home = /home/the operator` bare and the substituted path with the flag |
/// | the folder is created WITH its parents | `com/dukascopy/login/utils/FilePathManager` calls `mkdirs` (not `mkdir`), so a missing `<project>/settings/state/jforex` is created rather than refused |
/// | the daemon may write there | `deploy/vike-tradehub.service`'s existing `ReadWritePaths` already grants `<project>/settings/state`, under `ProtectHome=yes` — no grant was widened for this fix |
///
/// So the earlier draft's "one residual an SDK-staged start has to confirm" is CLOSED. What a real
/// start still adds is an end-to-end run against a live account, which is a different claim from
/// any link above and is what the `#[ignore]`d live smokes are for.
#[test]
fn the_sidecar_is_started_with_the_projects_jforex_home() {
    let dir =
        vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-jforex-home")
            .expect("scratch dir");
    // The project shape the production resolver produces: `<project>/settings/state/jforex`, with
    // the jar in the SIBLING tree so a home accidentally derived from the tool directory would
    // land somewhere this assertion does not look.
    let home = dir.path().join("settings").join("state").join("jforex");
    let jar = dir.path().join("bin").join("jforex").join("jforex-bridge.jar");
    std::fs::create_dir_all(jar.parent().expect("jar dir")).expect("bin tree");
    // `spawn`'s live gate is `is_file`, not a class-file read — an empty file is a jar as far as
    // this path is concerned, and the program we point `java` at is the stub, not a JVM.
    std::fs::write(&jar, b"").expect("plant the jar");

    let tools = vike_dukascopy::DukascopyTools {
        java: BRIDGE.to_string(),
        bridge_jar: jar,
        jforex_home: Some(home.clone()),
    };

    let (events, _rx) = event_channel(64);
    // Reaching `ready` at all means the stub parsed the JVM command line: it takes its MODE from
    // the application section, so a `-Duser.home=` it mistook for a mode would have selected no
    // known mode either way — the report below is what actually carries the proof.
    let mut client =
        ExecutionClientDukascopy::spawn(config(), &tools, events).expect("the stub reached ready");

    let report = home.join(JFOREX_FOLDER).join(USER_HOME_REPORT);
    let got = std::fs::read_to_string(&report).unwrap_or_else(|e| {
        panic!(
            "the sidecar was started without a usable -Duser.home=: nothing wrote {} ({e}). Its \
             working directory would land in $HOME/JForex, which ProtectHome=yes makes \
             inaccessible to the daemon.",
            report.display()
        )
    });
    assert_eq!(
        got,
        home.display().to_string(),
        "the child received a DIFFERENT home from the one that was resolved"
    );

    client.detach();
}

// ---------------------------------------------------------------------------------------------
// Order modify: the Rust half of `IOrder.setOpenPrice` / `setRequestedAmount`
// ---------------------------------------------------------------------------------------------
//
// The fake answers the `modify` command the way the Java sidecar maps JForex's ORDER_CHANGED_OK /
// ORDER_CHANGED_REJECTED. What these prove is the Rust half: the command reaches the sidecar with the
// terms, the sidecar's answer comes back through the reader, and every refusal this side can make
// without asking is an explicit `OrderModifyRejected`. The JForex half (does `setOpenPrice` really
// move a resting EUR/USD limit on the demo account) is a live proof, not this file's.

fn resting_limit(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_type: vike_model::OrderType::Limit,
        price: Some(1.1),
        ..order(order_client_id)
    }
}

/// A reduce-only LIMIT is the native take-profit of a jar that announces `take-profit`; a jar from before it (the
/// fake's `old-jar` mode announces no feature at all) would place it as a plain pending order, which OPENS an
/// opposite position when hit, so the client refuses it by name and never sends it. It is a bracket's take-profit
/// leg, which the core's preflight lets through (the row lists `limit` among the reduce-only kinds), so this is the
/// refusal of a skewed install. The controls: the same limit without the flag reaches the sidecar, and so does the
/// reduce-only limit itself on a jar that announces the take-profit
/// (`a_reduce_only_limit_reaches_a_jar_that_announces_the_take_profit`), so the refusal is this one shape on this one
/// jar and not a client that refuses everything.
///
/// ⚠ Mutation proof: delete the refusal at the top of `ExecutionClientDukascopy::submit` and the first half goes
/// red on the `OrderSubmitted` it then emits.
#[test]
fn a_reduce_only_limit_is_refused_by_name_and_never_sent_to_a_jar_that_predates_the_take_profit() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["old-jar".into()],
        &config(),
        events,
    )
    .expect("ready");

    client.submit(&OrderRequest { reduce_only: true, ..resting_limit("tp") }, &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("tp"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalDukascopyOrder::TakeProfitOldJar.checked_error(),
                "a reduce-only LIMIT, NOT sent: {r:?}"
            );
        }
        other => panic!("a reduce-only limit must be a terminal OrderRejected, got {other:?}"),
    }

    client.submit(&resting_limit("plain"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => {
            assert_eq!(e.order_client_id, key("plain"), "nothing of `tp` was sent")
        }
        other => panic!("a plain limit must still reach the sidecar, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderAccepted(e) => assert_eq!(e.order_client_id, key("plain")),
        other => panic!("expected the sidecar's OrderAccepted, got {other:?}"),
    }
    client.detach();
}

/// The same reduce-only LIMIT reaches a jar whose `ready` announces `take-profit` (the fake's default mode): the
/// client sends it, the jar answers, and nothing of the by-name refusal is said.
#[test]
fn a_reduce_only_limit_reaches_a_jar_that_announces_the_take_profit() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready");
    client.submit(&OrderRequest { reduce_only: true, ..resting_limit("tp") }, &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("tp")),
        other => panic!("a take-profit must reach a jar that announces it, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderAccepted(e) => assert_eq!(e.order_client_id, key("tp")),
        other => panic!("expected the jar's OrderAccepted, got {other:?}"),
    }
    client.detach();
}

/// A buy stop-limit of 1000 EURUSD, triggered at 1.5 with its limit two pips worse.
fn stop_limit(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_type: vike_model::OrderType::StopLimit,
        trigger_price: Some(1.5),
        price: Some(1.5002),
        ..order(order_client_id)
    }
}

/// A buy market-if-touched of 1000 EURUSD at 0.9 (a `take_profit` with no limit).
fn if_touched(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_type: vike_model::OrderType::TakeProfit,
        trigger_price: Some(0.9),
        ..order(order_client_id)
    }
}

/// **A stop-limit and an if-touched order are the venue's own conditional entries only on a jar that announces
/// `trigger-entry`**; a jar from before it (the fake's `no-trigger-entry` mode, and `old-jar`, which announces nothing)
/// answers them "unsupported order_type", so the client refuses both by name, terminally, and sends neither. The
/// control: a plain limit on the same jar still reaches it (the refusal is these two kinds, not every order).
///
/// ⚠ Mutation proof: delete the `FEATURE_TRIGGER_ENTRY` refusal in `ExecutionClientDukascopy::submit` and the first
/// assertion goes red on the `OrderSubmitted` it then emits.
#[test]
fn a_stop_limit_and_an_if_touched_order_are_refused_by_name_on_a_jar_that_predates_them() {
    for mode in ["no-trigger-entry", "old-jar"] {
        let (events, mut rx) = event_channel(64);
        let mut client =
            ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[mode.into()], &config(), events)
                .expect("ready");
        for (request, word) in
            [(stop_limit("sl"), "stop_limit"), (if_touched("mit"), "take_profit")]
        {
            client.submit(&request, &table()).unwrap();
            match recv_event(&mut rx) {
                Event::OrderRejected(r) => {
                    assert_eq!(r.order_client_id, request.order_client_id, "{mode}");
                    let why = RefusalDukascopyOrder::TriggerEntryOldJar {
                        kind: request.order_type.clone(),
                    };
                    assert_eq!(
                        r.error.map(vike_errors::NestedError::written),
                        why.checked_error(),
                        "{mode}: a {word} on a jar without `trigger-entry`, NOT sent: {r:?}"
                    );
                }
                other => panic!("{mode}: a {word} must be a terminal OrderRejected, got {other:?}"),
            }
        }
        client.submit(&resting_limit("plain"), &table()).unwrap();
        match recv_event(&mut rx) {
            Event::OrderSubmitted(e) => {
                assert_eq!(e.order_client_id, key("plain"), "{mode}: nothing of the two was sent")
            }
            other => panic!("{mode}: a plain limit must still reach the sidecar, got {other:?}"),
        }
        client.detach();
    }
}

/// The same two orders reach a jar whose `ready` announces `trigger-entry` (the fake's default mode): the client sends
/// each and the jar answers it, with nothing of the by-name refusal said.
#[test]
fn a_stop_limit_and_an_if_touched_order_reach_a_jar_that_announces_them() {
    for request in [stop_limit("sl"), if_touched("mit")] {
        let (events, mut rx) = event_channel(64);
        let mut client =
            ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
                .expect("ready");
        client.submit(&request, &table()).unwrap();
        match recv_event(&mut rx) {
            Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, request.order_client_id),
            other => panic!(
                "a {:?} must reach a jar that announces it, got {other:?}",
                request.order_type
            ),
        }
        match recv_event(&mut rx) {
            Event::OrderAccepted(e) => assert_eq!(e.order_client_id, request.order_client_id),
            other => panic!("expected the jar's OrderAccepted, got {other:?}"),
        }
        client.detach();
    }
}

/// **Neither is ever sent reduce-only, even to a jar that announces them**: the venue holds both as ENTRY orders, which
/// would OPEN a position when hit. Refused by name before anything is sent, so the capability row can leave both out of
/// `reduce_only_kinds` and `the_row_lists_exactly_the_reduce_only_kinds_the_client_sends` holds once it lists them.
#[test]
fn a_reduce_only_stop_limit_or_if_touched_order_is_refused_by_name_and_never_sent() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready");
    for request in [stop_limit("sl"), if_touched("mit")] {
        client.submit(&OrderRequest { reduce_only: true, ..request.clone() }, &table()).unwrap();
        match recv_event(&mut rx) {
            Event::OrderRejected(r) => {
                assert_eq!(r.order_client_id, request.order_client_id);
                let why = RefusalDukascopyOrder::TriggerEntryReduceOnly {
                    kind: request.order_type.clone(),
                };
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    why.checked_error(),
                    "a reduce-only ENTRY order, NOT sent: {r:?}"
                );
            }
            other => {
                panic!("a reduce-only {:?} must be refused, got {other:?}", request.order_type)
            }
        }
    }
    client.detach();
}

/// **A trigger modify reaches the sidecar with the limit to KEEP beside the new trigger** (the SDK states no slippage
/// back, so the sidecar recomputes it from the two): the order's own limit when the modify names none, the modify's when
/// it does; a market-if-touched order's moves its trigger alone. The fake echoes the command as `OrderModified`, so the
/// event shows what was sent.
#[test]
fn a_trigger_modify_reaches_the_sidecar_with_the_limit_to_keep() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready");
    for (request, new_price, trigger, kept) in [
        (stop_limit("sl"), None, 1.4995, Some(1.5002)),
        (stop_limit("sl2"), Some(1.501), 1.5, Some(1.501)),
        (if_touched("mit"), None, 0.91, None),
    ] {
        assert_eq!(client.modify_trigger(&request, &table(), None, new_price, trigger), Ok(()));
        match recv_event(&mut rx) {
            Event::OrderModified(m) => {
                assert_eq!(m.order_client_id, request.order_client_id);
                assert_eq!(m.new_trigger_price, Some(trigger));
                assert_eq!(
                    m.new_price, kept,
                    "the limit to keep, for {:?}",
                    request.order_client_id
                );
                assert_eq!(m.new_qty, None);
            }
            other => panic!("expected the sidecar's OrderModified, got {other:?}"),
        }
    }
    client.detach();
}

/// What this side knows it cannot send is refused TYPED, as the non-terminal `OrderModifyRejected` under
/// `order.venue_capability` with its `error` (the words the gatewayhub's dispatch gave it before, `dukascopy: ...`), and
/// nothing reaches the sidecar: a limit added to a market-if-touched order, a stop-limit whose limit is unknown, a kind
/// with no conditional entry, and any trigger modify on a jar that does not announce `trigger-entry`. The control after
/// each: a plain modify still reaches the sidecar and is the next event.
#[test]
fn a_trigger_modify_this_side_cannot_send_is_refused_typed_and_sends_nothing() {
    let unknown_limit = OrderRequest { price: None, ..stop_limit("sl") };
    for (mode, request, new_price, why) in [
        ("", if_touched("mit"), Some(0.9101), RefusalDukascopyOrder::TriggerModifyMitHasNoLimit),
        ("", unknown_limit, None, RefusalDukascopyOrder::TriggerModifyLimitUnknown),
        ("", resting_limit("plain"), None, RefusalDukascopyOrder::TriggerModifyNoEntry),
        ("no-trigger-entry", stop_limit("sl"), None, RefusalDukascopyOrder::TriggerModifyOldJar),
    ] {
        let (events, mut rx) = event_channel(64);
        let args: Vec<String> = if mode.is_empty() { vec![] } else { vec![mode.into()] };
        let mut client =
            ExecutionClientDukascopy::spawn_with_program(BRIDGE, &args, &config(), events)
                .expect("ready");
        let id = request.order_client_id;
        assert_eq!(client.modify_trigger(&request, &table(), None, new_price, 0.95), Ok(()));
        match recv_event(&mut rx) {
            Event::OrderModifyRejected(r) => {
                assert_eq!(r.order_client_id, id, "{mode}");
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    why.checked_error(),
                    "{mode}: a venue-capability refusal of this side's says which, nothing was sent: {r:?}"
                );
            }
            other => panic!("{mode}/{id:?}: expected the refusal, got {other:?}"),
        }
        client.modify(&resting_limit("ctl"), &table(), None, Some(1.2)).unwrap();
        match recv_event(&mut rx) {
            Event::OrderModified(m) => {
                assert_eq!(m.order_client_id, key("ctl"), "nothing of the refused modify was sent")
            }
            other => panic!("expected the control's OrderModified, got {other:?}"),
        }
        client.detach();
    }
}

/// **A reduce-only close the sidecar refuses because the VENUE holds nothing reaches the node TYPED.** The fake's
/// `reduce-flat` mode refuses a reduce-only submit the way `NettingPlan` does on a flat venue and stamps the
/// refusal `cause: nothing_to_reduce`; the real client must hand that event on with the cause intact (the core reads
/// it, never the words). The controls: a plain submit on the same flat venue is served and carries no cause, and a
/// refusal from a jar of the era before the cause (`reduce-flat-old-jar`) reads `None`, so an old jar types nothing
/// and the node holds nothing (the operator's way back is then the account cycle).
///
/// ⚠ Mutation proof: stop the fake (or `Proto.orderRejected`) from stamping the cause, or drop the `cause` field
/// from `OrderRejected`'s serde, and the first assertion goes red.
#[test]
fn a_reduce_only_refusal_on_a_flat_venue_reaches_the_node_typed() {
    use vike_model::events::RejectCause;

    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["reduce-flat".into()],
        &config(),
        events,
    )
    .expect("ready");

    client.submit(&OrderRequest { side: -1, ..reducing("flatten") }, &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("flatten")),
        other => panic!("expected the Rust-side OrderSubmitted first, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("flatten"));
            assert_eq!(
                r.cause,
                Some(RejectCause::NothingToReduce),
                "the refusal must carry the TYPED cause: {r:?}"
            );
            // the jar's relayed refusal (`jar_said`, `NettingPlan`'s): the error of its line's words, byte for byte
            const WORDS: &str = "reduce-only: no open long order to reduce (nothing is open, or what is open is \
                                 already being closed): a reduce-only order never opens a position; this order was \
                                 NOT sent";
            let said = RefusalBridgeCoreOrder::Said { words: WORDS.into() };
            assert_eq!(
                r,
                vike_model::events::OrderRejected {
                    error: said.checked_error().map(vike_errors::NestedError::new),
                    ..r.clone()
                },
                "nothing sent, in the jar's words"
            );
        }
        other => {
            panic!("a reduce-only close on a flat venue is a terminal OrderRejected, got {other:?}")
        }
    }

    // Control: a plain order on the same venue is served, and no event of it carries a cause.
    client.submit(&order("opening"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key("opening")),
        other => panic!("expected OrderSubmitted, got {other:?}"),
    }
    match recv_event(&mut rx) {
        Event::OrderAccepted(e) => assert_eq!(e.order_client_id, key("opening")),
        other => panic!("a plain order must still be served, got {other:?}"),
    }
    client.detach();

    // A jar from before the cause refuses in the same words with no cause: untyped, so nothing is held.
    let (events, mut rx) = event_channel(64);
    let mut old = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["reduce-flat-old-jar".into()],
        &config(),
        events,
    )
    .expect("ready");
    old.submit(&OrderRequest { side: -1, ..reducing("flatten") }, &table()).unwrap();
    let _submitted = recv_event(&mut rx);
    match recv_event(&mut rx) {
        Event::OrderRejected(r) => assert_eq!(r.cause, None, "an old jar types nothing"),
        other => panic!("expected the refusal, got {other:?}"),
    }
    old.detach();
}

/// **The capability row's `reduce_only_kinds` is this client's refusal, executed.** Every kind the row accepts is sent as
/// a reduce-only order through the real client (a jar of this release, the fake's default mode); its first event is the
/// `OrderRejected` of the by-name refusal exactly when the row does not list the kind (none today: the limit is the
/// native take-profit), and the Rust-side `OrderSubmitted` of an order that reached the sidecar otherwise (the market
/// close, the take-profit and the venue's stop-loss). The core's preflight judges a bracket's exits from this row, so the
/// two may not disagree.
#[test]
fn the_row_lists_exactly_the_reduce_only_kinds_the_client_sends() {
    let capabilities = vike_venues::capabilities_for(Venue::Dukascopy);
    for kind in capabilities.supported_order_kinds.iter() {
        let (events, mut rx) = event_channel(64);
        let mut client =
            ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
                .expect("ready");
        client
            .submit(
                &OrderRequest {
                    order_type: kind.clone(),
                    price: Some(1.1),
                    trigger_price: Some(1.09),
                    reduce_only: true,
                    ..order("ro")
                },
                &table(),
            )
            .unwrap();
        let refused = matches!(recv_event(&mut rx), Event::OrderRejected(_));
        assert_eq!(
            refused,
            !capabilities.reduce_only_kinds.contains(kind),
            "dukascopy/{kind}: the row and the client's refusal must agree"
        );
        client.detach();
    }
}

#[test]
fn a_modify_reaches_the_sidecar_and_its_order_modified_comes_back() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready");

    client.modify(&resting_limit("c1"), &table(), Some(2000.0), Some(1.2345)).unwrap();
    match recv_event(&mut rx) {
        Event::OrderModified(m) => {
            assert_eq!(m.order_client_id, key("c1"));
            assert_eq!(m.new_qty, Some(2000.0), "the new TOTAL quantity, in units");
            assert_eq!(m.new_price, Some(1.2345));
        }
        other => panic!("expected the sidecar's OrderModified, got {other:?}"),
    }

    // a price-only modify names no quantity
    client.modify(&resting_limit("c1"), &table(), None, Some(1.3)).unwrap();
    match recv_event(&mut rx) {
        Event::OrderModified(m) => {
            assert_eq!(m.new_qty, None);
            assert_eq!(m.new_price, Some(1.3));
        }
        other => panic!("expected OrderModified, got {other:?}"),
    }
    client.detach();
}

#[test]
fn a_modify_the_venue_refuses_is_an_order_modify_rejected_with_its_words() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["modify-reject".into()],
        &config(),
        events,
    )
    .expect("ready");

    client.modify(&resting_limit("c1"), &table(), None, Some(1.2)).unwrap();
    match recv_event(&mut rx) {
        Event::OrderModifyRejected(r) => {
            assert_eq!(r.order_client_id, key("c1"));
            // the jar's relayed refusal (`jar_said`, its `ORDER_CHANGED_REJECTED`): the error of its line's words
            let said = RefusalBridgeCoreOrder::Said { words: "scripted refusal".into() };
            assert_eq!(
                r,
                vike_model::events::OrderModifyRejected {
                    error: said.checked_error().map(vike_errors::NestedError::new),
                    ..r.clone()
                }
            );
        }
        other => panic!("expected OrderModifyRejected, got {other:?}"),
    }
    client.detach();
}

// ---------------------------------------------------------------------------------------------
// A cancel or a modify JForex answers neither way in time (S4b DK-3 / DK-4, decision 0303)
// ---------------------------------------------------------------------------------------------
//
// The jar says so with an `unsettled` line (the fake's `unsettled <file>` mode answers every cancel and modify with one,
// and the venue read from the file). The client answers it as an unknown outcome, never as a refusal, and reads the
// venue: what the read shows settles it. JForex's late answer is the Java's (`StopLossTest.java`,
// `TriggerEntryBridgeTest.java`).

/// The venue the `unsettled` mode lists: the resting limit `lim1` at `price`, or nothing.
fn unsettled_venue(price: Option<f64>) -> (vike_paths::scratch::ScratchDir, std::path::PathBuf) {
    let dir =
        vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-unsettled")
            .expect("scratch dir");
    let body = dir.path().join("venue.json");
    let orders = price.map_or_else(String::new, |price| {
        format!(
            r#"{{"order_id":"11","order_client_id":"lim1","symbol":"EURUSD","side":1,"state":"OPENED","command":"BUYLIMIT","amount":0.0,"requested":1000.0,"price":{price},"created":1}}"#
        )
    });
    std::fs::write(&body, format!(r#"{{"orders":[{orders}],"positions":[]}}"#))
        .expect("the venue file");
    (dir, body)
}

/// A client on the `unsettled` fake over `body`, holding the resting limit `lim1` (submitted and accepted).
fn holding_a_resting_limit(
    body: &std::path::Path,
) -> (ExecutionClientDukascopy, tokio::sync::mpsc::Receiver<Ingest>) {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["unsettled".into(), body.display().to_string()],
        &config(),
        events,
    )
    .expect("ready");
    client.submit(&resting_limit("lim1"), &table()).unwrap();
    assert!(matches!(recv_event(&mut rx), Event::OrderSubmitted(_)));
    assert!(matches!(recv_event(&mut rx), Event::OrderAccepted(_)));
    (client, rx)
}

/// The words an unsettled answer carries: the fake's `unsettled` line, as `answer_unsettled` prefixes it.
const UNSETTLED_WORDS: &str = "dukascopy: no answer from Dukascopy within 2s (scripted)";

/// Nothing more reaches the node within a short look: the read that followed settled nothing.
fn nothing_more(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) {
    std::thread::sleep(Duration::from_millis(500));
    assert!(try_recv_event(rx).is_none(), "the venue read must settle nothing here");
}

/// **A modify JForex answers neither way within the sidecar's bound is OUTCOME UNKNOWN, never a refusal** (S4b DK-4):
/// the shared answer of an unknown outcome (`order.outcome_unknown`), then the venue read settles it as `OrderModified`
/// when the order rests at the asked price, and says nothing more while it rests at the old one.
#[test]
fn a_modify_jforex_leaves_unanswered_is_outcome_unknown_and_a_read_of_the_asked_price_settles_it() {
    let unknown = RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: UNSETTLED_WORDS.into() }
        .checked_error();
    for (venue_price, took) in [(1.2, true), (1.1, false)] {
        let (_dir, body) = unsettled_venue(Some(venue_price));
        let (mut client, mut rx) = holding_a_resting_limit(&body);
        client.modify(&resting_limit("lim1"), &table(), None, Some(1.2)).unwrap();
        match recv_event(&mut rx) {
            Event::OrderModifyRejected(r) => {
                assert_eq!(r.order_client_id, key("lim1"));
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    unknown,
                    "an unknown outcome, not a refusal: {r:?}"
                );
            }
            other => panic!("expected the unknown-outcome answer, got {other:?}"),
        }
        if took {
            match recv_event(&mut rx) {
                Event::OrderModified(m) => {
                    assert_eq!(m.order_client_id, key("lim1"));
                    assert_eq!(m.new_price, Some(1.2));
                    assert_eq!(m.new_qty, None, "no size was asked");
                    assert_eq!(m.venue_order_id.as_ref().map(|v| v.as_str()), Some("11"));
                }
                other => panic!("expected the read's OrderModified, got {other:?}"),
            }
        } else {
            nothing_more(&mut rx);
        }
        client.detach();
    }
}

/// **A cancel JForex answers neither way within the sidecar's bound is OUTCOME UNKNOWN, never a refusal** (S4b DK-3):
/// the shared answer of an unknown outcome, then the venue read ends the order `OrderCanceled` when it no longer lists
/// it, and says nothing more while it still rests.
#[test]
fn a_cancel_jforex_leaves_unanswered_is_outcome_unknown_and_a_read_that_lists_it_no_more_ends_it() {
    let unknown = RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: UNSETTLED_WORDS.into() }
        .checked_error();
    for (listed, took) in [(None, true), (Some(1.1), false)] {
        let (_dir, body) = unsettled_venue(listed);
        let (mut client, mut rx) = holding_a_resting_limit(&body);
        client.cancel(key("lim1"), &table(), OrderCancelIntent::Unspecified).unwrap();
        match recv_event(&mut rx) {
            Event::OrderCancelRejected(r) => {
                assert_eq!(r.order_client_id, key("lim1"));
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    unknown,
                    "an unknown outcome, not a refusal: {r:?}"
                );
            }
            other => panic!("expected the unknown-outcome answer, got {other:?}"),
        }
        if took {
            match recv_event(&mut rx) {
                Event::OrderCanceled(c) => assert_eq!(c.order_client_id, key("lim1")),
                other => panic!("expected the read's OrderCanceled, got {other:?}"),
            }
        } else {
            nothing_more(&mut rx);
        }
        client.detach();
    }
}

/// A halt blocks a modify, and says so. The control: with the sentinel gone the same modify goes through, so
/// the refusal is the sentinel's and not a client that refuses everything.
#[test]
fn a_modify_is_refused_under_an_engaged_sentinel_and_says_so() {
    let (_dir, sentinel) = halt_sentinel("modify");
    std::fs::write(&sentinel, b"").expect("engage the sentinel");
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready")
        .with_halt_path(sentinel.clone());

    client.modify(&resting_limit("c1"), &table(), Some(5000.0), None).unwrap();
    match recv_event(&mut rx) {
        Event::OrderModifyRejected(r) => {
            assert_eq!(r.order_client_id, key("c1"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                vike_model::RefusalOrderDenial::HaltFile.checked_error(),
                "the HALT file's own refusal: {r:?}"
            );
            // every byte of the advisory; its stamp is the moment it was made
            assert!(r.timestamp > 0, "stamped when made: {r:?}");
            assert_eq!(
                r,
                vike_model::events::OrderModifyRejected {
                    order_client_id: key("c1"),
                    timestamp: r.timestamp,
                    denial: None,
                    error: Some(vike_errors::NestedError::new(
                        vike_model::RefusalOrderDenial::HaltFile.error_code()
                    )),
                }
            );
        }
        other => panic!("a halted modify must be refused with the shared wording, got {other:?}"),
    }

    std::fs::remove_file(&sentinel).expect("disengage");
    client.modify(&resting_limit("c1"), &table(), Some(5000.0), None).unwrap();
    match recv_event(&mut rx) {
        Event::OrderModified(m) => assert_eq!(m.new_qty, Some(5000.0)),
        other => panic!(
            "with the sentinel gone the SAME modify must reach the sidecar (otherwise the halted \
             half proves nothing), got {other:?}"
        ),
    }
    client.detach();
}

#[test]
fn a_modify_naming_nothing_to_change_is_refused() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(BRIDGE, &[], &config(), events)
        .expect("ready");
    client.modify(&resting_limit("c1"), &table(), None, None).unwrap();
    match recv_event(&mut rx) {
        Event::OrderModifyRejected(r) => {
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalDukascopyOrder::ModifyEmpty.checked_error(),
                "names neither, NOT sent: {r:?}"
            );
        }
        other => panic!("expected OrderModifyRejected, got {other:?}"),
    }
    client.detach();
}

/// A dead sidecar refuses the modify in words (non-terminal) instead of dropping it.
#[test]
fn a_modify_to_a_dead_sidecar_is_refused_not_dropped() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["ready-die".into()],
        &config(),
        events,
    )
    .expect("ready-die mode still handshakes ready");

    // One write can still slip into the pipe buffer before the child's exit is seen, so retry a little.
    let mut refused = false;
    'outer: for _ in 0..10 {
        client.modify(&resting_limit("c1"), &table(), None, Some(1.2)).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        while let Some(event) = try_recv_event(&mut rx) {
            if let Event::OrderModifyRejected(r) = event {
                // "bridge unavailable", NOT sent: known down (its words are the down state's), or the write failed
                let unavailable = [
                    RefusalDukascopyOrder::DownModify { words: String::new() }.error_code().id,
                    RefusalDukascopyOrder::WriteFailedModify.error_code().id,
                ];
                assert!(
                    r.error
                        .map(vike_errors::NestedError::written)
                        .as_ref()
                        .is_some_and(|code| unavailable.contains(&code.id)),
                    "{r:?}"
                );
                refused = true;
                break 'outer;
            }
        }
    }
    assert!(refused, "a dead sidecar never produced an OrderModifyRejected");
}

/// A sidecar jar built BEFORE the modify command announces no features in its READY line. Writing a `modify` to
/// it would be a command nobody answers (the old Java logs "unknown cmd skipped"), so the engine would wait for an
/// event that never comes: the client refuses it in words instead, naming the remedy.
#[test]
fn a_modify_for_a_jar_that_predates_the_modify_command_is_refused_in_words() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["old-jar".into()],
        &config(),
        events,
    )
    .expect("ready");
    client.modify(&resting_limit("c1"), &table(), None, Some(1.2)).unwrap();
    match recv_event(&mut rx) {
        Event::OrderModifyRejected(r) => {
            assert_eq!(r.order_client_id, key("c1"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalDukascopyOrder::ModifyOldJar.checked_error(),
                "a venue-capability refusal: the jar predates the modify command: {r:?}"
            );
        }
        other => panic!("expected OrderModifyRejected, got {other:?}"),
    }
    client.detach();
}

// ---- the stall cure: a sidecar that sends no ready is killed and started again ----------------

/// A per-attempt wait short enough to script a hung login in seconds, and long enough for a child that answers to say
/// `ready` inside it on a loaded box (at 400 ms a slow start was cut and started again).
const SHORT_WAIT: Duration = Duration::from_secs(2);

/// A hung first login is cut at the per-attempt wait, its process is REAPED before the next one
/// starts (so the login never has two JForex sessions), and the second start's `ready` is the client.
#[test]
fn a_hung_first_start_is_killed_and_the_respawn_becomes_the_client() {
    let dir = vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-hang")
        .expect("scratch dir");
    let log = dir.path().join("launches.txt");
    let (events, _rx) = event_channel(16);
    let began = std::time::Instant::now();
    let mut client = ExecutionClientDukascopy::spawn_with_attempts(
        BRIDGE,
        &["hang-once".into(), log.display().to_string()],
        &config(),
        events,
        SHORT_WAIT,
        3,
    )
    .expect("the respawn reached ready");
    let took = began.elapsed();
    assert!(took >= SHORT_WAIT, "the first start was not waited on: {took:?}");
    assert!(took < Duration::from_secs(20), "the respawn was not prompt: {took:?}");
    let pids = launches(&log);
    assert_eq!(pids.len(), 2, "one hung start, one respawn: {pids:?}");
    // `Child::wait` returned for the hung one: on Linux its /proc entry is gone, not a zombie.
    #[cfg(target_os = "linux")]
    assert!(!std::path::Path::new(&format!("/proc/{}", pids[0])).exists(), "hung sidecar left");
    client.detach();
}

/// A start whose first sidecar answers does NOT respawn anything: the launch log (pre-seeded so
/// `hang-once` sees a LATER launch and answers) still holds exactly the two lines afterwards.
#[test]
fn a_start_that_reaches_ready_is_never_respawned() {
    let dir = vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-once")
        .expect("scratch dir");
    let log = dir.path().join("launches.txt");
    std::fs::write(&log, "1\n").expect("seed");
    let (events, _rx) = event_channel(16);
    let mut client = ExecutionClientDukascopy::spawn_with_attempts(
        BRIDGE,
        &["hang-once".into(), log.display().to_string()],
        &config(),
        events,
        SHORT_WAIT,
        3,
    )
    .expect("ready");
    std::thread::sleep(SHORT_WAIT * 3);
    assert_eq!(launches(&log).len(), 2, "a ready start was started again");
    client.detach();
}

/// Every start hangs: exactly `max_attempts` sidecars are launched, each is gone when the call
/// returns, the call returns `Unavailable` (the existing give-up) of kind `Timeout` (a later start
/// can pass, so the tradehub starts it again), and the total stays bounded.
#[test]
fn a_login_that_always_hangs_gives_up_after_the_attempts_and_leaves_no_sidecar() {
    let dir = vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-all")
        .expect("scratch dir");
    let log = dir.path().join("launches.txt");
    let (events, _rx) = event_channel(16);
    let began = std::time::Instant::now();
    let err = ExecutionClientDukascopy::spawn_with_attempts(
        BRIDGE,
        &["hang-always".into(), log.display().to_string()],
        &config(),
        events,
        SHORT_WAIT,
        3,
    )
    .err();
    let took = began.elapsed();
    assert_eq!(err, Some(vike_dukascopy::DukascopyError::Unavailable(ErrorKind::Timeout)));
    assert!(took >= SHORT_WAIT * 3, "gave up before the third wait: {took:?}");
    assert!(took < Duration::from_secs(30), "the total is not bounded: {took:?}");
    let pids = launches(&log);
    assert_eq!(pids.len(), 3, "{pids:?}");
    #[cfg(target_os = "linux")]
    for pid in pids {
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "sidecar {pid} left");
    }
}

/// **A key no table of this account gave is never sent, and its caller answers it** (plan D's N5″-4: no order vanishes,
/// none leaves with an empty id): every door refuses it with `ORDER_KEY_NOT_IN_TABLE` and writes the sidecar
/// nothing and the lane nothing, the refusal the gatewayhub turns into the submit's terminal `OrderRejected` and the
/// cancel's or the modify's not-sent advisory (`crates/vike-gatewayhub/src/trade/dispatch.rs`'s `key_refused`). A key of
/// the account's own table (`DukascopyConfig::order_sessions`) is sent as the bytes a key of another table holding the
/// same text is, and every answer names the order by its own key.
#[test]
fn a_foreign_key_is_never_sent_and_an_own_key_comes_back_with_every_answer() {
    use std::sync::Arc;
    use vike_bridge_core::execution_drive::drain_ready;
    use vike_dukascopy::DukascopyConfig;
    use vike_execution::ORDER_KEY_NOT_IN_TABLE;
    use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix};
    use vike_order_sessions::OrderSessions;

    let dir = vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-keys")
        .expect("scratch dir");
    let log = dir.path().join("launches.txt");
    let wire = || std::fs::read_to_string(format!("{}.wire", log.display())).unwrap_or_default();
    // The account's table is the test's, so `order` keys its orders in it.
    let table = vike_order_sessions::test_support::table();
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["stop-die-once".into(), log.display().to_string()],
        &DukascopyConfig { order_sessions: Some(Arc::clone(&table)), ..config() },
        events,
    )
    .expect("ready");

    // A foreign id's number far past any this table numbered, and a key of another table: each renders nothing here.
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix");
    let elsewhere = Arc::new(OrderSessions::new());
    let stop_limit = OrderRequest {
        order_type: vike_model::OrderType::StopLimit,
        price: Some(1.12),
        trigger_price: Some(1.115),
        ..order("t1")
    };
    let refused = Err(ORDER_KEY_NOT_IN_TABLE);
    for (key, sessions) in [(stranger, &table), (table.parse("c9"), &elsewhere)] {
        let c9 = OrderRequest { order_client_id: key, ..order("c9") };
        assert_eq!(client.submit(&c9, sessions), refused);
        let intent = OrderCancelIntent::Unspecified;
        assert_eq!(client.cancel(key, sessions, intent), refused);
        assert_eq!(client.modify(&c9, sessions, Some(2000.0), None), refused);
        let resting = OrderRequest { order_client_id: key, ..stop_limit.clone() };
        let trigger = client.modify_trigger(&resting, sessions, None, None, 1.118);
        assert_eq!(trigger, refused);
    }
    assert!(drain_ready(|| rx.try_recv().ok()).is_empty(), "nothing on the lane");

    let mut answers = |n: usize| {
        let mut heard = Vec::new();
        crate::support::wait_until("the order's answers", || {
            heard.extend(drain_ready(|| rx.try_recv().ok()));
            heard.len() >= n
        });
        heard
    };
    // An own key: every answer names the order by it (submitted, accepted, the bare fill, the wrap).
    let key = table.parse("c1");
    client.submit(&order("c1"), &table).expect("sent");
    let keyed = answers(4);
    assert_eq!(keyed.len(), 4, "{keyed:?}");
    for event in &keyed {
        assert_eq!(event.order_client_id(), Some(&key), "{event:?}");
    }
    assert!(matches!(keyed.last(), Some(Event::OrderFilled(_))), "{keyed:?}");
    // A key of another table holding the text is read as the account's own and sends the same bytes: the sidecar read
    // nothing but the two submits.
    let other = elsewhere.parse("c2");
    client
        .submit(&OrderRequest { order_client_id: other, ..order("c2") }, &elsewhere)
        .expect("sent");
    assert_eq!(answers(4).len(), 4);
    let wrote = wire();
    let lines: Vec<&str> = wrote.lines().collect();
    assert_eq!(lines.len(), 2, "{wrote}");
    assert!(
        lines[0].starts_with(r#"{"command":"submit","order":{"order_client_id":"c1""#),
        "{wrote}"
    );
    assert_eq!(lines[0], lines[1].replace(r#""c2""#, r#""c1""#), "{wrote}");
    client.detach();
}

/// **An order signs on the grid the gatewayhub LENT it, and a client lent none refuses it** (decision 0337 item 4: the
/// grid's one source is the datahub, and this bridge keeps none of its own): on a lent 0.00001 tick and 1000 lot a
/// buy limit at 1.083337 for 1500 is written to the sidecar at 1.08333 for 2000 (a buy's limit goes down a tick, never
/// up), and its modify to 1.083337 goes out at 1.08333 too. A client lent no grid refuses the order `GridNoLender`, terminally, and writes the sidecar nothing.
#[test]
fn an_order_signs_on_its_lent_grid_and_with_none_is_refused() {
    use vike_bridge_core::grid_cell::lender_of;
    use vike_dukascopy::DukascopyConfig;
    use vike_model::SymbolProperties;

    let dir = vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-duka-grid")
        .expect("scratch dir");
    let log = dir.path().join("launches.txt");
    let wire = || std::fs::read_to_string(format!("{}.wire", log.display())).unwrap_or_default();
    let lent = SymbolProperties { tick_size: 0.00001, step_size: 1000.0, ..Default::default() };
    let start = |grids| {
        let (events, rx) = event_channel(64);
        let client = ExecutionClientDukascopy::spawn_with_program(
            BRIDGE,
            &["stop-die-once".into(), log.display().to_string()],
            &DukascopyConfig { grids, ..config() },
            events,
        )
        .expect("ready");
        (client, rx)
    };
    let limit = OrderRequest {
        order_type: vike_model::OrderType::Limit,
        price: Some(1.083_337),
        qty: 1500.0,
        ..order("g1")
    };

    let (mut client, _rx) = start(Some(lender_of(lent)));
    client.submit(&limit, &table()).expect("sent");
    client.modify(&limit, &table(), None, Some(1.083_337)).expect("sent");
    crate::support::wait_until("the submit and the modify", || wire().lines().count() >= 2);
    let wrote = wire();
    let lines: Vec<&str> = wrote.lines().collect();
    assert!(lines[0].contains(r#""qty":2000.0,"order_type":"limit","price":1.08333,"#), "{wrote}");
    assert!(lines[1].contains(r#""new_price":1.08333,"#), "{wrote}");
    client.detach();
    let before = wire().lines().count();

    let (mut unlent, mut rx) = start(None);
    unlent.submit(&limit, &table()).expect("answered");
    match recv_event(&mut rx) {
        Event::OrderRejected(e) => {
            assert_eq!(e.order_client_id, key("g1"));
            let why = RefusalBridgeCoreOrder::GridNoLender { symbol: "EURUSD".into() };
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                RefusalDukascopyOrder::Grid { why }.checked_error(),
            );
        }
        other => panic!("expected the terminal OrderRejected, got {other:?}"),
    }
    let after = wire();
    let sent = after.lines().skip(before).any(|line| line.contains(r#""g1""#));
    assert!(!sent, "the unlent client wrote the sidecar nothing of the order: {after}");
    unlent.detach();
}
