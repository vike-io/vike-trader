//! Event and request builders and finders that the test binaries of several crates each typed for
//! themselves: the plain resting limit order, what an always-accepting scripted client queues for a
//! submit, a cancel event, the first reject and the first bare fill among a batch of events, and
//! the seeded generator the random-walk property tests draw from. An order is named by its key in the thread's test
//! table (`vike_order_sessions::test_support::key`). Compiled only under `cfg(test)`
//! or the `test-support` feature, and named from `vike_execution::testing` only (one name per symbol).

use std::collections::VecDeque;

use vike_model::events::{Event, FillEvent, OrderAccepted, OrderCanceled, OrderSubmitted};
use vike_model::{OrderRequest, OrderType};

/// The plain resting limit buy the cancel-path engine suites submit: binance `BTCUSDT`, 1 @ 100,
/// `ts` 1. A suite on another venue overrides `venue` with struct-update syntax.
pub fn resting_limit(order_client_id: vike_model::orders::client_id::OrderIdKey) -> OrderRequest {
    OrderRequest {
        order_client_id,
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    }
}

/// Queues what an always-accepting scripted venue answers a submit with: `OrderSubmitted`, then
/// `OrderAccepted` with no venue id, both stamped with the request's `ts`.
pub fn accept_submit(events: &mut VecDeque<Event>, request: &OrderRequest) {
    events.push_back(Event::OrderSubmitted(OrderSubmitted {
        order_client_id: request.order_client_id,
        timestamp: request.timestamp,
    }));
    events.push_back(Event::OrderAccepted(OrderAccepted {
        order_client_id: request.order_client_id,
        venue_order_id: None,
        timestamp: request.timestamp,
    }));
}

/// An `OrderCanceled` for `order_client_id` at `ts`, the user's.
pub fn canceled(order_client_id: vike_model::orders::client_id::OrderIdKey, ts: i64) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id,
        timestamp: ts,
        error: None,
        cause: vike_model::events::CancelCause::User,
        filled_qty: None,
    })
}

/// The words of the first `OrderRejected` among `events` ([`said`]), if there is one.
pub fn rejection(events: &[Event]) -> Option<String> {
    events.iter().find_map(|e| match e {
        Event::OrderRejected(r) => {
            Some(said(r.error.map(vike_errors::NestedError::written).as_ref(), ""))
        }
        _ => None,
    })
}

/// The words a screen shows for a refusal's `error`: the generated directory's words for it
/// (`vike_errors_table::words_of`), else `fallback` (a test passes `""`). An event carries no words of its own
/// (SPEC_NO_TEXT §5), so a test reads a refusal's words through this.
pub fn said(error: Option<&vike_errors::ErrorCode>, fallback: &str) -> String {
    error
        .map(|code| vike_errors_table::words_of(vike_errors::HubKey::LOCAL, code))
        .unwrap_or_else(|| fallback.to_owned())
}

/// The figure `code` carries under the param `name` (its field's name in the generated directory,
/// `vike_errors_table::Entry::params`): `None` when this build's table does not know the id, names no such param, or
/// the param is no float. What a test compares a note's figure by, at the precision its words printed.
pub fn figure(code: &vike_errors::ErrorCode, name: &str) -> Option<f64> {
    let at = vike_errors_table::entry_of(vike_errors::HubKey::LOCAL, code.id)?
        .params
        .iter()
        .position(|p| *p == name)?;
    match code.params().get(at)? {
        vike_errors::ParamValue::Float(x) => Some(*x),
        _ => None,
    }
}

/// `code`'s figure `name` ([`figure`]) at the two places its line printed it (`{:.2}`), so a test that read
/// `capital_base=2000.00` off the words compares the typed figure at exactly that strength. A code with no such
/// figure reads `<no figure NAME in CODE>`, which no figure equals, so the test's own comparison fails and shows it.
pub fn cents(code: &vike_errors::ErrorCode, name: &str) -> String {
    figure(code, name)
        .map_or_else(|| format!("<no figure {name} in {code:?}>"), |x| format!("{x:.2}"))
}

/// The param `code` carries under `name` (as [`figure`] finds it) as text: a text's or a venue's own, a number's
/// `Display`, a list's items ([`param_items`]) joined by `, ` as a `{x}` hole writes them. `None` when this build's
/// table does not know the id or names no such param, or the param is a nested note ([`nested`]). What a test
/// compares a note's name, list or count by.
pub fn param_text(code: &vike_errors::ErrorCode, name: &str) -> Option<String> {
    match param_at(code, name)? {
        list @ vike_errors::ParamValue::List(_) => list_texts(list).map(|items| items.join(", ")),
        scalar => scalar_text(scalar),
    }
}

/// The items of the list `code` carries under `name`, each as [`param_text`] writes a scalar (a sub-note item as
/// its words), then `vike_errors::LIST_MORE` when the list left items out. `None` when this build's table does not
/// know the id or names no such param, or the param is no list. What a test compares a note's list by.
pub fn param_items(code: &vike_errors::ErrorCode, name: &str) -> Option<Vec<String>> {
    list_texts(param_at(code, name)?)
}

/// The param `code` carries under `name`, found by its field's name in the generated directory.
fn param_at<'c>(
    code: &'c vike_errors::ErrorCode,
    name: &str,
) -> Option<&'c vike_errors::ParamValue> {
    let at = vike_errors_table::entry_of(vike_errors::HubKey::LOCAL, code.id)?
        .params
        .iter()
        .position(|p| *p == name)?;
    code.params().get(at)
}

/// A scalar param as text; `None` for a nested note or a list.
fn scalar_text(param: &vike_errors::ParamValue) -> Option<String> {
    Some(match param {
        vike_errors::ParamValue::Int(x) => x.to_string(),
        vike_errors::ParamValue::Uint(x) => x.to_string(),
        vike_errors::ParamValue::Float(x) => x.to_string(),
        vike_errors::ParamValue::Error(_) | vike_errors::ParamValue::List(_) => return None,
        // a text, an identity's name, a venue's and an enum value's word
        named => named.named()?,
    })
}

/// A list param's items as text ([`scalar_text`]; a sub-note item as the words a screen shows for it,
/// `vike_errors_table::words_of`), then `LIST_MORE` when it left items out.
fn list_texts(list: &vike_errors::ParamValue) -> Option<Vec<String>> {
    let (items, more) = list.list_items()?;
    let mut texts = items
        .iter()
        .map(|item| match item {
            vike_errors::ParamValue::Error(note) => {
                Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.written()))
            }
            scalar => scalar_text(scalar),
        })
        .collect::<Option<Vec<_>>>()?;
    if more {
        texts.push(vike_errors::LIST_MORE.to_owned());
    }
    Some(texts)
}

/// The nested note `code` carries under the param `name` (a sub-note, a carried refusal), as its own code: `None`
/// when this build's table does not know the id or names no such param, or the param is no nested note.
pub fn nested(code: &vike_errors::ErrorCode, name: &str) -> Option<vike_errors::ErrorCode> {
    let at = vike_errors_table::entry_of(vike_errors::HubKey::LOCAL, code.id)?
        .params
        .iter()
        .position(|p| *p == name)?;
    match code.params().get(at)? {
        vike_errors::ParamValue::Error(e) => Some(e.written()),
        _ => None,
    }
}

/// The codes of a published snapshot's runtime notes (`crate::RecentLine::Runtime`) of any family under any of the id
/// `words` (`…Id::word()`), oldest first: what a test that read a line's words off `recent_events` decides on now (a
/// line is its id, its names and figures its params: compare the code a note builds, or read one with [`param_text`]).
pub fn said_notes_in(
    snapshot: &crate::CoreSnapshot,
    words: &[&str],
) -> Vec<vike_errors::ErrorCode> {
    let numbers: Vec<vike_errors::ErrorId> = words
        .iter()
        .map(|w| vike_errors::ErrorId(vike_utility::fnv::fnv1a64(w.as_bytes())))
        .collect();
    let Some(twins) = snapshot.recent_notes.as_ref() else { return Vec::new() };
    twins
        .notes
        .iter()
        .filter_map(|n| match &n.line {
            crate::RecentLine::Runtime { says } => Some(says.code()),
            _ => None,
        })
        .filter(|code| numbers.contains(&code.id))
        .collect()
}

/// [`said_notes_in`] of one id word.
pub fn said_note_in(snapshot: &crate::CoreSnapshot, word: &str) -> Vec<vike_errors::ErrorCode> {
    said_notes_in(snapshot, &[word])
}

/// A tiny deterministic generator (an LCG) seeded by its field, so a failing walk replays from its
/// seed and needs no crate.
pub struct Lcg(pub u64);

impl Lcg {
    /// The next draw: the state's high 31 bits after one step (Knuth's constants).
    pub fn next_u64(&mut self) -> u64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// The next draw, in `0..bound`.
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next_u64() % bound
    }
}

/// The first bare `Fill` among `events`; panics naming them when there is none.
pub fn bare_fill(events: &[Event]) -> &FillEvent {
    events
        .iter()
        .find_map(|e| match e {
            Event::Fill(f) => Some(f),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected a bare Fill among {events:?}"))
}
