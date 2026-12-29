//! The orders a previous process placed, as a gatewayhub restart re-teaches them: the reconcile binding at once, the routes and the exits on the session thread.

use super::*;

/// **The orders a previous process placed** (a gatewayhub restart's re-teaching, `ExecutionClient::adopt_restored`):
/// ForexConnect echoes no order client id, so the venue order id the core holds is the only way back to our order. The
/// reconcile listing's binding (by text, rendered in `sessions`, [`bind_restored`]) is made HERE, at once (the
/// re-teaching asks for a reconcile pass right after it, and the session thread may be inside a command); the session
/// thread's routes follow, by key, on its next pass over `taught` ([`adopt_taught`]). Each order goes by its own key, in
/// the caller's table `sessions`. An order taught with no venue id teaches nothing. Returns at once (a table write and a
/// channel send).
pub(super) fn adopt_restored_hook(
    taught: Sender<Vec<vike_execution::RestoredOrder>>,
) -> AdoptRestoredFn {
    Arc::new(move |orders: &[vike_execution::RestoredOrder], sessions: &OrderSessions| {
        let restored: Vec<vike_execution::RestoredOrder> =
            orders.iter().filter(|o| teaches(o)).cloned().collect();
        bind_restored(&restored, sessions, &mut crate::execution::registry::process());
        if !restored.is_empty() {
            // A session thread that has ended routes nothing any more; the listing's binding still names the order.
            let _ = taught.send(restored);
        }
    })
}

/// **The orders a previous process placed, as the session thread takes them over** (`ExecutionClient::adopt_restored`): each
/// `venue order id -> order key` the core taught joins the route table like a placement's answer, which also binds it where
/// the reconcile listing reads it ([`crate::execution::registry`]). So after a gatewayhub restart a pre-restart order lists under
/// our order client id again, and its fills and its removal by the venue route to it. What a cancel and a modify need is rebuilt
/// into `placed` (and `exits`) for an order this thread does not hold yet:
///
/// * a trade-bound EXIT, from the venue's listing (`read_exits`: the open trades and the resting exits,
///   [`ExitGroup::restored`]);
/// * a resting ENTRY (`LE`, an opening limit: an order the exits read does not list), from the login's account id and the
///   Offers row of the order's own symbol (`read_entry`, [`restored_entry`]), read only when there is one.
///
/// An order that cannot be rebuilt (a read failed, no row, no offer id, or the exits read failed so it is not known
/// which it is) is remembered in `unbuilt` with the reason, so its cancel and its modify are refused in those words
/// ([`nothing_to_act_on`]), never with a bare "no resting order".
///
/// Run by the session thread before each command, so a cancel the core sends after the teaching finds it; the reads
/// are paid only when a teaching came. What an order's own events later prune is pruned as for any placement.
pub(super) fn adopt_taught(
    taught: &Receiver<Vec<vike_execution::RestoredOrder>>,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    exits: &mut OrderKeyIndex<ExitGroup>,
    unbuilt: &mut OrderKeyIndex<String>,
    read_exits: impl FnOnce() -> Result<(Vec<close::OpenTrade>, Vec<exit::OpenExit>), String>,
    read_entry: impl FnOnce() -> Result<(String, Vec<crate::account::quote_rate::Offer>), String>,
) {
    let sessions = Arc::clone(&routes.sessions);
    let orders: Vec<(OrderVenueId, vike_execution::RestoredOrder, OrderIdKey)> = taught
        .try_iter()
        .flatten()
        .filter_map(|o| {
            let key = o.order_client_id;
            Some((o.venue_order_id.clone().filter(|v| !v.is_empty())?, o, key))
        })
        .collect();
    for (venue_order_id, _, key) in &orders {
        routes.insert_taught(venue_order_id.clone(), *key);
    }
    // A teaching may come again: an order this thread already holds is left as it is.
    let fresh: Vec<(OrderVenueId, vike_execution::RestoredOrder, OrderIdKey)> = orders
        .into_iter()
        .filter(|&(_, _, key)| !placed.contains_key(key) && !exits.contains_key(key))
        .collect();
    if fresh.is_empty() {
        return;
    }
    let (trades, open) = match read_exits() {
        Ok(book) => book,
        Err(why) => {
            let why = format!(
                "the venue's exits could not be read, so it is not known whether it is an exit or an entry: {why}"
            );
            for (venue_order_id, _, key) in fresh {
                not_rebuilt(unbuilt, key, &sessions, venue_order_id.as_str(), why.clone());
            }
            return;
        }
    };
    let claimed = |oid: &OrderVenueId| routes.routes().contains_key(oid);
    let (mut rebuilt, mut entries) = (Vec::new(), Vec::new());
    for (venue_order_id, o, key) in fresh {
        let Some(group) = ExitGroup::restored(&venue_order_id, &trades, &open, &claimed) else {
            entries.push((venue_order_id, o, key));
            continue;
        };
        if group.unknown_legs() {
            tracing::warn!(
                venue = "fxcm",
                order_client_id = %sessions.display(key),
                order_id = %venue_order_id,
                "fxcm restore: other {}s of this one's rate rest on {} that no order of this node names, so it may be one \
                 leg of several whose others cannot be found: its fill is told as a partial fill, a modify is refused, and \
                 those exits are left alone (a cancel removes this one only)",
                group.kind().word(),
                group.instrument()
            );
        }
        unbuilt.remove(key);
        placed.insert(key, group.legs()[0].as_placed());
        exits.insert(key, group);
        rebuilt.push(venue_order_id);
    }
    // A live order of the core now holds each: a new exit of its rate must not take it over under a second order client id.
    for venue_order_id in rebuilt {
        routes.taught.remove(&venue_order_id);
    }
    if entries.is_empty() {
        return;
    }
    let ids = read_entry();
    for (venue_order_id, o, key) in entries {
        let entry = match &ids {
            Ok((account_id, offers)) => {
                restored_entry(&venue_order_id, &o.symbol, account_id, offers)
            }
            Err(why) => Err(why.clone()),
        };
        match entry {
            Ok(p) => {
                unbuilt.remove(key);
                placed.insert(key, p);
            }
            Err(why) => not_rebuilt(unbuilt, key, &sessions, venue_order_id.as_str(), why),
        }
    }
}

/// Remember why the re-taught order keyed `key` (its text in `sessions`, for the log) could not be rebuilt, for the words
/// its cancel and modify are refused in. Bounded by the orders that rested before the restart (a teaching names no other);
/// a later teaching that rebuilds it drops the row.
pub(super) fn not_rebuilt(
    unbuilt: &mut OrderKeyIndex<String>,
    key: OrderIdKey,
    sessions: &OrderSessions,
    venue_order_id: &str,
    why: String,
) {
    tracing::warn!(
        venue = "fxcm",
        order_client_id = %sessions.display(key),
        order_id = venue_order_id,
        reason = %why,
        "fxcm restore: what a cancel or a modify of this re-taught order needs could not be rebuilt; both are refused \
         with this reason"
    );
    unbuilt.insert(key, why);
}

/// **What a cancel and a modify of a resting ENTRY a previous process placed need**: its venue order id, the login's
/// account id (`forex_connect_account`'s `firstAccount`, the account every placement of this login goes to) and the offer id of the
/// order's own symbol in the Offers table (`forex_connect_offers`; the row its user name names,
/// [`crate::account::quote_rate::row_for`]). The rate is not known (`0.0`); nothing reads it for a cancel or a modify.
pub(super) fn restored_entry(
    venue_order_id: &OrderVenueId,
    symbol: &str,
    account_id: &str,
    offers: &[crate::account::quote_rate::Offer],
) -> Result<PlacedOrder, String> {
    if account_id.is_empty() {
        return Err("the session names no account".to_string());
    }
    let row = crate::account::quote_rate::row_for(offers, symbol)
        .map_err(|why| why.to_string())?
        .ok_or_else(|| format!("`{symbol}` is not in the venue's Offers table"))?;
    let offer_id = row.offer_id.clone().ok_or_else(|| {
        format!(
            "the Offers row of {} carries no offer id (a shim older than the instrument terms)",
            row.instrument
        )
    })?;
    Ok(PlacedOrder {
        order_id: venue_order_id.clone(),
        offer_id,
        account_id: account_id.to_string(),
        rate: 0.0,
    })
}

/// The restored orders the core holds a venue id of, each bound (`venue order id -> order_client_id`, its key's text in
/// `sessions`) in `ours` (the reconcile listing's table): what [`adopt_restored_hook`] makes of a teaching before the
/// session thread routes it. An order with no (or an empty) venue id is left out.
pub(super) fn bind_restored(
    orders: &[vike_execution::RestoredOrder],
    sessions: &OrderSessions,
    ours: &mut crate::execution::registry::OrderClientIdLookup,
) -> Vec<vike_execution::RestoredOrder> {
    let taught: Vec<vike_execution::RestoredOrder> =
        orders.iter().filter(|o| teaches(o)).cloned().collect();
    for o in &taught {
        if let Some(venue_order_id) = &o.venue_order_id {
            ours.bind(venue_order_id, &sessions.render(o.order_client_id));
        }
    }
    taught
}

/// Whether a restored order teaches anything: it names a (non-empty) venue order id.
pub(super) fn teaches(order: &vike_execution::RestoredOrder) -> bool {
    order.venue_order_id.as_ref().is_some_and(|v| !v.is_empty())
}
