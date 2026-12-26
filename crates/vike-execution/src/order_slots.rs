//! **The live core's sets and stamps of orders by NUMBER** ([`OrderCoreId`], plan D's N4′; the owner, 2026-12-02: no
//! hash of an order's identity anywhere in the core): per slot of the core's [`crate::OrderSlab`], the generation of
//! the order held there, so a find is one array index and one compare, and a slot a later order reuses (its
//! generation moved on) never answers for the earlier one.
//!
//! Each method is compiled in this crate: a std set monomorphised in the crate that builds the core moved the
//! simulator's idle bar in the bench binary both share (plan D's N5, +9 instructions a bar with no order), so the core
//! calls the one copy here; a `retain` takes its test as a `dyn` closure for the same reason. Iterating one is in slot
//! order, which decides nothing (`crate::OrderSlab`'s rule): a caller sorts or does not depend on the order.

use vike_model::orders::client_id::{OrderIdKey, OrderSessions};
use vike_model::{OrderClientId, OrderRequest};

use crate::OrderCoreId;

/// No order at a slot: a generation starts at 1 (`crate::OrderSlab`).
const EMPTY: u32 = 0;

/// A set of orders by number.
#[derive(Debug, Default, Clone)]
pub struct OrderSlotSet {
    /// Per slot, the generation of the order held there ([`EMPTY`]: none).
    gens: Vec<u32>,
    /// How many slots hold an order.
    len: usize,
}

impl OrderSlotSet {
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn contains(&self, id: OrderCoreId) -> bool {
        self.gens.get(id.index()) == Some(&id.generation())
    }

    /// Hold `id`: `true` when it was not held. A slot still holding an earlier order of that slot (one freed since)
    /// holds this one instead.
    pub fn insert(&mut self, id: OrderCoreId) -> bool {
        let at = id.index();
        if self.gens.len() <= at {
            self.gens.resize(at + 1, EMPTY);
        }
        let held = std::mem::replace(&mut self.gens[at], id.generation());
        if held == EMPTY {
            self.len += 1;
        }
        held != id.generation()
    }

    /// Stop holding `id`: `true` when it was held.
    pub fn remove(&mut self, id: OrderCoreId) -> bool {
        match self.gens.get_mut(id.index()) {
            Some(g) if *g == id.generation() => {
                *g = EMPTY;
                self.len -= 1;
                true
            }
            _ => false,
        }
    }

    pub fn clear(&mut self) {
        self.gens.clear();
        self.len = 0;
    }

    /// Every order held, in slot order (the module doc).
    pub fn ids(&self) -> Vec<OrderCoreId> {
        held(&self.gens, |&g| g)
    }

    /// Keep only the orders `keep` answers `true` for.
    pub fn retain(&mut self, keep: &mut dyn FnMut(OrderCoreId) -> bool) {
        for (slot, g) in self.gens.iter_mut().enumerate() {
            if *g != EMPTY && !keep(OrderCoreId::new(slot as u32, *g)) {
                *g = EMPTY;
                self.len -= 1;
            }
        }
    }
}

/// When each order was last stamped (a confirm sent, in ms), by number.
#[derive(Debug, Default, Clone)]
pub struct OrderSlotTimes {
    /// Per slot, the generation of the order stamped there ([`EMPTY`]: none) and its stamp.
    at: Vec<(u32, i64)>,
    len: usize,
}

impl OrderSlotTimes {
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn contains_key(&self, id: OrderCoreId) -> bool {
        self.get(id).is_some()
    }

    pub fn get(&self, id: OrderCoreId) -> Option<i64> {
        self.at.get(id.index()).filter(|(g, _)| *g == id.generation()).map(|&(_, ms)| ms)
    }

    /// Stamp `id` at `ms`: its previous stamp, if it had one (an earlier order of its slot's is no stamp of its).
    pub fn insert(&mut self, id: OrderCoreId, ms: i64) -> Option<i64> {
        let at = id.index();
        if self.at.len() <= at {
            self.at.resize(at + 1, (EMPTY, 0));
        }
        let (g, was) = std::mem::replace(&mut self.at[at], (id.generation(), ms));
        if g == EMPTY {
            self.len += 1;
        }
        (g == id.generation()).then_some(was)
    }

    pub fn remove(&mut self, id: OrderCoreId) -> Option<i64> {
        match self.at.get_mut(id.index()) {
            Some(slot) if slot.0 == id.generation() => {
                let ms = slot.1;
                *slot = (EMPTY, 0);
                self.len -= 1;
                Some(ms)
            }
            _ => None,
        }
    }

    pub fn clear(&mut self) {
        self.at.clear();
        self.len = 0;
    }

    /// Every order stamped, in slot order (the module doc).
    pub fn ids(&self) -> Vec<OrderCoreId> {
        held(&self.at, |&(g, _)| g)
    }

    /// Keep only the stamps of the orders `keep` answers `true` for.
    pub fn retain(&mut self, keep: &mut dyn FnMut(OrderCoreId) -> bool) {
        for (slot, s) in self.at.iter_mut().enumerate() {
            if s.0 != EMPTY && !keep(OrderCoreId::new(slot as u32, s.0)) {
                *s = (EMPTY, 0);
                self.len -= 1;
            }
        }
    }
}

/// Requests by number, in the order they were filed (the core's HELD legs, never sent, and its legs' sizes): a short
/// list of the few orders a group holds back, found by a walk of numbers, so neither a hash nor a text is read. A
/// re-insert keeps its place and a removal shifts the rest up, as the `IndexMap` it replaced did.
#[derive(Debug, Default, Clone)]
pub struct OrderSlotRequests(Vec<(OrderCoreId, OrderRequest)>);

impl OrderSlotRequests {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn contains_key(&self, id: OrderCoreId) -> bool {
        self.0.iter().any(|(i, _)| *i == id)
    }

    pub fn get(&self, id: OrderCoreId) -> Option<&OrderRequest> {
        self.0.iter().find(|(i, _)| *i == id).map(|(_, r)| r)
    }

    pub fn get_mut(&mut self, id: OrderCoreId) -> Option<&mut OrderRequest> {
        self.0.iter_mut().find(|(i, _)| *i == id).map(|(_, r)| r)
    }

    /// File `request` under `id`: in its place when `id` is held (the request it held handed back), else last.
    pub fn insert(&mut self, id: OrderCoreId, request: OrderRequest) -> Option<OrderRequest> {
        match self.0.iter_mut().find(|(i, _)| *i == id) {
            Some((_, held)) => Some(std::mem::replace(held, request)),
            None => {
                self.0.push((id, request));
                None
            }
        }
    }

    /// Take `id`'s request out, the rest keeping their order.
    pub fn shift_remove(&mut self, id: OrderCoreId) -> Option<OrderRequest> {
        let at = self.0.iter().position(|(i, _)| *i == id)?;
        Some(self.0.remove(at).1)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Every request with its number, in the order filed.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (OrderCoreId, &OrderRequest)> {
        self.0.iter().map(|(i, r)| (*i, r))
    }
}

/// Values by number, in the order they were filed: the core's few orders it holds itself (an order held for its
/// release, an emulated parent, a restored order not proven yet) and what it says of them. A short list found by a
/// walk of numbers, as [`OrderSlotRequests`] is; generic over the value, which only the core names.
#[derive(Debug, Clone)]
pub struct OrderSlotList<V>(Vec<(OrderCoreId, V)>);

impl<V> Default for OrderSlotList<V> {
    fn default() -> Self {
        OrderSlotList(Vec::new())
    }
}

impl<V> OrderSlotList<V> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn contains_key(&self, id: OrderCoreId) -> bool {
        self.0.iter().any(|(i, _)| *i == id)
    }

    pub fn get(&self, id: OrderCoreId) -> Option<&V> {
        self.0.iter().find(|(i, _)| *i == id).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, id: OrderCoreId) -> Option<&mut V> {
        self.0.iter_mut().find(|(i, _)| *i == id).map(|(_, v)| v)
    }

    /// File `value` under `id`: in its place when `id` is held (the value it held handed back), else last.
    pub fn insert(&mut self, id: OrderCoreId, value: V) -> Option<V> {
        match self.0.iter_mut().find(|(i, _)| *i == id) {
            Some((_, held)) => Some(std::mem::replace(held, value)),
            None => {
                self.0.push((id, value));
                None
            }
        }
    }

    /// Take `id`'s value out, the rest keeping their order.
    pub fn shift_remove(&mut self, id: OrderCoreId) -> Option<V> {
        let at = self.0.iter().position(|(i, _)| *i == id)?;
        Some(self.0.remove(at).1)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Every value with its number, in the order filed.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (OrderCoreId, &V)> {
        self.0.iter().map(|(i, v)| (*i, v))
    }

    /// Every value, in the order filed.
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> {
        self.0.iter().map(|(_, v)| v)
    }

    /// Keep only the values `keep` answers `true` for, in order.
    pub fn retain(&mut self, mut keep: impl FnMut(OrderCoreId, &mut V) -> bool) {
        self.0.retain_mut(|(i, v)| keep(*i, v));
    }
}

/// Order client ids by KEY, sorted (the core's late-retry memory): each id parsed once under the core's session table
/// where the list is built, a door's id parsed once and found by a binary search. Never a hash, never a text compare.
#[derive(Debug, Default, Clone)]
pub struct OrderKeyList(Vec<OrderIdKey>);

impl OrderKeyList {
    /// The keys of `ids` (each pair's id, its time ignored) under `sessions`, sorted.
    pub fn parsed(sessions: &OrderSessions, ids: &[(OrderClientId, i64)]) -> OrderKeyList {
        let mut keys = Vec::with_capacity(ids.len());
        for (id, _) in ids {
            keys.push(sessions.parse(id.as_str()));
        }
        keys.sort_unstable();
        OrderKeyList(keys)
    }

    /// Whether `key` (under the table the list was built under) is held: one binary search.
    pub fn contains(&self, key: OrderIdKey) -> bool {
        self.0.binary_search(&key).is_ok()
    }
}

/// Values by KEY, sorted by key (the core's conditional arms and what it keeps beside them: an arm's route, a restored
/// stop's hold, a spent operator's id): a short sorted list of `(key, value)`, found by a binary search. Never a hash,
/// never a text compare. A walk goes in key order, which is the process's own (a session row's number): a caller that
/// writes or says what it walks in an order sorts by text.
#[derive(Debug, Clone)]
pub struct OrderKeyMap<V>(Vec<(OrderIdKey, V)>);

impl<V> Default for OrderKeyMap<V> {
    fn default() -> Self {
        OrderKeyMap(Vec::new())
    }
}

impl<V> OrderKeyMap<V> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Where `key` sits (`Err`: where it would go).
    fn find(&self, key: OrderIdKey) -> Result<usize, usize> {
        self.0.binary_search_by(|(k, _)| k.cmp(&key))
    }

    pub fn contains_key(&self, key: OrderIdKey) -> bool {
        self.find(key).is_ok()
    }

    pub fn get(&self, key: OrderIdKey) -> Option<&V> {
        self.find(key).ok().map(|at| &self.0[at].1)
    }

    pub fn get_mut(&mut self, key: OrderIdKey) -> Option<&mut V> {
        self.find(key).ok().map(|at| &mut self.0[at].1)
    }

    /// File `value` under `key`: the value it held handed back.
    pub fn insert(&mut self, key: OrderIdKey, value: V) -> Option<V> {
        match self.find(key) {
            Ok(at) => Some(std::mem::replace(&mut self.0[at].1, value)),
            Err(at) => {
                self.0.insert(at, (key, value));
                None
            }
        }
    }

    /// File `value` under `key` unless `key` holds one already (that one is kept).
    pub fn insert_absent(&mut self, key: OrderIdKey, value: V) {
        if let Err(at) = self.find(key) {
            self.0.insert(at, (key, value));
        }
    }

    pub fn remove(&mut self, key: OrderIdKey) -> Option<V> {
        let at = self.find(key).ok()?;
        Some(self.0.remove(at).1)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Every key with its value, in key order (the type's doc).
    pub fn iter(&self) -> impl Iterator<Item = (OrderIdKey, &V)> {
        self.0.iter().map(|(k, v)| (*k, v))
    }

    /// Every key, in key order (the type's doc).
    pub fn keys(&self) -> impl Iterator<Item = OrderIdKey> + '_ {
        self.0.iter().map(|(k, _)| *k)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.0.iter().map(|(_, v)| v)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.0.iter_mut().map(|(_, v)| v)
    }

    /// Keep only the values `keep` answers `true` for.
    pub fn retain(&mut self, mut keep: impl FnMut(OrderIdKey, &mut V) -> bool) {
        self.0.retain_mut(|(k, v)| keep(*k, v));
    }
}

/// Values by KEY, in the order they were filed (the core's restored orders: the ownership file's lines, each keyed once
/// where it loads), each found by one binary search of a sorted key index ([`OrderKeyMap`] of positions), as an
/// `IndexMap` finds it by a hash: never a walk, never a hash (`OrderIdKey` has no `Hash`, decision 0317), never a text
/// compare. A walk goes in the order filed (the file's), which the caller says its notes in.
#[derive(Debug, Clone)]
pub struct OrderKeyEntries<V> {
    entries: Vec<(OrderIdKey, V)>,
    /// Each entry's position in `entries`, by its key.
    at: OrderKeyMap<usize>,
}

impl<V> Default for OrderKeyEntries<V> {
    fn default() -> Self {
        OrderKeyEntries { entries: Vec::new(), at: OrderKeyMap::default() }
    }
}

impl<V> OrderKeyEntries<V> {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn contains_key(&self, key: OrderIdKey) -> bool {
        self.at.contains_key(key)
    }

    pub fn get(&self, key: OrderIdKey) -> Option<&V> {
        self.at.get(key).map(|&at| &self.entries[at].1)
    }

    pub fn get_mut(&mut self, key: OrderIdKey) -> Option<&mut V> {
        let at = *self.at.get(key)?;
        Some(&mut self.entries[at].1)
    }

    /// File `value` under `key`: in its place when `key` is held (the value it held handed back), else last.
    pub fn insert(&mut self, key: OrderIdKey, value: V) -> Option<V> {
        if let Some(held) = self.get_mut(key) {
            return Some(std::mem::replace(held, value));
        }
        self.at.insert(key, self.entries.len());
        self.entries.push((key, value));
        None
    }

    /// Take `key`'s value out, the rest keeping their order (`IndexMap::shift_remove`: the later positions move up).
    pub fn shift_remove(&mut self, key: OrderIdKey) -> Option<V> {
        let at = self.at.remove(key)?;
        for later in self.at.values_mut().filter(|p| **p > at) {
            *later -= 1;
        }
        Some(self.entries.remove(at).1)
    }

    /// Every key with its value, in the order filed.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (OrderIdKey, &V)> {
        self.entries.iter().map(|(k, v)| (*k, v))
    }

    /// Every key, in the order filed.
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = OrderIdKey> + '_ {
        self.entries.iter().map(|(k, _)| *k)
    }

    /// Every value, in the order filed.
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> {
        self.entries.iter().map(|(_, v)| v)
    }

    pub fn values_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut V> {
        self.entries.iter_mut().map(|(_, v)| v)
    }

    /// Keep only the values `keep` answers `true` for, in order.
    pub fn retain(&mut self, mut keep: impl FnMut(OrderIdKey, &mut V) -> bool) {
        self.entries.retain_mut(|(k, v)| keep(*k, v));
        let mut at: Vec<(OrderIdKey, usize)> =
            self.entries.iter().enumerate().map(|(p, (k, _))| (*k, p)).collect();
        at.sort_unstable_by_key(|&(k, _)| k);
        self.at = OrderKeyMap(at);
    }
}

/// Every key with its value, in the order filed.
impl<V> IntoIterator for OrderKeyEntries<V> {
    type Item = (OrderIdKey, V);
    type IntoIter = std::vec::IntoIter<(OrderIdKey, V)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

/// The orders `slots` hold, `generation` reading each slot's.
fn held<T>(slots: &[T], generation: impl Fn(&T) -> u32) -> Vec<OrderCoreId> {
    let numbered = slots.iter().enumerate().map(|(slot, s)| (slot, generation(s)));
    numbered
        .filter(|&(_, g)| g != EMPTY)
        .map(|(slot, g)| OrderCoreId::new(slot as u32, g))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OrderSlab;

    /// A set and its stamps answer by number: a freed order's slot, reused by a later order, holds the later one only.
    #[test]
    fn a_set_and_its_stamps_answer_by_number_and_a_reused_slot_is_a_new_order() {
        let mut slab = OrderSlab::default();
        let (a, b) = (slab.insert(()), slab.insert(()));
        let mut set = OrderSlotSet::default();
        assert!(set.insert(a) && !set.insert(a) && set.insert(b));
        assert_eq!((set.len(), set.contains(a)), (2, true));
        slab.remove(a);
        let c = slab.insert(());
        assert_eq!(c.index(), a.index(), "the slot is reused");
        assert!(!set.contains(c), "a later order of the slot is not held");
        assert!(set.insert(c) && !set.contains(a), "it takes the slot");
        assert_eq!(set.len(), 2);
        set.retain(&mut |id| id != b);
        assert_eq!(set.ids(), vec![c]);
        assert!(!set.remove(a) && set.remove(c) && set.is_empty());

        let mut times = OrderSlotTimes::default();
        assert_eq!(times.insert(b, 5), None);
        assert_eq!(times.insert(b, 7), Some(5));
        assert_eq!(times.get(b), Some(7));
        assert_eq!(times.insert(c, 9), None);
        times.retain(&mut |id| id != c);
        assert!(times.contains_key(b) && !times.contains_key(c) && times.len() == 1);
        assert_eq!(times.ids(), vec![b]);
        assert_eq!(times.remove(b), Some(7));
        times.insert(c, 1);
        times.clear();
        assert!(times.is_empty() && times.get(c).is_none());
    }

    /// A map by key answers by key whatever the order of its inserts, keeps the first value under `insert_absent`,
    /// and a removal or a `retain` leaves the rest found.
    #[test]
    fn a_map_by_key_answers_by_key_in_key_order() {
        let sessions = OrderSessions::new();
        let [a, b, c] = ["cafef00da2", "cafef00da10", "op-1"].map(|t| sessions.parse(t));
        let mut map = OrderKeyMap::default();
        assert_eq!(map.insert(c, 3), None);
        assert_eq!(map.insert(a, 1), None);
        assert_eq!(map.insert(b, 2), None);
        assert_eq!(map.insert(a, 10), Some(1), "a second insert replaces and hands back");
        map.insert_absent(b, 20);
        assert_eq!((map.get(a), map.get(b), map.get(c)), (Some(&10), Some(&2), Some(&3)));
        let mut keys: Vec<OrderIdKey> = map.keys().collect();
        let walked = keys.clone();
        keys.sort_unstable();
        assert_eq!(walked, keys, "a walk is in key order");
        assert_eq!(map.remove(b), Some(2));
        assert!(!map.contains_key(b) && map.contains_key(a) && map.len() == 2);
        map.retain(|k, v| {
            *v += 1;
            k != c
        });
        assert_eq!(map.iter().collect::<Vec<_>>(), vec![(a, &11)]);
        map.clear();
        assert!(map.is_empty() && map.get(a).is_none());
    }

    /// Entries by key walk in the order filed (not key order), a second insert keeps its place, and a removal keeps
    /// the rest's order.
    #[test]
    fn entries_by_key_walk_in_the_order_filed() {
        let sessions = OrderSessions::new();
        let [a, b, c] = ["op-1", "cafef00da10", "cafef00da2"].map(|t| sessions.parse(t));
        let mut entries = OrderKeyEntries::default();
        for (key, v) in [(c, 3), (a, 1), (b, 2)] {
            assert_eq!(entries.insert(key, v), None);
        }
        assert_eq!(entries.insert(a, 10), Some(1), "in its place, the old value handed back");
        assert_eq!(entries.keys().collect::<Vec<_>>(), vec![c, a, b], "the order filed");
        assert_eq!(entries.shift_remove(c), Some(3));
        assert_eq!(entries.iter().collect::<Vec<_>>(), vec![(a, &10), (b, &2)]);
        assert_eq!(
            (entries.get(a), entries.get(b), entries.get(c)),
            (Some(&10), Some(&2), None),
            "found by key"
        );
        entries.retain(|k, v| {
            *v += 1;
            k != a
        });
        assert!(!entries.contains_key(a) && entries.get(b) == Some(&3) && entries.len() == 1);
        assert_eq!(entries.insert(c, 4), None, "filed after a retain: last, and found");
        assert_eq!((entries.get(b), entries.get(c)), (Some(&3), Some(&4)));
        assert_eq!(entries.keys().collect::<Vec<_>>(), vec![b, c]);
    }
}
