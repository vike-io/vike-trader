//! One command through the REAL `exec_actor::run_loop`, and what the lane then said (`test-support`
//! only, the `scripted` shape).
//!
//! The per-symbol bridges' offline reproductions (`tests/order_client_id_map_failure_repro.rs` of aster,
//! binance, bybit and okx) drive a cancel through the production loop over their own venue fake;
//! the drive and the read of its answer are venue-neutral, so they are written here once (the
//! scenarios themselves are `crate::order_client_id_repro`). The venue's fake and router stay in the venue.
//!
//! [`drain`] is the other half every engine-fill suite of a bridge (alpaca, oanda, fxcm, vike-ibkr) wrote
//! for itself: the events an ingest lane delivered within a bound.
//!
//! The rest is what the bridges' offline suites copied around that drive: [`limit`], the order they
//! send, and the reads of what came back ([`bare_fills`], [`lifecycle_kinds`], [`event_tags`],
//! [`last_kind`], [`assert_events_json`], ...). Each reads only `vike_model` events; the order an event names is
//! `vike_model::events::Event::order_client_id`'s key, and a test's text id is read in the process's test table
//! (`vike_order_sessions::test_support::table`), the one the bridge under test is handed.
//!
//! A refusal is read by its typed `error` (decision 0319; SPEC_NO_TEXT 4c), never by its `reason` words: [`error_of`]
//! is the error of any refusal event, compared with the `checked_error()` of the refusal the test expects (which
//! renders back to its words byte for byte, so the comparison keeps what the words said), and [`error_texts`] the
//! texts its params hold, for a param a test cannot pin whole.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use vike_errors::{ErrorCode, ErrorEnum, ParamValue};
use vike_execution::{Ingest, event_channel};
use vike_model::OrderCancelIntent;
use vike_model::events::{Event, FillEvent};
use vike_model::orders::client_id::with_order_table;
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::test_support::{key, table};

use crate::exec_actor::{ExecutionClientActorCommand, OrderKeyed, run_loop};
use crate::rest::VenueRest;

/// The emit seam of a settlement tick (hyperliquid's outcome settlement, polymarket's resolve) as a
/// test holds it: every event pushed into `out`, every one accepted.
pub fn collecting_sink(out: &mut Vec<Event>) -> impl FnMut(Event) -> bool + '_ {
    move |e| {
        out.push(e);
        true
    }
}

/// One `ExecutionClientActorCommand::Cancel` through the real `run_loop`; every event the lane handed the core.
pub fn drive_cancel<R: VenueRest>(rest: &R, order_client_id: &str) -> Vec<Event> {
    let (events, mut ingest) = event_channel(64);
    let (commands, rx) = mpsc::channel();
    let cancel = ExecutionClientActorCommand::Cancel {
        intent: OrderCancelIntent::Unspecified,
        key: OrderKeyed { key: key(order_client_id), sessions: table() },
    };
    commands.send(cancel).expect("the loop's channel is open");
    commands.send(ExecutionClientActorCommand::Shutdown).expect("the loop's channel is open");
    run_loop(rest, &events, &rx, Vec::new, Duration::from_secs(3600));
    drain_ready(|| ingest.try_recv().ok())
}

/// Whether the lane said `OrderCanceled` for `order_client_id`.
pub fn said_canceled(events: &[Event], order_client_id: &str) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key(order_client_id)))
}

/// Up to `n` venue events, in arrival order, from `try_next` (an ingest lane's
/// `|| rx.try_recv().ok()`), collected until `n` arrived or `timeout` passed (polled every 5 ms); a
/// non-event message is skipped, and an empty or disconnected lane is waited out to the deadline.
pub fn drain(
    mut try_next: impl FnMut() -> Option<Ingest>,
    n: usize,
    timeout: Duration,
) -> Vec<Event> {
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    while out.len() < n && Instant::now() < deadline {
        match try_next() {
            Some(ingest) => out.extend(ingest.into_venue_event()),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    out
}

/// Every venue event already waiting in `try_next` (an ingest lane's `|| rx.try_recv().ok()`), in
/// arrival order, without waiting; a non-event message is skipped.
pub fn drain_ready(mut try_next: impl FnMut() -> Option<Ingest>) -> Vec<Event> {
    let mut out = Vec::new();
    while let Some(ingest) = try_next() {
        out.extend(ingest.into_venue_event());
    }
    out
}

/// A BUY limit of `qty` `symbol` at `price` on `venue`, every other field defaulted (GTC, no
/// trigger, not reduce-only). A test that needs another fact sets it by struct update over this.
pub fn limit(
    venue: vike_model::Venue,
    order_client_id: &str,
    symbol: &str,
    qty: f64,
    price: f64,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: OrderType::Limit,
        price: Some(price),
        ..Default::default()
    }
}

/// The deny verdict a submit gate owes: exactly `[OrderSubmitted, OrderRejected]` for `order_client_id`, the
/// reject's `error` the one `want` travels as (its `checked_error()`, so its words are `want`'s byte for byte).
pub fn assert_denied_pair(events: &[Event], order_client_id: &str, want: &impl ErrorEnum) {
    assert_eq!(events.len(), 2, "{order_client_id}: exactly the emitter-split pair: {events:?}");
    assert!(
        matches!(&events[0], Event::OrderSubmitted(s) if s.order_client_id == key(order_client_id)),
        "{order_client_id}: the pair opens with its OrderSubmitted: {events:?}"
    );
    match &events[1] {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key(order_client_id));
            let want = want.checked_error();
            assert!(
                want.is_some(),
                "{order_client_id}: the expected refusal renders back to its words"
            );
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                want,
                "{order_client_id}: the loud deny's error: {r:?}"
            );
        }
        other => panic!("{order_client_id}: expected terminal OrderRejected, got {other:?}"),
    }
}

/// The typed `error` a refusal event carries (decision 0319): an `OrderRejected`'s, `OrderDenied`'s,
/// `OrderCanceled`'s, `OrderCancelRejected`'s or `OrderModifyRejected`'s; `None` for any other event and for a
/// refusal that states none. What a test compares with the `checked_error()` of the refusal it expects.
pub fn error_of(event: &Event) -> Option<ErrorCode> {
    match event {
        Event::OrderRejected(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderDenied(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderCanceled(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderCancelRejected(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderModifyRejected(e) => e.error.map(vike_errors::NestedError::written),
        _ => None,
    }
}

/// Every text `code`'s params hold, in order (a `Text` param's words, an identity's name, a venue's and an enum
/// value's word, a carried error's own in its place, a list's items' in theirs, depth first): what a test reads where
/// it cannot pin a param whole, such as a venue's live words.
pub fn error_texts(code: &ErrorCode) -> Vec<String> {
    let mut out = Vec::new();
    for param in code.params() {
        param_texts(param, &mut out);
    }
    out
}

/// [`error_texts`] of one param, into `out`.
fn param_texts(param: &ParamValue, out: &mut Vec<String>) {
    vike_model::teach_param_vocabularies();
    match param {
        ParamValue::Error(inner) => out.extend(error_texts(&inner.written())),
        // a list holds no list (`ParamValue::list`), so this recursion is one level deep
        ParamValue::List(list) => list.written().0.iter().for_each(|item| param_texts(item, out)),
        // a text, an identity's name, a venue's and an enum value's word; nothing for a number
        _ => out.extend(param.named()),
    }
}

/// The bare `Event::Fill`s of `events`, in order.
pub fn bare_fills(events: &[Event]) -> Vec<&FillEvent> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f),
            _ => None,
        })
        .collect()
}

/// The trade id of each bare fill, in order.
pub fn fill_trade_ids(events: &[Event]) -> Vec<String> {
    bare_fills(events).iter().map(|f| f.trade_id.to_string()).collect()
}

/// The symbol each bare fill was stamped with, in order.
pub fn fill_symbols(events: &[Event]) -> Vec<String> {
    bare_fills(events).iter().map(|f| f.symbol.to_string()).collect()
}

/// The commission the first bare fill booked; panics when there is no bare fill.
pub fn first_commission(events: &[Event]) -> f64 {
    bare_fills(events).first().expect("a bare Event::Fill").commission
}

/// The order lifecycle the engine sees, by variant name: `OrderSubmitted`, `OrderAccepted`, `Fill`,
/// `OrderFilled`, and `other` for anything else.
pub fn lifecycle_kinds(events: &[Event]) -> Vec<&'static str> {
    events
        .iter()
        .map(|e| match e {
            Event::OrderSubmitted(_) => "OrderSubmitted",
            Event::OrderAccepted(_) => "OrderAccepted",
            Event::Fill(_) => "Fill",
            Event::OrderFilled(_) => "OrderFilled",
            _ => "other",
        })
        .collect()
}

/// Each event as `Kind:order_client_id` (a bare fill as `Fill:order_client_id:trade_id`), `other:{debug}` for a kind a
/// history replay does not emit: what the replay tests compare. The order's text is its key rendered in the process's
/// test table.
pub fn event_tags(events: &[Event]) -> Vec<String> {
    let table = table();
    let id = |key| table.display(key);
    events
        .iter()
        .map(|e| match e {
            Event::Fill(fill) => format!("Fill:{}:{}", id(fill.order_client_id), fill.trade_id),
            Event::OrderFilled(w) => format!("OrderFilled:{}", id(w.order_client_id)),
            Event::OrderPartiallyFilled(w) => {
                format!("OrderPartiallyFilled:{}", id(w.order_client_id))
            }
            Event::OrderCanceled(w) => format!("OrderCanceled:{}", id(w.order_client_id)),
            Event::OrderExpired(w) => format!("OrderExpired:{}", id(w.order_client_id)),
            Event::OrderRejected(w) => format!("OrderRejected:{}", id(w.order_client_id)),
            other => format!("other:{other:?}"),
        })
        .collect()
}

/// The last event's verdict on a submit: `Accepted`, `Rejected` or `other`; panics on no event.
pub fn last_kind(events: &[Event]) -> &'static str {
    match events.last().unwrap() {
        Event::OrderAccepted(_) => "Accepted",
        Event::OrderRejected(_) => "Rejected",
        _ => "other",
    }
}

/// The frozen `fixtures/r6/<name>` parity export (`fixtures/README.md`), parsed through
/// `vike_execution::testing::frozen_fixture`: found above `manifest_dir`, the CALLING test crate's
/// `env!("CARGO_MANIFEST_DIR")` (expanded there, so no compile-time path is baked into this crate).
pub fn r6_fixture(manifest_dir: &str, name: &str) -> serde_json::Value {
    let r6 = std::path::Path::new(manifest_dir)
        .ancestors()
        .map(|dir| dir.join("fixtures/r6"))
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| panic!("no fixtures/r6 above {manifest_dir}"));
    // ⚠ This said "run scripts/export_r6_fixtures.py", which is a command no checkout can run: the
    // exporter was deleted with the rest of the Python app and `fixtures/r6/` is now the oracle
    // itself (`docs/decisions/0021-python-oracle-retired-vike-is-the-reference.md`). The dead path
    // is still NAMED — it is the evidence for where the bytes came from, and it is carried in
    // `crates/vike-ops/tests/docs/citation_gate/dead_paths.rs`'s `DEAD_PATH_EXCEPTIONS`.
    vike_execution::testing::frozen_fixture(&r6, name, "scripts/export_r6_fixtures.py")
}

/// A fixture's `[[name, value], ...]` parameter list as `(name, value)` pairs, values kept as JSON.
pub fn typed_pairs(v: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| (p[0].as_str().unwrap().to_string(), p[1].clone()))
        .collect()
}

/// A serialized cancel's `cause` (SPEC_NO_TEXT K1, 2026-12-12), taken off `value` before an exact
/// comparison with a frozen `fixtures/r6/` row, which predates it. It is bounded instead: a word of
/// `vike_model::events::CancelCause`'s table. Which cause a bridge states is pinned by its own goldens.
pub fn take_off_the_cause(value: &mut serde_json::Value, what: &str) {
    if let Some(cause) = value.as_object_mut().and_then(|o| o.remove("cause")) {
        let word = cause.as_str().unwrap_or_default();
        assert!(
            !vike_model::events::CancelCause::of_word(word).is_unstated(),
            "{what}: cause {cause} is no cancel cause word"
        );
    }
}

/// A serialized record's typed `error` (decision 0319, 2026-12-12), taken off `value` before an exact
/// comparison with a frozen `fixtures/r6/` row, which predates it. It is bounded instead: it must read
/// back as a `vike_errors::ErrorCode`. Which error a bridge states is pinned by its own goldens.
pub fn take_off_the_error(value: &mut serde_json::Value, what: &str) {
    if let Some(error) = value.as_object_mut().and_then(|o| o.remove("error")) {
        assert!(
            serde_json::from_value::<vike_errors::code_serde::Bare<vike_errors::ErrorCode>>(
                error.clone()
            )
            .is_ok(),
            "{what}: error {error} is no error code"
        );
    }
}

/// `got`, each event serialized, equal to the JSON array `want` element for element; `what` names
/// the case in the failure. Each order key serializes as its text in the process's test table.
///
/// One key of the FIXTURE is compared apart: a refusal's or a cancel's `reason` words, which no event carries since
/// SPEC_NO_TEXT §5's 4c step. It is taken off the frozen row (the fixture itself never changes) before the exact
/// comparison of everything else, and it is bounded instead: an event with an `error` states the fixture's words
/// through it, so the words must be one of the texts the error carries ([`error_texts`]), or empty.
///
/// A cancel's `cause` (SPEC_NO_TEXT K1, 2026-12-12) is taken off `got` the same way: see [`take_off_the_cause`]; a
/// record's typed `error` too: see [`take_off_the_error`].
pub fn assert_events_json(got: Vec<Event>, want: &serde_json::Value, what: &str) {
    let mut want = want.as_array().unwrap().clone();
    let got: Vec<serde_json::Value> = got
        .iter()
        .enumerate()
        .map(|(at, e)| {
            let mut value = with_order_table(&table(), || serde_json::to_value(e)).unwrap();
            let said =
                want.get_mut(at).and_then(|w| w.as_object_mut()).and_then(|w| w.remove("reason"));
            // An event with no `error` (a cancel whose cause is the whole story, words no variant carries) leaves
            // nothing to hold the fixture's words against: which cause a bridge states is pinned by its own goldens.
            if let (Some(error), Some(words)) =
                (error_of(e), said.as_ref().and_then(|s| s.as_str()))
            {
                assert!(
                    words.is_empty() || error_texts(&error).iter().any(|t| t == words),
                    "{what}: the error {error:?} carries no {words:?}"
                );
            }
            take_off_the_cause(&mut value, what);
            take_off_the_error(&mut value, what);
            value
        })
        .collect();
    assert_eq!(got.len(), want.len(), "{what}: count {got:?}");
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g, w, "{what}");
    }
}
