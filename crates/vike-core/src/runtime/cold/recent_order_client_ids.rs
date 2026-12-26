//! COLD: whole, no hot half: built once at the core's assembly, asked once per id a caller names itself (an id the
//! core mints never asks it) and carried once per `Snapshot`.
//!
//! **The late-retry memory (decision 0270, D7): order client ids this node saw before its last restart.**
//!
//! Built ONCE at boot (`crate::replay`'s restore hands it in as `CoreConfig::recent_order_client_ids`), never written while the
//! process runs (the engine registries, which never evict, cover the ids this process sees), consulted by every door
//! that takes a caller's explicit id, and carried WHOLE into every `Snapshot`. The carried form is the journal's:
//! `(order client id, created_ms)` pairs.
//!
//! **A `Snapshot` also carries the ids of the ENDED orders its engines leave out** (`Engine::journal_snapshot`
//! keeps a registry bounded by what is live; `CoreThread::write_snap`'s `note_left_out`): the
//! engine registry is no longer where the next boot finds them, so they ride here, those created within
//! [`RECENT_ORDER_CLIENT_ID_WINDOW_MS`] of the `Snapshot`'s clock (the span the boot keeps of the memory anyway), under the cap.
//!
//! ⚠ **The carried pairs are pruned at boot only, never in the running process or at a `Snapshot`.** A replay core refolding
//! from a `Snapshot` this process wrote must refuse exactly what this process refused; a `Snapshot` trimmed by its own clock
//! would let the replay accept a retry the live core refused (an id that aged past the window between the boot and the
//! `Snapshot`). The [`RECENT_ORDER_CLIENT_ID_CAP`] bounds it either way. The one such residual left: a retry, in the tail after a
//! `Snapshot`, of an ended order's id older than the window at that `Snapshot` (the live core still finds it in its registry,
//! a replay core from the `Snapshot` does not), the very retry the next boot would accept too.
//!
//! **By key, never by text or a hash** (decision 0317 as amended 2026-12-02): the memory holds its ids' keys under the
//! core's ONE session table, sorted, so a door's id is parsed once and found by a binary search.

use std::sync::Arc;

use vike_execution::OrderKeyList;
use vike_model::OrderClientId;
use vike_model::orders::client_id::{OrderIdKey, OrderSessions};

/// An id is remembered for this long after its order's `created_ms`: the same 24 h span IBKR Client Portal's `cOID`
/// must be unique for. A constant, not a setting.
pub(crate) const RECENT_ORDER_CLIENT_ID_WINDOW_MS: i64 = vike_model::MS_PER_DAY;

/// At most this many ids are carried, the newest kept. A constant, not a setting.
pub(crate) const RECENT_ORDER_CLIENT_ID_CAP: usize = 65_536;

/// Prune the carried pairs in place: drop ids created before `now_ms - RECENT_ORDER_CLIENT_ID_WINDOW_MS`, keep ONE pair per id
/// (its newest `created_ms`), then keep the newest [`RECENT_ORDER_CLIENT_ID_CAP`]. The result is sorted by `(created_ms, id)`,
/// so the same input always carries the same bytes. The boot restore's one call
/// (`crates/vike-core/src/replay/boot.rs`'s `boot_memory`) runs it at the restore's own clock read.
///
/// How often: once per boot (`boot_memory`).
pub(crate) fn prune_carried(carried: &mut Vec<(OrderClientId, i64)>, now_ms: i64) {
    let floor = now_ms.saturating_sub(RECENT_ORDER_CLIENT_ID_WINDOW_MS);
    carried.retain(|(_, at)| *at >= floor);
    sort_and_cap(carried);
}

/// One pair per id (its newest), the newest [`RECENT_ORDER_CLIENT_ID_CAP`], sorted by `(created_ms, id)`.
///
/// How often: once per memory built, once per boot's prune, and once per `Snapshot` that carries ids its engines left
/// out.
fn sort_and_cap(carried: &mut Vec<(OrderClientId, i64)>) {
    // Newest first per id, so `dedup_by` keeps each id's newest pair.
    carried.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    carried.dedup_by(|later, kept| later.0 == kept.0);
    carried.sort_unstable_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    if carried.len() > RECENT_ORDER_CLIENT_ID_CAP {
        carried.drain(..carried.len() - RECENT_ORDER_CLIENT_ID_CAP);
    }
}

/// The memory a core holds: the carried pairs (for the next `Snapshot`) and their keys for the doors' consult.
#[derive(Debug, Default)]
pub(crate) struct RecentOrderClientIds {
    carried: Vec<(OrderClientId, i64)>,
    /// The carried ids' keys under the core's one session table, sorted (a binary search), compiled once in
    /// vike-execution.
    keys: OrderKeyList,
}

impl RecentOrderClientIds {
    /// The memory of `carried` as boot handed it (the restore prunes it to the window with its own clock read; the
    /// core reads none here, so a replay core stays clock-free). Sorted and capped, never trimmed by time. Each id is
    /// parsed once, under the core's `sessions` (`assemble_core`'s), where the memory enters.
    ///
    /// How often: once per core assembled.
    pub(crate) fn new(
        mut carried: Vec<(OrderClientId, i64)>,
        sessions: Arc<OrderSessions>,
    ) -> RecentOrderClientIds {
        sort_and_cap(&mut carried);
        let keys = OrderKeyList::parsed(&sessions, &carried);
        RecentOrderClientIds { carried, keys }
    }

    /// Whether the id keyed `key` (under the core's one session table) was used by an order before this node's last
    /// restart, within the window: one binary search, no text.
    ///
    /// How often: once per id a caller names itself, where it enters (a submit's or a batch leg's explicit id, a
    /// list's, a group's key probe); never for an id the core mints.
    pub(crate) fn contains_key(&self, key: OrderIdKey) -> bool {
        self.keys.contains(key)
    }

    /// The pairs to carry into a `Snapshot`: all of them, exactly as boot handed them (see the module doc's ⚠). No
    /// allocation; empty, so no key on the wire, on a core given none.
    ///
    /// How often: once per `Snapshot` written whose engines left no ended order out.
    pub(crate) fn carried(&self) -> &[(OrderClientId, i64)] {
        &self.carried
    }

    /// [`Self::carried`] with `left_out`, the ids of the ended orders the `Snapshot`'s engines left out (`write_snap`):
    /// one pair per id, the newest [`RECENT_ORDER_CLIENT_ID_CAP`], sorted. The carried pairs are never trimmed by time.
    ///
    /// How often: once per `Snapshot` written whose engines left ended orders out.
    pub(crate) fn carried_with(
        &self,
        mut left_out: Vec<(OrderClientId, i64)>,
    ) -> Vec<(OrderClientId, i64)> {
        left_out.extend_from_slice(&self.carried);
        sort_and_cap(&mut left_out);
        left_out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_keeps_the_window_one_pair_per_id_and_the_newest_cap() {
        let now = 10 * RECENT_ORDER_CLIENT_ID_WINDOW_MS;
        let mut v: Vec<(OrderClientId, i64)> = vec![
            ("old".into(), now - RECENT_ORDER_CLIENT_ID_WINDOW_MS - 1),
            ("b".into(), now - 5),
            ("a".into(), now - 9),
            ("b".into(), now - 7),
            ("edge".into(), now - RECENT_ORDER_CLIENT_ID_WINDOW_MS),
        ];
        prune_carried(&mut v, now);
        let want =
            [("edge", now - RECENT_ORDER_CLIENT_ID_WINDOW_MS), ("a", now - 9), ("b", now - 5)];
        assert_eq!(v.iter().map(|(i, t)| (i.as_str(), *t)).collect::<Vec<_>>(), want);

        let mut many: Vec<(OrderClientId, i64)> = (0..RECENT_ORDER_CLIENT_ID_CAP as i64 + 3)
            .map(|i| (format!("c{i}").into(), now - i))
            .collect();
        prune_carried(&mut many, now);
        assert_eq!(many.len(), RECENT_ORDER_CLIENT_ID_CAP);
        assert!(!many.iter().any(|(id, _)| id == "c65538"), "the oldest goes first");
        assert!(many.iter().any(|(id, _)| id == "c0"));

        let sessions = Arc::<OrderSessions>::default();
        let memory = RecentOrderClientIds::new(v, Arc::clone(&sessions));
        let held = |id: &str| memory.contains_key(sessions.parse(id));
        assert!(held("a") && !held("old"));
        let carried: Vec<&str> = memory.carried().iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(carried, ["edge", "a", "b"], "carried whole, oldest first, whatever the clock");
    }
}
