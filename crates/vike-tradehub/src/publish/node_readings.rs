//! What the publisher reads off the node itself and stamps onto every frame (`NodeReadings`'s readings).

use super::projection::project_log_lines;
use super::*;
use crate::refusals::NoteTradehubBalanceHold;

/// A span as whole milliseconds, saturating (a `u64` of them is half a billion years).
fn millis(span: Duration) -> u64 {
    u64::try_from(span.as_millis()).unwrap_or(u64::MAX)
}

impl NodeReadings {
    /// The accounts whose venue balance the node holds back (`venue_backend::gateway::balance_gate`) among the route keys
    /// `running` accepts, in route-key order: the hold of an account whose engine does not run is history. Each says
    /// its note's code (`says`); the gate's words stay home (protocol 6), a hold the catalog cannot say crossing as
    /// those words under `NoteTradehubBalanceHold::Said`.
    fn balance_held(&self, running: impl Fn(AccountRef) -> bool) -> Vec<BalanceWithheldWire> {
        let Some(source) = self.readiness.get() else { return Vec::new() };
        source
            .balance_held()
            .into_iter()
            .filter(|(route_key, _)| running(*route_key))
            .map(|(route_key, held)| BalanceWithheldWire {
                route_key: route_key.into(),
                says: held.says.or_else(|| {
                    NoteTradehubBalanceHold::Said { words: held.words }
                        .checked_error()
                        .map(vike_errors::KeptError::from)
                }),
            })
            .collect()
    }

    /// The hub links as they stand ([`LinkReading`]).
    pub(super) fn read_links(&self) -> LinkReading {
        let Some(source) = self.link_health.get() else { return LinkReading::default() };
        LinkReading {
            trade: source.trade_link_down(),
            price: source.price_link_down(),
            path: source.venue_link_down(),
            path_up: source.venue_path_up(),
        }
    }

    /// **What a subscriber must hear about as soon as it moves**, though nothing folded: who is down, whether for good,
    /// and how long in steps of [`LINK_AGE_STEP_MS`]. Compared by the publisher thread with the last frame's.
    pub(super) fn link_mark(&self) -> LinkMark {
        self.read_links().mark()
    }

    /// Stamp each `adapter failed`, `venue unreachable` and `no grid` row with the cause the lease registry kept: each word
    /// covers several (the second the gatewayhub's "IBKR gateway not logged in yet" of a parked start, owner ruling
    /// 2026-11-16), and the one behind this row is the last refused start's. A row with another block (or none) is not
    /// that start's: read off the row's typed block, never its words.
    fn stamp_start_refusals(&self, wire: &mut CoreSnapshotWire) {
        use vike_model::ArmingBlock::{AdapterFailed, NoGrid, VenueUnreachable};
        let Some(source) = self.readiness.get() else { return };
        for row in wire
            .not_running
            .iter_mut()
            .filter(|row| matches!(row.block_word, Some(AdapterFailed | VenueUnreachable | NoGrid)))
        {
            // The row's key: the registry keeps the cause under the account's (one this build cannot name has none).
            let refusal = match &row.route_key {
                AccountNamed::Known(key) => source.start_refusal(*key),
                AccountNamed::Unknown { .. } => None,
            };
            // The refusal's twin alone crosses (protocol 6): another party's words (the gatewayhub's, a bridge's) as the
            // lease's sentence, `RequestFailed`.
            row.detail_error = refusal.and_then(|refusal| {
                refusal.error.or_else(|| {
                    crate::refusals::RefusalTradehubAdapterStart::RequestFailed {
                        error: refusal.words,
                    }
                    .checked_error()
                    .map(vike_errors::KeptError::from)
                })
            });
        }
    }

    /// Stamp `wire` (just projected from `snap`) as of `now`, with the hub links as they stand.
    #[cfg(test)]
    pub(super) fn stamp(&self, wire: &mut CoreSnapshotWire, snap: &CoreSnapshot, now: Instant) {
        self.stamp_reading(wire, snap, now, self.read_links());
    }

    /// Stamp `wire` (just projected from `snap`) as of `now`, carrying `links`.
    pub(super) fn stamp_reading(
        &self,
        wire: &mut CoreSnapshotWire,
        snap: &CoreSnapshot,
        now: Instant,
        links: LinkReading,
    ) {
        wire.uptime_ms = Some(millis(now.saturating_duration_since(process_started())));
        let held = self.balance_held(|key| {
            current_venue_blocks(&snap.portfolio.venues).any(|block| block.route_key == key)
        });
        // The link rows are the wire's own, keyed by the account: matched against the frame's blocks' keys.
        let running = |key: &AccountNamed| {
            wire.venues.iter().any(|block| block.route_key.as_ref() == Some(key))
        };
        let LinkReading { mut trade, price, path: mut down, path_up: mut up } = links;
        // The outage of an account whose engine does not run is history.
        down.retain(|link| running(&link.route_key));
        // A stopped account keeps its block, and its lease is over on purpose: no link of its is a loss.
        let leased = |key: &AccountNamed| running(key) && wire.stopped_row(key).is_none();
        trade.retain(|link| leased(&link.route_key));
        up.retain(|key| leased(key));
        wire.balance_withheld = held;
        wire.venue_link_down = down;
        wire.venue_path_up = up;
        wire.trade_link_down = trade;
        wire.price_link_down = price;
        wire.price_dials_up = self.link_health.get().and_then(|source| source.price_dials_up());
        self.stamp_start_refusals(wire);
        // The ONE `exists()` every enforcing client's submit seam asks, over the path they were
        // handed: `trade health`'s reading and an adapter's refusal cannot disagree about the file. A
        // stat per frame (~40/s at most) on the publisher's own thread; never the fold.
        let sentinel = self.halt_path.get().map(PathBuf::as_path);
        wire.halt_sentinel =
            sentinel.map(|path| vike_execution::halt::sentinel_engaged(Some(path)));
        // This process's ERROR and WARN lines; a process `vike_log::init` never ran in says nothing.
        wire.log_lines = vike_log::line_counts::process_line_counts().map(project_log_lines);
        wire.alert_deliveries_failed =
            Some(self.alert_deliveries_failed.get().map_or(0, |n| n.load(Ordering::Relaxed)));
        wire.journal = self
            .journal
            .get()
            .and_then(|cell| *cell.lock().unwrap_or_else(PoisonError::into_inner));
        self.stamp_order_ages(Some(wire), snap, now);
    }

    /// Stamp `age_ms` on every order of `wire` that is not terminal. `wire.orders` is `snap.orders`
    /// projected one for one and in order ([`project`]), which is what lets the two be walked together.
    /// With no `wire` it only notes the first instant each resting order was seen and forgets the ones
    /// that ended: what the publisher does at a publish it frames for nobody ([`run_publisher`]), so an
    /// age still counts from the order's first publish. Either way it keeps each ended order for the door ([`Self::ended`]).
    pub(super) fn stamp_order_ages(
        &self,
        mut wire: Option<&mut CoreSnapshotWire>,
        snap: &CoreSnapshot,
        now: Instant,
    ) {
        let mut first_seen = self.first_seen.lock().unwrap_or_else(PoisonError::into_inner);
        let mut ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        let mut resting: BTreeSet<OrderIdKey> = BTreeSet::new();
        for (at, view) in snap.orders.iter().enumerate() {
            // The row's key, compared as numbers: nothing rendered, nothing allocated for it.
            let key = view.order_client_id;
            if view.status.is_terminal() {
                // One lookup per ended order on the list (an hour of them).
                ended.insert(key, view.status);
                continue;
            }
            resting.insert(key);
            let first = *first_seen.entry(key).or_insert(now);
            if let Some(order) = wire.as_deref_mut().and_then(|w| w.orders.get_mut(at)) {
                order.age_ms = Some(millis(now.saturating_duration_since(first)));
            }
        }
        first_seen.retain(|key, _| resting.contains(key));
    }
}
