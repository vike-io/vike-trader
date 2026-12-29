//! The `confirm` lane: a placement whose reply was lost, looked up again by the exec thread, the one owner of the session.

use super::budget::CONFIRM_REPLY_WAIT;
use super::*;

/// How many placements left UNKNOWN (reply lost) the session remembers for its `confirm`.
/// An entry leaves [`UnknownTable`] when `confirm` resolves it (found -> `OrderAccepted`); one that
/// never resolves stays until this cap evicts the OLDEST. Unknown outcomes are rare and a hole here
/// only costs the active confirm (reconcile and the watchdog still stand).
pub(super) const MAX_UNKNOWN: usize = 1024;

/// A placement whose reply was lost: its terms for `forex_connect_find_order`, and the request's own timestamp
/// for the `OrderAccepted` a successful `confirm` emits.
pub(super) struct UnknownPlacement {
    pub(super) lookup: PendingLookup,
    pub(super) timestamp: i64,
}

/// The placements left UNKNOWN, order key -> terms, bounded FIFO (the shared [`FifoMap`]'s key side, see
/// [`MAX_UNKNOWN`]): resolved rows are removed, and past the cap the OLDEST goes (age of the loss is the only signal; an
/// old unknown is the least likely to still be findable).
pub(super) type UnknownTable = FifoMap<UnknownPlacement, MAX_UNKNOWN>;

/// One `confirm` for the exec thread to answer: the order's key, and where to ACK. The events are sent by
/// the exec thread itself (never through this reply): a worker that already gave up on the wait must
/// not take an `OrderAccepted` down with it.
pub(super) struct ConfirmRequest {
    pub(super) key: OrderIdKey,
    pub(super) reply: Sender<()>,
}

/// The `confirm` worker's side: hand the order's key to the exec thread (the one owner of the session) and
/// wait, bounded, for its ack. A gone exec thread, or no ack, returns at once or at the bound; either
/// way the exec thread emits whatever it found, so there is never a `Vec` to carry back.
pub(super) fn ask_execution_thread(tx: &Sender<ConfirmRequest>, key: OrderIdKey) {
    let (reply, ack) = channel();
    if tx.send(ConfirmRequest { key, reply }).is_ok() {
        let _ = ack.recv_timeout(CONFIRM_REPLY_WAIT);
    }
}

/// Answer every `confirm` the watchdog has queued with the EMPTY answer a lane with no session to
/// look anything up in gives (it used to drop the lane so a `confirm` failed fast; the lane must
/// outlive a failed login now, because a later one may open).
pub(super) fn ack_confirms(confirms: &Receiver<ConfirmRequest>) {
    while let Ok(req) = confirms.try_recv() {
        let _ = req.reply.send(());
    }
}

/// Answer the queued `confirm`s on the exec thread, which owns the session, for at most `budget` in
/// total (the rest stay queued for the next pass). Every found order's events go out through `emit` from HERE, then the
/// worker is acked: a worker that gave up waiting (its ack send fails) has lost nothing, because the events never
/// travelled through it.
pub(super) fn serve_confirms(
    confirms: &Receiver<ConfirmRequest>,
    budget: Duration,
    unknown: &mut UnknownTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    routes: &mut RouteTable,
    mut find: impl FnMut(&PendingLookup) -> Result<Option<OrderVenueId>, String>,
    mut emit: impl FnMut(Event),
) {
    let start = Instant::now();
    while let Ok(req) = confirms.try_recv() {
        for event in confirm_unknown(unknown, placed, routes, req.key, &mut find) {
            emit(event);
        }
        let _ = req.reply.send(());
        if start.elapsed() >= budget {
            break;
        }
    }
}

/// Answer one `confirm` for the order keyed `key`: look a placement whose reply was lost up again (`find`, the
/// shim's `forex_connect_find_order` over the terms it sent). Found exactly one -> the SAME `OrderAccepted` a
/// normal accept emits, with the cancel and fill-routing rows a normal accept creates. Anything else
/// (not in the table, ambiguous, the read failed, not an order this process left unknown) -> nothing,
/// and the row STAYS for the watchdog's next confirm: an absence is not a refusal, the order may be
/// booked late, and a terminal here would strand a live one. A found order id that this process
/// already holds under a DIFFERENT order (`routes` or `placed`: a RequestID reused across sessions)
/// is not this order's either: nothing, and the row stays. Pure over its closure.
pub(super) fn confirm_unknown(
    unknown: &mut UnknownTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    routes: &mut RouteTable,
    key: OrderIdKey,
    find: impl FnOnce(&PendingLookup) -> Result<Option<OrderVenueId>, String>,
) -> Vec<Event> {
    let Some(u) = unknown.get_key(key) else {
        return Vec::new();
    };
    match find(&u.lookup) {
        Ok(Some(order_id)) => {
            let owner = routes
                .routes()
                .get(&order_id)
                .copied()
                .or_else(|| placed.iter().find(|(_, p)| p.order_id == order_id).map(|(k, _)| k))
                .filter(|&k| k != key);
            if let Some(owner) = owner {
                tracing::warn!(
                    venue = "fxcm",
                    order_client_id = %routes.sessions.display(key),
                    order_id = %order_id,
                    owner = %routes.sessions.display(owner),
                    "confirm: the lookup found an order id this session already holds for another \
                     order client id (a stale RequestID collision): not accepted for this one"
                );
                return Vec::new();
            }
            let Some(u) = unknown.remove_key(key) else {
                return Vec::new();
            };
            routes.insert(order_id.clone(), key);
            let evs = map_placement(key, u.timestamp, Ok(order_id.as_str()));
            placed.insert(
                key,
                PlacedOrder {
                    order_id,
                    offer_id: u.lookup.offer_id,
                    account_id: u.lookup.account_id,
                    rate: u.lookup.rate,
                },
            );
            evs
        }
        Ok(None) => {
            tracing::warn!(
                venue = "fxcm",
                order_client_id = %routes.sessions.display(key),
                "confirm: a fresh Orders table does not hold the placement whose reply was lost \
                 (it never rested, or it was a market order that filled and left the table): left \
                 to reconcile and the watchdog"
            );
            Vec::new()
        }
        Err(e) => {
            tracing::warn!(
                venue = "fxcm", order_client_id = %routes.sessions.display(key), error = %e,
                "confirm: could not look the placement whose reply was lost up again"
            );
            Vec::new()
        }
    }
}
