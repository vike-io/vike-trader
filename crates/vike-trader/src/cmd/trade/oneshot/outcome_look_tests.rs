//! The look at the node's recent events after an acknowledged write, played against a scripted node.
use std::collections::HashMap;

use vike_errors::ErrorCode;
use vike_model::{OrderClientId, RefusalOrderGroup, Venue};
use vike_tradehub_client::wire::OrderViewWire;

use super::*;

fn cancel_of(order_client_id: &str) -> Target {
    Target::of(&CommandWire::Cancel(order_client_id.to_string())).expect("a cancel is looked at")
}

/// A typed twin of a recent-events line: `kind` naming `order_client_id`, no error; [`node`] numbers it.
fn ev(kind: EventKind, order_client_id: &str) -> RecentNoteWire {
    RecentNoteWire {
        sequence: 0,
        kind: Some(kind.into()),
        order_client_id: Some(vike_order_sessions::test_support::key(order_client_id)),
        ..RecentNoteWire::default()
    }
}

/// [`ev`] carrying `error`.
fn refused_by(kind: EventKind, order_client_id: &str, error: ErrorCode) -> RecentNoteWire {
    RecentNoteWire { error: Some(error.into()), ..ev(kind, order_client_id) }
}

/// The catalog id `word` with no params, as it travels.
fn code(word: &str) -> ErrorCode {
    let entry = vike_errors_table::entry_of_word(word).expect("a catalog id this build knows");
    ErrorCode::new(entry.id, &[]).expect("no params")
}

/// What the core's refusal of a cancel of an id nothing knows reads as (`order.cancel_not_held.unknown`).
const UNKNOWN_CANCEL: &str = "not in this node's order registry (never placed here, or a mistyped id), so nothing was sent to the venue";

/// A node of this build: `_ring` the lines its core keeps (they never cross the wire since protocol 6, so the look
/// reads none of them), `twins` the typed twins of its lines, numbered from 1 in order, `notes` its notes on linked
/// groups.
fn node(_ring: &[&str], twins: &[RecentNoteWire], notes: &[OrderGroupNote]) -> CoreSnapshotWire {
    let twins = twins.iter().zip(1..).map(|(t, sequence)| RecentNoteWire { sequence, ..t.clone() });
    CoreSnapshotWire {
        sequence: 1,
        group_notes: Some(notes.to_vec()),
        recent_notes: Some(twins.collect()),
        ..CoreSnapshotWire::empty()
    }
}

/// [`node`], as the frame the look reads.
fn frame(
    ring: &[&str],
    twins: &[RecentNoteWire],
    notes: &[OrderGroupNote],
) -> Arc<CoreSnapshotWire> {
    Arc::new(node(ring, twins, notes))
}

/// [`frame`] listing `orders` too.
fn with_rows(mut node: CoreSnapshotWire, orders: Vec<OrderViewWire>) -> Arc<CoreSnapshotWire> {
    node.orders = orders;
    Arc::new(node)
}

/// A refusal whose words are `why` (`order.submit.terms` is `{why}`), as it travels.
fn terms_refusal(why: &str) -> ErrorCode {
    let entry = vike_errors_table::entry_of_word("order.submit.terms").expect("a catalog id");
    ErrorCode::of(entry.id, [vike_errors::ParamValue::text(why)])
}

/// [`terms_refusal`] as a reader shows it, under its id.
fn terms_shown(why: &str) -> String {
    format!("error [order.submit.terms]: {why}")
}

/// The row of `order_client_id`, REJECTED with [`terms_refusal`] of `why` (the capability preflight's words, say):
/// the row carries the refusal its event's twin does not state.
fn rejected_row(order_client_id: &str, why: &str) -> OrderViewWire {
    let row =
        vike_tradehub_client::test_support::observe_frame::full_wire_snapshot().orders.remove(0);
    OrderViewWire {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        status: "REJECTED".into(),
        error: Some(terms_refusal(why).into()),
        ..row
    }
}

/// The core's note that a linked group was refused whole for `refusal`, naming `legs`.
fn refused(
    sequence: u64,
    group: OrderGroupKind,
    venue: Venue,
    legs: &[&str],
    refusal: RefusalOrderGroup,
) -> OrderGroupNote {
    OrderGroupNote {
        sequence,
        group,
        verdict: OrderGroupVerdict::RefusedWhole { refusal },
        venue,
        legs: legs.iter().map(|leg| OrderClientId::from(*leg)).collect(),
    }
}

/// A list the venue refuses whole, for `reason`.
fn list_refused(reason: &str) -> RefusalOrderGroup {
    RefusalOrderGroup::ListRefused { reason: reason.to_string() }
}

/// The core's note that it holds one leg of a linked group until the entry fills.
fn held(sequence: u64, group: OrderGroupKind, venue: Venue, leg: &str) -> OrderGroupNote {
    OrderGroupNote {
        sequence,
        group,
        verdict: OrderGroupVerdict::LegHeld,
        venue,
        legs: vec![OrderClientId::from(leg)],
    }
}

/// Play the node: `frames[i]` is the frame it pushes on the i-th read (the last one repeats). The wait ends the
/// instant a read answers; a node that never does costs the deadline (a quarter of a second, ample for the few reads
/// any case here needs).
fn play(
    target: &Target,
    frames: &[Arc<CoreSnapshotWire>],
) -> (Result<Option<Seen>, &'static str>, usize) {
    let mut reads = 0;
    let seen = wait_for_outcome(
        vike_errors::HubKey::LOCAL,
        || {
            reads += 1;
            frames[(reads - 1).min(frames.len() - 1)].clone()
        },
        target,
        Instant::now() + Duration::from_millis(250),
        Duration::from_millis(1),
    );
    (seen, reads)
}

/// [`play`] against a node of this build, whose answer is never "too old".
fn ask_frames(target: &Target, frames: &[Arc<CoreSnapshotWire>]) -> (Option<Seen>, usize) {
    let (seen, reads) = play(target, frames);
    (seen.expect("a node that publishes its notes and twins is read"), reads)
}

/// [`ask_frames`] where `answers[i]` is the twins the node holds on the i-th read, with no line and no group note.
fn ask(target: &Target, answers: &[&[RecentNoteWire]]) -> (Option<Seen>, usize) {
    let frames: Vec<_> = answers.iter().map(|twins| frame(&[], twins, &[])).collect();
    ask_frames(target, &frames)
}

/// **A node that REJECTS**, a moment after the Ack: the look keeps reading until the rejection's twin lands and
/// reports its kind and its error, put into words here; the line's words, with no twin, are never read.
#[test]
fn a_rejection_is_reported_with_its_reason() {
    let other = ev(EventKind::OrderAccepted, "other");
    let rejected =
        refused_by(EventKind::OrderCancelRejected, "c1", code("order.cancel_not_held.unknown"));
    let quiet = std::slice::from_ref(&other);
    let (seen, reads) = ask(&cancel_of("c1"), &[quiet, quiet, &[other.clone(), rejected]]);
    let seen = seen.expect("the rejection is found");
    assert_eq!(reads, 3, "it read again until the rejection landed");
    assert_eq!(seen.kind, "OrderCancelRejected");
    // the table's words under the error's own id (`vike_errors_table::shown_of`), as every screen says an error
    let said = format!("error [order.cancel_not_held.unknown]: {UNKNOWN_CANCEL}");
    assert_eq!(seen.reason.as_deref(), Some(said.as_str()));
    assert_eq!(seen.line, format!("OrderCancelRejected c1 ({said})"));
    let look = Look { event: Some(seen), unavailable: None, waited: Duration::from_millis(120) };
    assert_eq!(look.line(), format!("outcome: OrderCancelRejected ({said})"));

    let words = "OrderCancelRejected c1 (not in this node's order registry)";
    let unread = frame(&[words], &[other], &[]);
    assert!(ask_frames(&cancel_of("c1"), &[unread]).0.is_none(), "a line's words are not read");

    // An error this build's table does not know (a newer node's) is said raw, its number in brackets.
    let newer = ErrorCode::new(vike_errors::ErrorId(7), &[]).expect("no params");
    let (seen, _) =
        ask(&cancel_of("c1"), &[&[refused_by(EventKind::OrderCancelRejected, "c1", newer)]]);
    assert_eq!(seen.expect("answered").reason.as_deref(), Some("error [#0000000000000007]"));
}

/// **A node that ACCEPTS**: `OrderSubmitted` only says the order went to the venue, so it does not
/// end the wait; the answer is the venue's `OrderAccepted`, with no reason to print.
#[test]
fn an_acceptance_ends_the_wait_and_a_submitted_line_does_not() {
    let place = Target::of(&CommandWire::Submit(limit_buy("c2"))).expect("a submit");
    let submitted = ev(EventKind::OrderSubmitted, "c2");
    let accepted = ev(EventKind::OrderAccepted, "c2");
    let (seen, reads) =
        ask(&place, &[std::slice::from_ref(&submitted), &[submitted.clone(), accepted.clone()]]);
    let seen = seen.expect("the acceptance is found");
    assert_eq!((seen.kind.as_str(), reads), ("OrderAccepted", 2));
    assert_eq!(seen.reason, None);
    assert_eq!(seen.line, "OrderAccepted c2");
    let look = Look { event: Some(seen), unavailable: None, waited: Duration::ZERO };
    assert_eq!(look.line(), "outcome: OrderAccepted");

    // A market order the venue filled at once: the NEWEST twin about it is the answer.
    let filled = ev(EventKind::OrderFilled, "c2");
    let (seen, _) = ask(&place, &[&[submitted, accepted, filled]]);
    assert_eq!(seen.expect("filled").kind, "OrderFilled");
    // A denial carries its error, put into words here.
    let margin = vike_model::RefusalOrderDenial::InsufficientMargin.error_code();
    let (seen, _) = ask(&place, &[&[refused_by(EventKind::OrderDenied, "c2", margin)]]);
    let seen = seen.expect("denied");
    assert_eq!(
        (seen.kind.as_str(), seen.reason.as_deref()),
        ("OrderDenied", Some("error [order.risk.insufficient_margin]: insufficient-margin"))
    );
}

/// **A submit the core refuses for an id in use is answered by that refusal, never by the earlier
/// order's twins** (defect D5): the frame the send found (`Target::take_baseline`) still holds `OrderFilled c2`
/// of the first order under the id; only the new typed note refusing the reuse answers. The
/// capability preflight's `order c2 REFUSED: <reason>` note does not displace its `OrderRejected c2`, whose words
/// (no error stated on the twin) are the order row's error.
#[test]
fn a_submit_refused_for_its_id_in_use_is_answered_by_the_refusal_not_the_old_fill() {
    let mut place = Target::of(&CommandWire::Submit(limit_buy("c2"))).expect("a submit");
    let old = [
        ev(EventKind::OrderSubmitted, "c2"),
        ev(EventKind::OrderAccepted, "c2"),
        ev(EventKind::OrderFilled, "c2"),
    ];
    let before = frame(&[], &old, &[]);
    place.take_baseline(&before);
    assert!(ask_frames(&place, &[before]).0.is_none(), "the first order's fill is not this answer");
    let reused = vike_model::RefusalOrderClientId::UsedByEndedOrder {
        order: OrderClientId::from("c2"),
        status: "FILLED",
    };
    let refused = [old[0].clone(), old[1].clone(), old[2].clone(), says(reused.error_code())];
    let seen = ask_frames(&place, &[frame(&[], &refused, &[])]).0.expect("the refusal answers");
    assert_eq!((seen.kind.as_str(), seen.line.as_str()), ("note", reused.to_string().as_str()));

    let why = terms_shown("TIF_UNSUPPORTED: tif=Fok venue=ig");
    let preflight =
        node(&["order c2 REFUSED: TIF_UNSUPPORTED"], &[ev(EventKind::OrderRejected, "c2")], &[]);
    let place = Target::of(&CommandWire::Submit(limit_buy("c2"))).expect("a submit");
    let row = rejected_row("c2", "TIF_UNSUPPORTED: tif=Fok venue=ig");
    let seen = ask_frames(&place, &[with_rows(preflight, vec![row])]).0.expect("rejected");
    assert_eq!((seen.kind.as_str(), seen.reason.as_deref()), ("OrderRejected", Some(why.as_str())));
    assert_eq!(seen.line, format!("OrderRejected c2 ({why})"));
}

/// **A submit whose id an order held for its release already uses is answered by the core's typed note**
/// (`vike_model::RefusalOrderClientId::HeldForRelease`): its ring line is the id's word, which no prefix matches,
/// and its fresh twin naming THIS id answers, in the catalog's words; one naming another id does not.
#[test]
fn a_submit_refused_for_a_held_release_id_is_answered_by_the_typed_note() {
    let place = Target::of(&CommandWire::Submit(limit_buy("c2"))).expect("a submit");
    let word = "order.client_id.held_by.release";
    let note = |id: &str| {
        let entry = vike_errors_table::entry_of_word(word).expect("a catalog id this build knows");
        let says = ErrorCode::of(entry.id, [vike_errors::ParamValue::text(id)]);
        RecentNoteWire { says: Some(says.into()), ..RecentNoteWire::default() }
    };
    let other = frame(&[word], &[note("c9")], &[]);
    assert!(ask_frames(&place, &[other]).0.is_none(), "another id's note is not this answer");
    let seen =
        ask_frames(&place, &[frame(&[word], &[note("c2")], &[])]).0.expect("the note answers");
    let words = "order c2 REFUSED, nothing sent: order client id c2 is already used by an order held for its release \
                 (still live): pick a new order client id, or change that order by this id with modify or cancel";
    assert_eq!((seen.kind.as_str(), seen.line.as_str()), ("note", words));
    assert_eq!(seen.reason.as_deref(), Some(words));
}

/// **A node that says NOTHING**: the wait ends at its deadline, not before and not long after, and
/// the answer says nothing was seen and where to look.
#[test]
fn silence_ends_at_the_deadline_with_the_not_seen_line() {
    let quiet = frame(
        &[],
        &[ev(EventKind::OrderAccepted, "other"), ev(EventKind::OrderCanceled, "other")],
        &[],
    );
    let started = Instant::now();
    let seen = wait_for_outcome(
        vike_errors::HubKey::LOCAL,
        || quiet.clone(),
        &cancel_of("c1"),
        started + Duration::from_millis(80),
        Duration::from_millis(5),
    )
    .expect("read");
    assert!(seen.is_none(), "a twin about another order is not this command's answer");
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(80), "it waited out its bound: {took:?}");
    assert!(took < Duration::from_secs(5), "and not much longer: {took:?}");
    let look = Look { event: None, unavailable: None, waited: took };
    assert_eq!(look.line(), "outcome: not seen within 2 s (look at recent)");
    let unread = Look { event: None, unavailable: Some("no key".to_string()), waited: took };
    assert_eq!(unread.line(), "outcome: not seen (no key; look at recent)");
}

/// A twin is this command's answer only if it names ITS order client id AND is a kind that settles it: a
/// cancel is not answered by the order's earlier `OrderAccepted`; the NEWEST of several wins.
#[test]
fn only_a_settling_line_naming_the_commands_order_client_id_answers_it() {
    let unsettled = [
        ev(EventKind::OrderAccepted, "c1"),
        ev(EventKind::OrderSubmitted, "c1"),
        ev(EventKind::OrderCanceled, "c10"),
    ];
    let (seen, _) = ask(&cancel_of("c1"), &[&unsettled]);
    assert!(seen.is_none(), "{:?}", seen.map(|s| s.line));
    let older =
        refused_by(EventKind::OrderCancelRejected, "c1", code("order.cancel_not_held.unknown"));
    let (seen, _) = ask(&cancel_of("c1"), &[&[older, ev(EventKind::OrderCanceled, "c1")]]);
    assert_eq!(seen.expect("the newest").kind, "OrderCanceled");
}

/// A runtime note's twin, as a node of this build publishes it beside its line (the line is the id alone).
fn says(code: ErrorCode) -> RecentNoteWire {
    RecentNoteWire { says: Some(code.into()), ..RecentNoteWire::default() }
}

/// The catalog id `word` carrying `params`, as it travels.
fn note(word: &str, params: &[vike_errors::ParamValue]) -> ErrorCode {
    let entry = vike_errors_table::entry_of_word(word).expect("a catalog id this build knows");
    ErrorCode::new(entry.id, params).expect("within the param limit")
}

/// **A node of this build writes the id alone, and its typed notes answer**: a submit by the refusal of its own id in
/// use, a mass-cancel and a close-all by the note naming their scope (verb and venue, or the node), a combo by its own
/// refusal or by an account refusal of the verb `combo`; a note naming another order, venue or verb answers nothing.
/// Each is reported in the catalog's words.
#[test]
fn a_node_of_this_builds_typed_notes_answer_and_name_their_scope() {
    use vike_errors::ParamValue as P;
    let reused = |id: &str| {
        let order = OrderClientId::from(id);
        vike_model::RefusalOrderClientId::UsedByEndedOrder { order, status: "FILLED" }
    };
    let place = Target::of(&CommandWire::Submit(limit_buy("c2"))).expect("a submit");
    let ring = |code: ErrorCode| vec![frame(&[], &[says(code)], &[])];
    assert!(ask_frames(&place, &ring(reused("c3").error_code())).0.is_none(), "another id's");
    let seen = ask_frames(&place, &ring(reused("c2").error_code())).0.expect("its refusal answers");
    assert_eq!(
        (seen.kind.as_str(), seen.line.as_str()),
        ("note", reused("c2").to_string().as_str())
    );

    let unreached = |verb: &str, on: &str| {
        let params = [P::text(verb), venue_param(on), P::Uint(2), P::text("#1, #2")];
        note("core.order.cancel.unreached_rows", &params)
    };
    let node_wide = note(
        "core.order.cancel.unreached_rows_node",
        &[P::text("MassCancel"), P::Uint(1), P::text("#3")],
    );
    let mass = |on: Option<&str>| {
        let cmd =
            CommandWire::MassCancel { venue: on.map(str::to_string), symbol: None, account: None };
        Target::of(&cmd).expect("a mass-cancel is looked at")
    };
    let seen = ask_frames(&mass(Some("binance")), &ring(unreached("MassCancel", "binance")))
        .0
        .expect("the note naming its venue");
    let words = vike_errors_table::words_of(
        vike_errors::HubKey::LOCAL,
        &unreached("MassCancel", "binance"),
    );
    assert_eq!((seen.kind.as_str(), seen.reason.as_deref()), ("note", Some(words.as_str())));
    assert!(ask_frames(&mass(Some("okx")), &ring(unreached("MassCancel", "binance"))).0.is_none());
    assert!(ask_frames(&mass(None), &ring(unreached("MassCancel", "binance"))).0.is_none());
    assert!(ask_frames(&mass(None), &ring(node_wide)).0.is_some(), "the node-wide note");
    assert!(ask_frames(&mass(Some("binance")), &ring(node_wide)).0.is_none());
    let exit =
        Target::of(&CommandWire::MarketExit { venue: Some("binance".into()), account: None })
            .expect("exit");
    let leg = unreached("MarketExit (its cancel leg)", "binance");
    assert!(ask_frames(&exit, &ring(leg)).0.is_some(), "the exit's cancel leg");
    assert!(
        ask_frames(&exit, &ring(unreached("MassCancel", "binance"))).0.is_none(),
        "another verb's"
    );

    let combo = Target::of(&CommandWire::Combo(vike_tradehub_client::wire::OrderComboWire {
        venue: "deribit".into(),
        side: 1,
        qty: 1.0,
        legs: Vec::new(),
        net_limit: None,
        account: None,
        time_in_force: None,
        order_client_id: None,
    }))
    .expect("a combo");
    let in_use = vike_model::RefusalOrderClientId::HeldByLeg { order: OrderClientId::from("k1") };
    assert!(ask_frames(&combo, &ring(in_use.error_code())).0.is_none(), "no verb: not the combo's");
    let account = vike_model::RefusalOrderAccount::WithoutVenue {
        verb: "combo",
        account: vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label"),
    };
    assert!(
        ask_frames(&combo, &ring(account.error_code())).0.is_some(),
        "the combo's account refusal"
    );
    let order_id =
        note("core.order.combo.order_id_in_use", &[venue_param("deribit"), P::text("k1")]);
    assert!(ask_frames(&combo, &ring(order_id)).0.is_some(), "the combo's own refusal");
}

/// **The look decides on the twins alone** (the observe spec's family P-1): a frame that carries the twins and no line,
/// as the numbered form does, answers a submit, a cancel and a mass-cancel exactly as the same frame with its lines
/// does, each answer said from its twin.
#[test]
fn the_look_decides_on_the_twins_alone() {
    use vike_errors::ParamValue as P;
    let unreached = note(
        "core.order.cancel.unreached_rows",
        &[P::text("MassCancel"), venue_param("binance"), P::Uint(2), P::text("#1, #2")],
    );
    let twins = [
        ev(EventKind::OrderAccepted, "c2"),
        refused_by(EventKind::OrderCancelRejected, "c1", code("order.cancel_not_held.unknown")),
        says(unreached),
    ];
    let lines = ["OrderAccepted c2", "OrderCancelRejected c1", "core.order.cancel.unreached_rows"];
    let place = Target::of(&CommandWire::Submit(limit_buy("c2"))).expect("a submit");
    let cancel = cancel_of("c1");
    let mass = Target::of(&CommandWire::MassCancel {
        venue: Some("binance".into()),
        symbol: None,
        account: None,
    })
    .expect("a mass-cancel");
    for (target, kind) in
        [(&place, "OrderAccepted"), (&cancel, "OrderCancelRejected"), (&mass, "note")]
    {
        let answer = |ring: &[&str]| {
            let seen = ask_frames(target, &[frame(ring, &twins, &[])]).0.expect("answered");
            (seen.kind, seen.reason, seen.line)
        };
        let alone = answer(&[]);
        assert_eq!(alone.0, kind);
        assert_eq!(alone, answer(&lines), "{kind}: the lines change nothing");
    }
}

/// The look covers the commands whose answer a twin or a note can name (above), and no other: not a
/// mode word, not a modify, and not a flatten (its close order is minted on the node, so no twin
/// names it).
#[test]
fn no_other_command_is_looked_at() {
    for (word, cmd) in [
        ("halt", CommandWire::SetTradingState(vike_model::TradingState::Halted)),
        (
            "modify",
            CommandWire::Modify {
                order_client_id: "c".into(),
                new_qty: None,
                new_price: None,
                new_trigger_price: None,
            },
        ),
        ("flatten", CommandWire::Flatten { venue: "v".into(), symbol: "s".into(), account: None }),
    ] {
        assert!(Target::of(&cmd).is_none(), "{word}");
    }
}

/// `--json` keeps `outcome` (a string scripts read) and `order_client_id`, and ADDS `node_event` and
/// `waited_ms`; with no event the first is `null`, and `unavailable` appears only when the node's
/// events could not be read.
#[test]
fn the_json_keeps_its_keys_and_adds_the_event_and_the_wait() {
    let mut doc = serde_json::json!({ "outcome": "accepted", "order_client_id": "c1" });
    let seen = Seen {
        kind: "OrderCancelRejected".into(),
        reason: Some("nothing known by that id".into()),
        line: "OrderCancelRejected c1 (nothing known by that id)".into(),
        legs: Vec::new(),
    };
    Look { event: Some(seen), unavailable: None, waited: Duration::from_millis(137) }
        .add_to(&mut doc);
    assert_eq!(
        doc,
        serde_json::json!({
            "outcome": "accepted",
            "order_client_id": "c1",
            "node_event": {
                "kind": "OrderCancelRejected",
                "reason": "nothing known by that id",
                "line": "OrderCancelRejected c1 (nothing known by that id)",
            },
            "waited_ms": 137,
        })
    );
    let mut silent = serde_json::json!({ "outcome": "accepted", "order_client_id": "c1" });
    Look { event: None, unavailable: None, waited: Duration::from_millis(2000) }
        .add_to(&mut silent);
    assert_eq!(silent["node_event"], serde_json::Value::Null);
    assert_eq!(silent["waited_ms"], 2000);
    assert!(silent.get("unavailable").is_none());
    let mut unread = serde_json::json!({});
    Look { event: None, unavailable: Some("no key".into()), waited: Duration::ZERO }
        .add_to(&mut unread);
    assert_eq!(unread["unavailable"], "no key");
}

/// **The bound holds against a node that accepts the connection and then says nothing**: the dial
/// blocks in the handshake forever, and the look still ends at its bound with the not-seen answer.
#[test]
fn a_node_that_accepts_and_says_nothing_cannot_hold_the_look_past_its_bound() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let node = listener.local_addr().expect("addr").to_string();
    // Hold the accepted socket open (and silent) for far longer than the look waits: a look held
    // by the dial ends no sooner than this, so the bound below can be generous.
    std::thread::spawn(move || {
        let held = listener.accept();
        std::thread::sleep(OUTCOME_WAIT * 30);
        drop(held);
    });
    let stored =
        HashMap::from([(hubkeys::OBSERVE_KEY_ENV.to_string(), "DUMMY-observe".to_string())]);
    let keys = hubkeys::resolve(&stored, None);
    let ctx = WriteContext {
        node,
        keys: &keys,
        policy_max_notional: None,
        ack_wait: Duration::from_secs(1),
        yes: true,
        json: false,
        no_wait: false,
        reason: None,
    };
    let started = Instant::now();
    let look = look_for_outcome(&ctx, cancel_of("c1"));
    // Five looks' worth (it was the look's bound plus a second, which a loaded box's late wake
    // could reach): a look the hung dial kept sits out the dial's 45 s read timeout at least.
    assert!(started.elapsed() < OUTCOME_WAIT * 5, "{:?}", started.elapsed());
    assert!(look.event.is_none());
    assert_eq!(look.line(), "outcome: not seen within 2 s (look at recent)");
    assert!(look.waited >= OUTCOME_WAIT - Duration::from_millis(100), "{:?}", look.waited);
}

/// With no observe key the events cannot be read, and the answer says why instead of waiting.
#[test]
fn without_an_observe_key_the_answer_says_it_could_not_look() {
    let keys = hubkeys::resolve(&HashMap::new(), None);
    let ctx = WriteContext {
        node: "127.0.0.1:1".to_string(),
        keys: &keys,
        policy_max_notional: None,
        ack_wait: Duration::from_secs(1),
        yes: true,
        json: false,
        no_wait: false,
        reason: None,
    };
    let look = look_for_outcome(&ctx, cancel_of("c1"));
    // Read off the look, not the wall clock (a 500 ms bound measured the box): the only path that
    // leaves `waited` at zero is the one that returns before any wait.
    assert_eq!(look.waited, Duration::ZERO, "it does not wait");
    assert!(look.line().starts_with("outcome: not seen (no device key"), "{}", look.line());
}

fn bracket_on(venue: &str) -> vike_tradehub_client::wire::OrderBracketWire {
    vike_tradehub_client::wire::OrderBracketWire {
        order_client_id: None,
        venue: venue.to_string(),
        symbol: "EURUSD".to_string(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 1.05,
        take_profit: 1.15,
        account: Some("DEFAULT".to_string()),
    }
}

/// **An unknown bracket names its group stem**, the key its retry pins (`--order-client-id`); one with no stem (an
/// older node) names none.
#[test]
fn an_unknown_brackets_order_client_id_is_its_group_stem() {
    let stem = "C000000Uk3x9q2m7d1p4";
    let stemmed = CommandWire::Bracket(vike_tradehub_client::wire::OrderBracketWire {
        order_client_id: Some(stem.to_string()),
        ..bracket_on("ig")
    });
    assert_eq!(sent_order_client_id(&stemmed), stem);
    assert_eq!(sent_order_client_id(&CommandWire::Bracket(bracket_on("ig"))), "");
}

/// The core's note for a bracket a venue cannot hold (`lower_bracket`), as its ring line says it.
const REFUSED_WHOLE_NOTE: &str = "bracket for ig REFUSED WHOLE, nothing was sent: its stop_loss leg is refused \
                                  (REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig)";

/// What the core publishes of a bracket on ig whose stop-loss `s<n>` the venue cannot hold (`lower_bracket`): the
/// three legs' `OrderRejected` twins (entry, stop-loss, take-profit; the preflight states no error), the rows that
/// carry their reasons, and the legs as the look shows them.
fn ig_bracket_refused(n: u8) -> (Vec<RecentNoteWire>, Vec<OrderViewWire>, Vec<String>) {
    let atomic = format!("BRACKET_ATOMIC_REFUSED: culprit=s{n} leg=stop_loss venue=ig");
    let legs = [
        (format!("e{n}"), atomic.clone()),
        (format!("s{n}"), "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig".to_string()),
        (format!("t{n}"), atomic),
    ];
    (
        legs.iter().map(|(id, _)| ev(EventKind::OrderRejected, id)).collect(),
        legs.iter().map(|(id, why)| rejected_row(id, why)).collect(),
        legs.iter().map(|(id, why)| format!("OrderRejected {id} ({})", terms_shown(why))).collect(),
    )
}

/// The core's typed twin of [`REFUSED_WHOLE_NOTE`] (`note_group`), numbered `sequence`, naming `legs`: its leg 1,
/// the stop-loss, refused.
fn bracket_refused_on_ig(sequence: u64, legs: [&str; 3]) -> OrderGroupNote {
    let reason = "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig".to_string();
    let refusal = RefusalOrderGroup::LegRefused { leg: 1, reason };
    refused(sequence, OrderGroupKind::Bracket, Venue::Ig, &legs, refusal)
}

/// [`bracket_refused_on_ig`]'s note as a reader shows it: rendered from the catalog, its id beside its words.
const IG_NOTE: &str = "bracket on ig REFUSED WHOLE, nothing was sent: error [order.group.leg_refused]: its leg 1 \
                       is refused (REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig)";

/// **The three legs' order client ids are found by the core's typed note**, though the core mints them after the
/// Ack: the note on the bracket's venue settles the look, and the legs are the rejected twins of the ids it names, in
/// ring order, each with its row's refusal, with nothing else (another order's `OrderRejected`, the `order <order
/// client id> REFUSED` notes the core also writes), and the look shows the note rendered from the catalog. The note's
/// WORDS alone, with no typed note, are no answer: they are never read.
#[test]
fn a_bracket_refused_whole_is_answered_by_its_note_and_its_three_legs() {
    let target = Target::of(&CommandWire::Bracket(bracket_on("ig"))).expect("a bracket");
    let (legs, rows, shown) = ig_bracket_refused(1);
    let mut twins = vec![ev(EventKind::OrderRejected, "other")];
    twins.extend(legs);
    let ring = [
        "order e1 REFUSED: BRACKET_ATOMIC_REFUSED: culprit=s1 leg=stop_loss venue=ig",
        REFUSED_WHOLE_NOTE,
    ];
    let words_only = with_rows(node(&ring, &twins, &[]), rows.clone());
    assert!(ask_frames(&target, &[words_only]).0.is_none(), "the words alone are no answer");
    let notes = [bracket_refused_on_ig(1, ["e1", "s1", "t1"])];
    let (seen, _) = ask_frames(&target, &[with_rows(node(&ring, &twins, &notes), rows)]);
    let seen = seen.expect("the note answers");
    assert_eq!(seen.kind, "note");
    assert_eq!(seen.line, IG_NOTE);
    assert_eq!(seen.legs, shown, "three legs, in ring order");
    let look = Look { event: Some(seen), unavailable: None, waited: Duration::ZERO };
    assert_eq!(look.line(), format!("outcome: note ({IG_NOTE})"));
    assert_eq!(look.legs().len(), 3);
    let mut doc = serde_json::json!({ "outcome": "accepted", "order_client_id": "" });
    look.add_to(&mut doc);
    assert_eq!(doc["node_event"]["legs"], serde_json::json!(shown));
}

/// **A second run on the same venue is not answered by the first run's note**: only a note and a twin numbered past
/// the newest at the send count, so a bracket the core has not yet refused reads as silence, and the refusal that lands
/// later is the one printed, with ITS order client ids.
#[test]
fn a_bracket_is_answered_only_by_notes_that_are_new_since_the_send() {
    let mut target = Target::of(&CommandWire::Bracket(bracket_on("ig"))).expect("a bracket");
    let first = bracket_refused_on_ig(1, ["e1", "s1", "t1"]);
    let (first_legs, mut rows, _) = ig_bracket_refused(1);
    let before_send = node(&[REFUSED_WHOLE_NOTE], &first_legs, std::slice::from_ref(&first));
    let before = with_rows(before_send, rows.clone());
    target.take_baseline(&before);
    assert!(
        ask_frames(&target, std::slice::from_ref(&before)).0.is_none(),
        "the earlier refusal is not this one's"
    );

    let (second_legs, second_rows, shown) = ig_bracket_refused(2);
    let twins: Vec<RecentNoteWire> = first_legs.into_iter().chain(second_legs).collect();
    rows.extend(second_rows);
    // The same words as the first run's note, verbatim.
    let ring = [REFUSED_WHOLE_NOTE, REFUSED_WHOLE_NOTE];
    let notes = [first, bracket_refused_on_ig(2, ["e2", "s2", "t2"])];
    let after = with_rows(node(&ring, &twins, &notes), rows);
    let (seen, reads) = ask_frames(&target, &[before, after]);
    let seen = seen.expect("the second run's refusal is found once it lands");
    assert_eq!(reads, 2, "the first read held only the old note");
    assert_eq!(seen.legs, shown, "its own order client ids, not the first run's");
}

/// An accepted bracket: the core HOLDS both exits and notes each on the bracket's venue, so the exits are its legs;
/// the refusal or a held exit of ANOTHER venue is no answer.
#[test]
fn an_accepted_bracket_is_answered_by_its_held_exits() {
    let target = Target::of(&CommandWire::Bracket(bracket_on("ctrader"))).expect("a bracket");
    let words =
        ["bracket exit s1 held pending entry fill", "bracket exit t1 held pending entry fill"];
    let notes = [
        held(1, OrderGroupKind::Bracket, Venue::Ctrader, "s1"),
        held(2, OrderGroupKind::Bracket, Venue::Ctrader, "t1"),
    ];
    let entry = [ev(EventKind::OrderSubmitted, "e1"), ev(EventKind::OrderAccepted, "e1")];
    let seen =
        ask_frames(&target, &[frame(&words, &entry, &notes)]).0.expect("the held exits answer");
    assert_eq!(seen.legs, words.to_vec());
    let elsewhere = [
        bracket_refused_on_ig(1, ["e1", "s1", "t1"]),
        held(2, OrderGroupKind::Bracket, Venue::Ig, "s7"),
    ];
    let ring = [REFUSED_WHOLE_NOTE, "bracket exit s7 held pending entry fill"];
    assert!(
        ask_frames(&target, &[frame(&ring, &[], &elsewhere)]).0.is_none(),
        "another venue's notes"
    );
}

/// **A bracket the core refuses for a stem in use is answered by that note** (defect D4, `vike-core`'s
/// `refuse_bracket_stem`): it names no leg, and another venue's is no answer.
#[test]
fn a_bracket_refused_for_its_stem_is_answered_by_the_cores_note() {
    let target = Target::of(&CommandWire::Bracket(bracket_on("ig"))).expect("a bracket");
    let words =
        "bracket on ig EURUSD REFUSED WHOLE, nothing was sent: its order id C1-e is already used";
    let in_use = || RefusalOrderGroup::OrderIdInUse { order_client_id: "C1-e".into() };
    let stem = refused(1, OrderGroupKind::Bracket, Venue::Ig, &[], in_use());
    let shown = "bracket on ig REFUSED WHOLE, nothing was sent: error [order.group.order_id_in_use]: its order \
                 id C1-e is already used";
    let seen =
        ask_frames(&target, &[frame(&[words], &[], &[stem])]).0.expect("the stem refusal answers");
    assert_eq!((seen.kind.as_str(), seen.line.as_str()), ("note", shown));
    assert!(seen.legs.is_empty());
    let elsewhere = refused(1, OrderGroupKind::Bracket, Venue::Oanda, &[], in_use());
    assert!(
        ask_frames(&target, &[frame(&[words], &[], &[elsewhere])]).0.is_none(),
        "another venue's"
    );
}

/// **A command sent to a node too old to publish what answers it is said so plainly**, at the node's first frame
/// (the client's own placeholder before it is waited past), its lines' words never read: a bracket or an order list
/// to a node that publishes no group notes, a command an order's events answer to one that publishes no twins.
#[test]
fn a_node_too_old_for_group_notes_is_said_so_and_its_words_are_not_read() {
    let placeholder = Arc::new(CoreSnapshotWire::empty());
    let old = Arc::new(CoreSnapshotWire { sequence: 1, ..CoreSnapshotWire::empty() });
    for (target, too_old) in [
        (Target::of(&CommandWire::Bracket(bracket_on("ig"))).expect("a bracket"), NODE_TOO_OLD),
        (Target::of(&ladder_with_ids()).expect("an order list"), NODE_TOO_OLD),
        (cancel_of("c1"), NODE_TOO_OLD_FOR_ORDERS),
        (
            Target::of(&CommandWire::Submit(limit_buy("c1"))).expect("a submit"),
            NODE_TOO_OLD_FOR_ORDERS,
        ),
    ] {
        let (seen, reads) = play(&target, &[placeholder.clone(), old.clone()]);
        assert_eq!(seen.err(), Some(too_old));
        assert_eq!(reads, 2, "the placeholder is waited past");
    }
    let look =
        Look { event: None, unavailable: Some(NODE_TOO_OLD.to_string()), waited: Duration::ZERO };
    assert_eq!(
        look.line(),
        "outcome: not seen (the node is too old to report a bracket's or an order list's outcome; \
         look at recent)"
    );
}

/// A three-leg bybit ladder whose legs carry the ids `e1`, `s1`, `t1`, as the mint leaves them before the send.
fn ladder_with_ids() -> CommandWire {
    let list = vike_client::verbs::ladder_list(
        vike_client::verbs::OrderListHead {
            venue: "bybit".into(),
            account: Some("DEMO".into()),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 2.0,
        },
        None,
        Some(90.0),
        None,
        &[(110.0, 2.0)],
    )
    .expect("a ladder");
    let ids = ["e1", "s1", "t1"].map(String::from);
    CommandWire::OrderList(
        vike_client::verbs::with_leg_order_client_ids(list, &ids).expect("one per leg"),
    )
}

/// An ORDER LIST is answered by the core's typed notes on lists, tied to it by the ids this client minted: an
/// accepted list by the notes of the legs it HOLDS (so a held leg is never read as lost), with its other twins; a
/// refused one by its REFUSED WHOLE note naming its legs, with their rejections; never by another list's notes, a
/// bracket's, or a note naming only part of its legs. A list's held leg is no bracket's answer either.
#[test]
fn an_order_list_is_answered_by_its_held_legs_or_its_whole_refusal() {
    let target = Target::of(&ladder_with_ids()).expect("an order list");
    let list = OrderGroupKind::OrderList;
    let words =
        ["order list leg s1 held pending entry fill", "order list leg t1 held pending entry fill"];
    let ring = [
        "bracket exit x1 held pending entry fill",
        "order list leg s9 held pending entry fill",
        words[0],
        words[1],
    ];
    let notes = [
        held(1, OrderGroupKind::Bracket, Venue::Bybit, "x1"),
        held(2, list, Venue::Bybit, "s9"),
        held(3, list, Venue::Bybit, "s1"),
        held(4, list, Venue::Bybit, "t1"),
    ];
    let submitted = [ev(EventKind::OrderSubmitted, "e1")];
    let seen =
        ask_frames(&target, &[frame(&ring, &submitted, &notes)]).0.expect("the held legs answer");
    assert_eq!(
        seen.legs,
        ["OrderSubmitted e1", words[0], words[1]],
        "its own twins and notes only"
    );
    let another = frame(&ring[..2], &submitted, &notes[..2]);
    assert!(ask_frames(&target, &[another]).0.is_none(), "another list's held leg is no answer");

    let why =
        |culprit: &str| format!("ORDER_LIST_ATOMIC_REFUSED: culprit={culprit} leg=1 venue=bybit");
    let stop = "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=bybit".to_string();
    let rejected = [("e1", why("s1")), ("s1", stop), ("e9", why("s9")), ("t1", why("s1"))];
    let twins: Vec<_> = rejected.iter().map(|(id, _)| ev(EventKind::OrderRejected, id)).collect();
    let rows: Vec<_> = rejected.iter().map(|(id, reason)| rejected_row(id, reason)).collect();
    let shown: Vec<String> = rejected
        .iter()
        .map(|(id, reason)| format!("OrderRejected {id} ({})", terms_shown(reason)))
        .collect();
    let ring = ["order list of 3 legs on bybit BTCUSDT REFUSED WHOLE, nothing was sent: x"];
    let mine = refused(2, list, Venue::Bybit, &["e1", "s1", "t1"], list_refused("x"));
    let theirs = refused(1, list, Venue::Bybit, &["e9", "s9", "t9"], list_refused("y"));
    let refused_frame =
        |notes: &[OrderGroupNote]| with_rows(node(&ring, &twins, notes), rows.clone());
    let seen =
        ask_frames(&target, &[refused_frame(&[theirs.clone(), mine.clone()])]).0.expect("refused");
    assert_eq!(seen.line, mine.to_string());
    assert_eq!(seen.legs, [shown[0].clone(), shown[1].clone(), shown[3].clone()], "by its ids");
    let bracket =
        refused(1, OrderGroupKind::Bracket, Venue::Bybit, &["e1", "s1", "t1"], list_refused("x"));
    let part = refused(1, list, Venue::Bybit, &["e1", "s1"], list_refused("x"));
    for other in [theirs, bracket, part] {
        let line = other.to_string();
        assert!(ask_frames(&target, &[refused_frame(&[other])]).0.is_none(), "{line}");
    }
    let bracket = Target::of(&CommandWire::Bracket(bracket_on("bybit"))).expect("a bracket");
    let leg = frame(&[words[0]], &[], &[held(1, list, Venue::Bybit, "s1")]);
    assert!(ask_frames(&bracket, &[leg]).0.is_none(), "a list's leg is no bracket's answer");
}

/// **A list the venue refused WHOLE, no leg its culprit, shows every leg refused**: the note names the legs, a leg
/// with its twin reads its row's refusal, and a leg whose own twin is not in the ring yet still reads as refused,
/// with the list's reason.
#[test]
fn a_culprit_less_whole_refusal_shows_every_leg_refused_with_the_lists_reason() {
    let target = Target::of(&ladder_with_ids()).expect("an order list");
    let why = "ORDER_LIST_UNSUPPORTED: bybit holds no ladder";
    let rejected = |order_client_id: &str| format!("OrderRejected {order_client_id} ({why})");
    let from_row =
        |order_client_id: &str| format!("OrderRejected {order_client_id} ({})", terms_shown(why));
    let line =
        format!("order list of 3 legs on bybit BTCUSDT REFUSED WHOLE, nothing was sent: {why}");
    let twins = [ev(EventKind::OrderRejected, "e1"), ev(EventKind::OrderRejected, "s1")];
    let rows = vec![rejected_row("e1", why), rejected_row("s1", why)];
    let note =
        refused(1, OrderGroupKind::OrderList, Venue::Bybit, &["e1", "s1", "t1"], list_refused(why));
    let answered = with_rows(node(&[line.as_str()], &twins, std::slice::from_ref(&note)), rows);
    let seen = ask_frames(&target, &[answered]).0.expect("the note answers");
    assert_eq!(seen.line, note.to_string());
    assert_eq!(seen.legs, [from_row("e1"), from_row("s1"), rejected("t1")], "every leg, refused");
}

/// **An order list refused before the core took its ids is answered by its venue's note naming no leg** (an account
/// no engine runs, an ambiguous venue, a list the book cannot build): only a note numbered past the send, so an
/// earlier run's is no answer, nor another venue's, nor a bracket's; it lists no leg, as none was registered.
#[test]
fn an_order_list_refused_before_its_ids_were_taken_is_answered_by_its_venues_note() {
    let mut target = Target::of(&ladder_with_ids()).expect("an order list");
    let why = "an OTO leg names no parent";
    let words = format!("order list on bybit BTCUSDT REFUSED, nothing was sent: {why}");
    let rule = || RefusalOrderGroup::BrokenList { rule: why.to_string() };
    let note = |sequence, group, venue| refused(sequence, group, venue, &[], rule());
    let list = OrderGroupKind::OrderList;
    let seen =
        ask_frames(&target, &[frame(&[words.as_str()], &[], &[note(1, list, Venue::Bybit)])])
            .0
            .expect("the refusal answers");
    let shown = note(1, list, Venue::Bybit).to_string();
    assert_eq!((seen.kind.as_str(), seen.line.as_str()), ("note", shown.as_str()));
    assert!(seen.legs.is_empty(), "no leg was registered: {:?}", seen.legs);
    for other in [note(1, list, Venue::Okx), note(1, OrderGroupKind::Bracket, Venue::Bybit)] {
        assert!(ask_frames(&target, &[frame(&[words.as_str()], &[], &[other])]).0.is_none());
    }
    target.notes_before = 1;
    let earlier = frame(&[words.as_str()], &[], &[note(1, list, Venue::Bybit)]);
    assert!(ask_frames(&target, &[earlier]).0.is_none(), "an earlier run's refusal");
}

fn limit_buy(order_client_id: &str) -> vike_tradehub_client::wire::OrderRequestWire {
    vike_tradehub_client::wire::OrderRequestWire {
        order_client_id: order_client_id.to_string(),
        venue: "binance".to_string(),
        symbol: "BTCUSDT".to_string(),
        side: 1,
        qty: 1.0,
        order_type: "limit".to_string(),
        price: Some(100.0),
        trigger_price: None,
        reduce_only: false,
        account: None,
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    }
}

/// **O-3, the command's id against the frame's twins** (`seen_in`): the id an operator typed (the command's text) is
/// looked up once in the reader's table the frame's keys were read into and compared with each twin's key. Off a
/// decoded frame the twin naming it answers, in the line's words; an id the table never held names no twin, and the
/// look adds it to no table.
#[test]
fn o3_a_typed_id_is_looked_up_in_the_reader_table_and_an_unknown_one_names_no_twin() {
    let typed = "o3-typed-cancel-1";
    let wire = serde_json::to_string(&node(&[], &[ev(EventKind::OrderCanceled, typed)], &[]))
        .expect("a frame encodes");
    let decoded: CoreSnapshotWire = serde_json::from_str(&wire).expect("and decodes");
    let seen = seen_in(vike_errors::HubKey::LOCAL, &decoded, &cancel_of(typed))
        .expect("the twin naming the typed id answers");
    assert_eq!(
        (seen.kind.as_str(), seen.line.as_str()),
        ("OrderCanceled", "OrderCanceled o3-typed-cancel-1")
    );
    let unknown = "o3-never-held-by-any-table";
    assert!(seen_in(vike_errors::HubKey::LOCAL, &decoded, &cancel_of(unknown)).is_none());
    let sessions = vike_tradehub_client::observe_decode::reader_sessions();
    assert_eq!(sessions.lookup(unknown), None, "looked up, never added");
}

/// A venue param of its word, as a producer makes it (`vike_model::Venue`'s `AsParam`: its code).
fn venue_param(word: &str) -> vike_errors::ParamValue {
    vike_errors::ParamValue::Venue(vike_model::Venue::from_word(word).expect("a venue").code())
}
