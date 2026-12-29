//! The drain of the shim's event queue into core events: a close's and a multi-trade exit's fills read as one order, a split trade followed, the bookkeeping pruned.

use super::exit_session::rest_missed;
use super::*;

/// How many closes in progress the session remembers (see [`insert_close`]).
pub(super) const MAX_CLOSES: usize = 1024;

/// Remember a close in progress. Bounded: a close whose fills never arrive (a lost reply, a venue that never reports it)
/// is not removed by anything else, so past [`MAX_CLOSES`] the table starts over - the fills of those closes then decode
/// as plain `OrderFilled`s, which is what they were before this table existed, and reconcile is what settles the rest.
/// Register a finished close that sent more than its first leg: EVERY further leg's closing order id routes to the
/// same order (keyed `key`; without it that leg's fill is an envelope for an order this process "did not place" and is
/// dropped), and the order's tracker is remembered so the fills of its legs read as ONE order ([`fold_envelope`]).
/// The first leg's id is routed by the caller, like any placement's.
pub(super) fn register_close(
    routes: &mut RouteTable,
    closes: &mut OrderKeyIndex<CloseTracker>,
    key: OrderIdKey,
    more_ids: Vec<OrderVenueId>,
    track: CloseTracker,
) {
    for id in more_ids {
        routes.insert(id, key);
    }
    insert_close(closes, key, track);
}

pub(super) fn insert_close(
    closes: &mut OrderKeyIndex<CloseTracker>,
    key: OrderIdKey,
    track: CloseTracker,
) {
    if closes.len() >= MAX_CLOSES {
        tracing::warn!(
            venue = "fxcm",
            "fxcm close: {MAX_CLOSES} closes in progress were never completed; forgetting them"
        );
        closes.clear();
    }
    closes.insert(key, track);
}

/// Drain the shim's async order-event queue until empty, mapping each event to canonical events
/// (dual-publish fill / cancel / reject), PRUNING the session's two bookkeeping maps, and pushing
/// the events to the core. Errors (incl. the stub's absence of a queue) stop this tick's drain. The
/// core dedups replayed trades by trade_id after a ForexConnect reconnect (A3).
///
/// The pruning is deliberately ASYMMETRIC — see `closes_routing` / `ends_cancelability`, which own
/// the argument. Before it existed neither map ever shrank on a fill, so a long-lived session grew
/// one permanent row per accepted order in each. Each envelope taken is one inbound event of `gaps`.
pub(super) fn drain_events(
    session: &FxcmSession,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    closes: &mut OrderKeyIndex<CloseTracker>,
    exits: &mut OrderKeyIndex<ExitGroup>,
    opens: &mut OpenCommissions,
    rollover: &mut RolloverBooked,
    events: &EventSender,
    gaps: &mut GapWindow,
) {
    loop {
        let json = match session.poll_event() {
            Ok(Some(j)) => {
                gaps.note(Instant::now());
                j
            }
            Ok(None) => return, // queue empty
            Err(_) => return,   // native error — nothing to drain (no shim, no session: never here)
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
            continue;
        };
        // The shim states no time: an envelope is stamped when it is heard, never left at 0 = 1970.
        let v = event_mapper::stamped(v, vike_model::now_ms());
        // The account's currency is the session's own login-time property, read once and only when there is a
        // rollover to book.
        let read_currency = || {
            session
                .system_properties_json()
                .ok()
                .flatten()
                .and_then(|body| stated_account_currency(&body))
        };
        for event in
            fold_with_rollover(v, routes, placed, closes, exits, opens, rollover, read_currency)
        {
            if events.blocking_send(event).is_err() {
                return; // core gone
            }
        }
        // A Close Limit the venue removed unfilled rests as the trade's take-profit, or ends cancelled in words.
        for (key, missed) in close::take_missed(closes) {
            let side = if missed.rest.buy { OrderSideWire::Buy } else { OrderSideWire::Sell };
            let instrument = missed.rest.instrument.clone();
            let mut venue = ExitVenueSession::new(session, &instrument, side, ExitKind::Limit);
            for event in rest_missed(key, missed, routes, placed, exits, &mut venue) {
                if events.blocking_send(event).is_err() {
                    return; // core gone
                }
            }
        }
    }
}

/// [`fold_drained`] plus the rollover interest of a CLOSING fill (`crate::execution::funding`): it rides with the fill and is
/// emitted only when THIS envelope emitted that fill (a close of an order this process never placed books neither),
/// after it. `read_currency` asks the session for the account's currency and runs only when there is a rollover to book and
/// the currency is still unknown. The one place `drain_events` and the tests share.
pub(super) fn fold_with_rollover(
    v: serde_json::Value,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    closes: &mut OrderKeyIndex<CloseTracker>,
    exits: &mut OrderKeyIndex<ExitGroup>,
    opens: &mut OpenCommissions,
    rollover: &mut RolloverBooked,
    read_currency: impl FnOnce() -> Option<String>,
) -> Vec<Event> {
    let mut out = fold_drained(v.clone(), routes, placed, closes, exits, opens);
    if out.iter().any(|e| matches!(e, Event::Fill(_))) {
        if rollover.wants_currency(&v) {
            rollover.currency = read_currency();
        }
        out.extend(rollover.events(&v));
    }
    out
}

/// [`fold_envelope`] after the commission is settled: an opening fill's figure is remembered and a closing fill's is
/// replaced by what the close still owes ([`OpenCommissions::settle`]). The one place `drain_events` and the tests share.
pub(super) fn fold_drained(
    mut v: serde_json::Value,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    closes: &mut OrderKeyIndex<CloseTracker>,
    exits: &mut OrderKeyIndex<ExitGroup>,
    opens: &mut OpenCommissions,
) -> Vec<Event> {
    opens.settle(&mut v);
    fold_envelope(&v, routes, placed, closes, exits)
}

/// A closing fill that left a REMAINDER: the shim's `remain_trade_id` is the closed row's `TradeIDRemain`, the NEW id the
/// rest of a PARTIALLY closed trade comes back under (MEASURED 2026-10-26). The split is followed wherever it is heard,
/// whoever placed the close: [`crate::execution::trade_roots`] learns that the remainder is the same trade (so the reconcile fill
/// report reads it as the trade the core already folded), and an exit that covers the closed trade moves to the
/// remainder's id and shrinks to its size ([`ExitGroup::follow_split`]). The closed id is the envelope's trade id less the
/// `-close-<closing order id>` the shim appends; an envelope that does not read that way is none of this.
///
/// Returns the core's news of it: ONE `OrderModified` per exit that was cut, with the size the venue now backs
/// (`vike_bridge_core::order_legs::narrowed`), each naming its exit's key, in order client id TEXT order (each key rendered in `sessions`:
/// `deadbeef10` before `deadbeef9`, as before the keys). The venue cuts the exit's amount without a word under the exit's own
/// order id (MEASURED 2026-11-09: a stop and a take-profit of 2000, a close of 1000, both left at 1000 and no event for
/// either), so this is the only report of it. A replayed envelope cuts nothing (the leg already names the remainder).
pub(super) fn note_split(
    v: &serde_json::Value,
    exits: &mut OrderKeyIndex<ExitGroup>,
    sessions: &OrderSessions,
) -> Vec<Event> {
    let text = |k: &str| v.get(k).and_then(serde_json::Value::as_str).unwrap_or_default();
    let remainder = text("remain_trade_id");
    if remainder.is_empty() {
        return Vec::new();
    }
    let suffix = format!("-close-{}", text("order_id"));
    let Some(closed) = text("trade_id").strip_suffix(&suffix) else {
        return Vec::new();
    };
    if closed.is_empty() || closed == remainder {
        return Vec::new();
    }
    let root = {
        let mut roots = crate::execution::trade_roots::process();
        roots.link(closed, remainder);
        roots.root_of(remainder)
    };
    tracing::info!(
        venue = "fxcm",
        "fxcm trade split: trade {closed} was closed in part and the rest is now trade {remainder} (root {root})"
    );
    let units = v.get("amount").and_then(serde_json::Value::as_i64).unwrap_or(0);
    let ts = v.get("timestamp").and_then(serde_json::Value::as_i64).unwrap_or(0);
    // Every exit hears of the split (`follow_split` moves the leg it cuts); the ones it cut are told, sorted by their text.
    let keys: Vec<OrderIdKey> = exits.keys().collect();
    let mut cut: Vec<(OrderClientId, OrderIdKey)> = keys
        .into_iter()
        .filter(|&key| exits.get_mut(key).is_some_and(|g| g.follow_split(closed, remainder, units)))
        .map(|key| (sessions.render(key), key))
        .collect();
    cut.sort_by(|a, b| a.0.cmp(&b.0));
    cut.into_iter()
        .filter_map(|(_, key)| {
            Some(vike_bridge_core::order_legs::narrowed(key, exits.get(key)?.total() as f64, ts))
        })
        .collect()
}

/// Everything [`drain_events`] does with ONE decoded shim envelope short of sending: route it to its order's key and
/// decode it, read the fills of a CLOSE as one order across its legs (a partial fill until the last,
/// [`CloseTracker::relabel`]) and those of an EXIT that covers several trades the same way ([`ExitGroup::fold`]), follow a
/// split trade ([`note_split`], whose `OrderModified` for each exit it cut comes after the envelope's own events), and prune
/// the bookkeeping maps. Pure over its arguments, so a
/// scripted envelope drives the whole wiring in a test (`execution/execution_tests.rs`'s close tests); `drain_events` is
/// this plus the session and the sender.
pub(super) fn fold_envelope(
    v: &serde_json::Value,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    closes: &mut OrderKeyIndex<CloseTracker>,
    exits: &mut OrderKeyIndex<ExitGroup>,
) -> Vec<Event> {
    let trimmed = note_split(v, exits, &routes.sessions);
    // The venue order id the envelope names, built once: the route's key, and a close's or an exit's leg.
    let oid: OrderVenueId = v.get("order_id").and_then(|x| x.as_str()).unwrap_or_default().into();
    // Routing + decode, both pure; an envelope for an order this process never placed publishes
    // nothing and says so at `warn!` (the declared restart hole).
    let evs = map_routed_event(v, &oid, routes.routes());
    // The route of a venue order that was cancelled or rejected is dead whatever its order makes of the news.
    let raw_leg_gone = closes_routing(&evs);
    let mut leg_gone = None;
    // The order the events name: the routed one, when they name one.
    let named = order_client_id_of(&evs);
    // A fill of a CLOSE reads as one order across its legs: a partial fill until the last one. So do the legs of an exit,
    // and the venue's removal of one of them is not the end of the order while others rest.
    let evs = match named {
        Some(key) => {
            if let Some(group) = exits.get_mut(key) {
                leg_gone = Some(raw_leg_gone);
                let (evs, ended) = group.fold(&oid, evs);
                if ended {
                    exits.remove(key);
                }
                evs
            } else if let Some(track) = closes.get_mut(key) {
                let (evs, done) = track.relabel(&oid, evs);
                // A leg the venue removed is dead even when its miss said nothing yet.
                leg_gone = Some(raw_leg_gone || closes_routing(&evs));
                if done {
                    closes.remove(key);
                }
                evs
            } else {
                evs
            }
        }
        None => evs,
    };
    if ends_cancelability(&evs)
        && let Some(key) = named
    {
        placed.remove(key);
    }
    if leg_gone.unwrap_or_else(|| closes_routing(&evs)) {
        routes.remove(&oid);
    }
    // after the close's own events, and outside the routing above: they are about OTHER orders (the exits it cut)
    let mut out = evs;
    out.extend(trimmed);
    out
}

/// The order key a decoded envelope's events carry (they all carry the same one — the mapper
/// stamps the routed order's key onto every event it emits): the first [`Event::order_client_id`].
pub(super) fn order_client_id_of(evs: &[Event]) -> Option<OrderIdKey> {
    evs.iter().find_map(Event::order_client_id).copied()
}
