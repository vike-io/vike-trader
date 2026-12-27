//! The transport's inbound folded through the mapper: snapshots, the link announced up and down, the stream's death.

use super::*;

/// This account's row in the session history. Stateless on purpose, as [`announce_link`] is: a repeat of a word changes no row.
pub(super) fn history_key(events: &EventSender) -> Option<vike_secrets::link_sessions::LinkKey> {
    vike_bridge_core::link_history::trade_key(events.route_key, "exec")
}

/// Tell whoever hosts this adapter about its venue link, as the `ExecLink` the lane defines for exactly
/// this ([`vike_execution::TradeLinkUpdate`]), stamped with the account's route key (the mount's `routed` lane
/// carries it; a bare lane means the venue's default account).
///
/// * `up: false` is the ONE transition of this adapter's death: it never reconnects (a rebuilt
///   connection is a NEW adapter). Without it the host learned of the death only by probing the port, up
///   to a probe period late, and the orders it sent in that window went into a socket nobody reads.
/// * `up: true` means more than "connected": it is sent when the connection has LEARNED the venue (the
///   open orders rebound, the day's executions replayed), never earlier. A host that holds orders back
///   from a rebuilt bridge lifts the hold on it.
///
/// ⚠ The host MUST consume `Ingest::TradeLink` itself and not hand it to a core, which reads it as a
/// trade link whose watchdog it must defer: a core latches its gate down on the `up: false` and nothing
/// brings it back. The only host that mounts this bridge is the gateway daemon, which consumes it
/// (`crates/vike-gatewayhub/src/trade/session.rs`'s forwarder, pinned by the gatewayhub's tests);
/// `vike-gatewayhub` is the only crate that depends on this one.
pub(super) fn announce_link(events: &EventSender, up: bool) {
    let update = TradeLinkUpdate {
        route_key: events.route_key.unwrap_or(
            vike_model::accounts::account_keys::AccountRef::sole_account_of(
                vike_model::Venue::Ibkr,
            ),
        ),
        venue: vike_model::Venue::Ibkr,
        up,
        at_timestamp_ms: vike_model::now_ms(),
    };
    if events.execution_link(update).is_err() {
        tracing::debug!(
            up,
            "ibkr: the link transition was not disclosed: the event lane is closed"
        );
    }
}

/// Fold one normalized inbound through the `EventMapper` into canonical events, each naming its order by its key in the
/// loop's table. The resync and id/account signals emit nothing (they mutate the id registry / trigger resync); the death
/// emits only the OUTCOME UNKNOWN advisory of each cancel it leaves unanswered.
pub(super) fn fold_inbound(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    inbound: IbkrInbound,
) -> Vec<Event> {
    match inbound {
        IbkrInbound::NextValidId(id) => {
            mapper.ids_mut().on_next_valid_id(id);
            vec![]
        }
        IbkrInbound::AccountsReady => {
            mapper.ids_mut().set_accounts_ready(true);
            vec![]
        }
        IbkrInbound::OrderStatus(s) => mapper.on_order_status(s),
        IbkrInbound::ExecutionDetails(mut e) => {
            // While the connection learns the venue, an execution of THIS client's order (by client id)
            // that no order of this connection explains is a fill the outage swallowed: recovered by its
            // orderRef as a partial when the host taught the order's symbol, else left to the reconcile
            // (`EventMapper::on_execution_details`).
            e.recoverable = mapper.learning() == Learning::Executions
                && e.client_id != 0
                && transport.ownership().is_some_and(|own| own.client_id == e.client_id);
            mapper.on_execution_details(e)
        }
        IbkrInbound::Commission(c) => mapper.on_commission_report(c),
        IbkrInbound::Error { code, order_id, msg } => mapper.on_error(code, order_id, &msg),
        IbkrInbound::Refused { order_id, why } => mapper.on_refused(order_id, &why),
        IbkrInbound::StreamDead { reason } => {
            // TERMINAL. Latch the venue closed: every later submit is refused with a synthetic
            // reject (`submit_refusal`), cancel/modify are refused loudly, and the stranded-fill
            // sweep stops writing into a socket nobody is reading.
            //
            // ⚠ Why this rather than the reconnect the old `Reconnected` name promised. Reconnecting
            // the socket backend IN PLACE is implementable — ibapi's blocking `Client` would have to be
            // rebuilt behind the `Arc` that `place_order`/`cancel_order` hold, a new
            // `order_update_stream` opened, and the order client id⇄orderId map rebuilt from `all_open_orders`
            // through `rebind_open_order`, which exists for exactly that. What is missing is not the
            // code, it is the EVIDENCE: no induced-disconnect run has ever been driven against a
            // real Gateway, IB re-issues `nextValidId` on a fresh connection so the numbering
            // restarts, and an order placed into a transport that is mid-reconnect is precisely the
            // order this bug loses today. A half-proven reconnect fails in the same direction as the
            // bug and hides it again behind a name that sounds fine.
            //
            // So the venue STOPS, and says so — to its log and, through `deliver`, to its host
            // (`ExecLink{up: false}`), which rebuilds the whole connection (a NEW adapter that learns the
            // venue again). Reconnect stays available as a separately-provable change.
            //
            // Nothing TERMINAL is synthesized for orders already in flight. Their venue state is genuinely
            // unknown — a fabricated terminal here would tell the platform it is flat while IB may
            // hold live exposure. They are NAMED instead, so an operator has the order client id list to take
            // to TWS, and the platform-level answer to an unknown venue state is the reconcile pass. A cancel
            // written that IB had not answered is told so: OUTCOME UNKNOWN, non-terminal (decision 0303).
            let unanswered: Vec<Event> = mapper
                .take_unanswered_cancels()
                .into_iter()
                .map(|key| {
                    let unknown = RefusalIbkrOrder::CancelStreamDied { words: reason.to_string() };
                    cancel_refused(key, unknown.refusal(), unknown)
                })
                .collect();
            let live_ids = mapper.live_order_client_ids();
            let live: Vec<&str> = live_ids.iter().map(OrderClientId::as_str).collect();
            tracing::error!(
                %reason,
                live_orders = live.len(),
                order_client_ids = ?live,
                "ibkr: ORDER-UPDATE STREAM DEAD — this connection will accept NO further orders. \
                 Nothing reconnects it: the socket backend has no reconnect and this is its terminal \
                 state (its host rebuilds the whole connection). The orders named above were in \
                 flight and their venue state is UNKNOWN — check them in TWS; a rebuilt connection \
                 learns the ones still resting, and a reconcile pass finds the rest."
            );
            mapper.ids_mut().mark_stream_dead(&reason);
            unanswered
        }
        IbkrInbound::StreamResync => {
            // Reconnect resync (Task 10): IB does not replay open orders/executions on its own, so
            // re-request the open-order snapshot; each row lands back here as `IbkrInbound::OpenOrder`
            // and rebuilds the order client id⇄orderId map via `rebind_open_order`.
            transport.request_open_orders();
            // …and the day's EXECUTIONS, which the open-order snapshot structurally cannot cover: a
            // filled order is not an open order. A socket blip between an execDetails and its
            // commissionReport is the dominant way a fill strands unemitted (`event_mapper` module
            // doc trap 5), and a blip that swallows an execDetails outright loses the fill even
            // more completely — both are recovered here, at the exact moment the loss happened,
            // with the REAL commission rather than a fabricated one. Unconditional: the replay is
            // idempotent (the mapper's `emitted` index drops re-delivered halves, and
            // `vike_execution::Engine`'s `seen_trade_ids` dedups downstream), and the bridge
            // cannot know what the blip swallowed — `pending` being empty is not evidence of
            // nothing missing, since a lost execDetails leaves no trace at all.
            transport.request_executions();
            vec![]
        }
        IbkrInbound::OpenOrder { order_id, order_ref, venue_order_id } => {
            // Forward any synthesized OrderAccepted: a mid-flight order whose accept was lost in the
            // socket blip is unstuck here (no-order-vanishes), under the row's own id (the Client Portal's).
            // External orders return empty.
            mapper.rebind_open_order_ref(order_id, &order_ref, venue_order_id.as_deref())
        }
        IbkrInbound::VenueOrder(row) => {
            // One row of the VENUE's open orders (`reqAllOpenOrders`, or an `openOrder` update). It
            // answers for EVERY client of the login: an order made by hand in TWS (client id 0, no
            // orderRef), another API client's, another account's. Only an order THIS client placed is
            // bound; anything else changes nothing (review of W14b, finding 1).
            let ours = match transport.ownership() {
                Some(own) => own.owns(&row),
                // A transport that cannot say whose orders are whose binds nothing from the venue.
                None => false,
            };
            mapper.note_row(ours, !row.order_ref.is_empty(), is_undecoded_tagged(&row));
            if !ours {
                tracing::debug!(
                    order_id = row.order_id,
                    client_id = row.client_id,
                    "ibkr: open-order row of another client, account or of TWS — not ours, ignored"
                );
                return vec![];
            }
            mapper.on_venue_order(&row)
        }
        IbkrInbound::Connected => {
            // A fresh connection: LEARN the venue. IB replays nothing on its own, so the open orders
            // are asked for now (this connection's id map is empty); the executions are asked for when
            // THEIR rows have all arrived (`SnapshotEnd`), because a replayed execution only resolves
            // to an order that is already bound.
            mapper.begin_learning();
            transport.request_open_orders();
            vec![]
        }
        IbkrInbound::SnapshotEnd { snapshot, complete } => {
            match mapper.snapshot_ended(snapshot, complete) {
                LearnStep::Ignore => {}
                LearnStep::RequestExecutions => {
                    // Held back while the host has not handed the client over (the loop asks for it then).
                    if mapper.executions_due() {
                        transport.request_executions();
                    }
                }
                LearnStep::Done => {
                    let stats = mapper.learn_stats();
                    tracing::info!(
                        rows = stats.rows,
                        ours = stats.ours,
                        foreign_with_ref = stats.foreign_with_ref,
                        undecoded_with_ref = stats.undecoded_with_ref,
                        bound = ?stats.bound,
                        "ibkr: the venue's open orders and the day's executions are learned; this \
                         connection can manage the orders it placed before (`bound`)"
                    );
                }
                LearnStep::Suspicious => {
                    let stats = mapper.learn_stats();
                    tracing::error!(
                        rows = stats.rows,
                        ours = stats.ours,
                        foreign_with_ref = stats.foreign_with_ref,
                        undecoded_with_ref = stats.undecoded_with_ref,
                        "ibkr: the venue returned open orders, NONE attributed to this client, and \
                         some carry an orderRef AND no decoded client id or account at all: that is \
                         what a decoder that did not attribute our own orders looks like. The \
                         connection is NOT learned and the link is NOT announced up (it is tried \
                         again a few times); orders this client placed before cannot be managed \
                         here, check them in TWS"
                    );
                }
                LearnStep::Failed => tracing::error!(
                    ?snapshot,
                    "ibkr: the venue's {} request FAILED or timed out — orders this client placed \
                     before this connection can be neither cancelled nor followed here; check them \
                     in TWS",
                    match snapshot {
                        SnapshotRequest::OpenOrders => "open-order",
                        SnapshotRequest::Executions => "execution",
                    }
                ),
            }
            vec![]
        }
    }
}
