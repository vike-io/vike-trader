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
//! core's ONE session table, sorted, so a door's id is parsed once and found by a binary search. The boot hands the
//! keys in (the journal's, read under that table), so the memory parses none. Its ORDER is its ids' texts', so a
//! `Snapshot` carries the bytes it did when the memory held texts: a key's own order is its numbers'.

use std::sync::Arc;

use vike_execution::OrderKeyList;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};

/// An id is remembered for this long after its order's `created_ms`: the same 24 h span IBKR Client Portal's `cOID`
/// must be unique for. A constant, not a setting.
pub(crate) const RECENT_ORDER_CLIENT_ID_WINDOW_MS: i64 = vike_model::MS_PER_DAY;

/// At most this many ids are carried, the newest kept. A constant, not a setting.
pub(crate) const RECENT_ORDER_CLIENT_ID_CAP: usize = 65_536;

/// Prune the carried pairs in place: drop ids created before `now_ms - RECENT_ORDER_CLIENT_ID_WINDOW_MS`, keep ONE pair per id
/// (its newest `created_ms`), then keep the newest [`RECENT_ORDER_CLIENT_ID_CAP`]. The result is sorted by `(created_ms, id)`,
/// so the same input always carries the same bytes. The boot restore's one call
/// (`crates/vike-core/src/replay/boot.rs`'s `boot_memory`) runs it at the restore's own clock read. Each key is
/// `sessions`', which says its text for the order.
///
/// How often: once per boot (`boot_memory`).
pub(crate) fn prune_carried(
    carried: &mut Vec<(OrderIdKey, i64)>,
    now_ms: i64,
    sessions: &dyn OrderSessionsRender,
) {
    let floor = now_ms.saturating_sub(RECENT_ORDER_CLIENT_ID_WINDOW_MS);
    carried.retain(|(_, at)| *at >= floor);
    sort_and_cap(carried, sessions);
}

/// One pair per id (its newest), the newest [`RECENT_ORDER_CLIENT_ID_CAP`], sorted by `(created_ms, id)`: the id's text
/// under `sessions`, the order the memory had when it held texts, so the `Snapshot`'s bytes stay.
///
/// How often: once per memory built, once per boot's prune, and once per `Snapshot` that carries ids its engines left
/// out.
fn sort_and_cap(carried: &mut Vec<(OrderIdKey, i64)>, sessions: &dyn OrderSessionsRender) {
    // Newest first per id, so `dedup_by` keeps each id's newest pair: one key per id under the one table, so any
    // order of the keys groups them.
    carried.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    carried.dedup_by(|later, kept| later.0 == kept.0);
    carried.sort_by_cached_key(|&(key, at)| (at, sessions.render(key)));
    if carried.len() > RECENT_ORDER_CLIENT_ID_CAP {
        carried.drain(..carried.len() - RECENT_ORDER_CLIENT_ID_CAP);
    }
}

/// The memory a core holds: the carried pairs (for the next `Snapshot`) and their keys for the doors' consult.
#[derive(Debug)]
pub(crate) struct RecentOrderClientIds {
    carried: Vec<(OrderIdKey, i64)>,
    /// The carried ids' keys under the core's one session table, sorted (a binary search), compiled once in
    /// vike-execution.
    keys: OrderKeyList,
    /// The core's one session table, which says each key's text for the carried order ([`sort_and_cap`]).
    sessions: Arc<dyn OrderSessionsRender>,
}

impl RecentOrderClientIds {
    /// The memory of `carried` as boot handed it (the restore prunes it to the window with its own clock read; the
    /// core reads none here, so a replay core stays clock-free). Sorted and capped, never trimmed by time. Each key is
    /// the core's `sessions`' (`assemble_core`'s: the table the boot read the journal under), so nothing is parsed.
    ///
    /// How often: once per core assembled.
    pub(crate) fn new(
        mut carried: Vec<(OrderIdKey, i64)>,
        sessions: Arc<dyn OrderSessionsRender>,
    ) -> RecentOrderClientIds {
        sort_and_cap(&mut carried, &sessions);
        let keys = carried.iter().map(|&(key, _)| key).collect();
        RecentOrderClientIds { carried, keys, sessions }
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
    pub(crate) fn carried(&self) -> &[(OrderIdKey, i64)] {
        &self.carried
    }

    /// [`Self::carried`] with `left_out`, the ids of the ended orders the `Snapshot`'s engines left out (`write_snap`):
    /// one pair per id, the newest [`RECENT_ORDER_CLIENT_ID_CAP`], sorted. The carried pairs are never trimmed by time.
    ///
    /// How often: once per `Snapshot` written whose engines left ended orders out.
    pub(crate) fn carried_with(
        &self,
        mut left_out: Vec<(OrderIdKey, i64)>,
    ) -> Vec<(OrderIdKey, i64)> {
        left_out.extend_from_slice(&self.carried);
        sort_and_cap(&mut left_out, &self.sessions);
        left_out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_keeps_the_window_one_pair_per_id_and_the_newest_cap() {
        let now = 10 * RECENT_ORDER_CLIENT_ID_WINDOW_MS;
        let sessions = Arc::<vike_order_sessions::OrderSessions>::default();
        let key = |id: &str| sessions.parse(id);
        let text = |key: OrderIdKey| sessions.render(key).as_str().to_owned();
        let mut v: Vec<(OrderIdKey, i64)> = vec![
            (key("old"), now - RECENT_ORDER_CLIENT_ID_WINDOW_MS - 1),
            (key("b"), now - 5),
            (key("a"), now - 9),
            (key("b"), now - 7),
            (key("edge"), now - RECENT_ORDER_CLIENT_ID_WINDOW_MS),
        ];
        prune_carried(&mut v, now, &sessions);
        let want =
            [("edge", now - RECENT_ORDER_CLIENT_ID_WINDOW_MS), ("a", now - 9), ("b", now - 5)];
        let pairs: Vec<(String, i64)> = v.iter().map(|&(k, t)| (text(k), t)).collect();
        assert_eq!(pairs, want.map(|(i, t)| (i.to_owned(), t)));

        let mut many: Vec<(OrderIdKey, i64)> = (0..RECENT_ORDER_CLIENT_ID_CAP as i64 + 3)
            .map(|i| (key(&format!("c{i}")), now - i))
            .collect();
        prune_carried(&mut many, now, &sessions);
        assert_eq!(many.len(), RECENT_ORDER_CLIENT_ID_CAP);
        assert!(!many.iter().any(|&(id, _)| text(id) == "c65538"), "the oldest goes first");
        assert!(many.iter().any(|&(id, _)| text(id) == "c0"));

        let memory = RecentOrderClientIds::new(v, sessions.clone());
        let held = |id: &str| memory.contains_key(key(id));
        assert!(held("a") && !held("old"));
        let carried: Vec<String> = memory.carried().iter().map(|&(id, _)| text(id)).collect();
        assert_eq!(carried, ["edge", "a", "b"], "carried whole, oldest first, whatever the clock");
    }

    /// **The memory keeps its texts' order, never its keys'**: one created-at tie between two ids whose keys sort the
    /// other way round from their texts (the later-interned text first) carries in the texts' order, as the memory did
    /// when it held texts, so the `Snapshot`'s bytes stay.
    #[test]
    fn a_tie_carries_in_the_texts_order_not_the_keys() {
        let sessions = Arc::<vike_order_sessions::OrderSessions>::default();
        // interned first, so its key sorts first; its text sorts last
        let zed = sessions.parse("zed-order");
        let abc = sessions.parse("abc-order");
        assert!(zed < abc, "the keys sort by arrival");
        let memory = RecentOrderClientIds::new(vec![(zed, 7), (abc, 7)], sessions.clone());
        let carried: Vec<String> = memory
            .carried()
            .iter()
            .map(|&(id, _)| sessions.render(id).as_str().to_owned())
            .collect();
        assert_eq!(carried, ["abc-order", "zed-order"]);
    }
}
