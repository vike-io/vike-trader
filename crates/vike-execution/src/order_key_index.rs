//! **[`OrderKeyIndex`]: a map from an order's KEY to a value, found by an ARRAY INDEX, never a hash** (plan D's N5″-2:
//! the gatewayhub's and its client's stores by key; decision 0317 as amended 2026-12-02). An [`OrderIdKey`] has no
//! `Hash` on purpose, so a store keyed by it outside the core is this: the live registry's key index
//! (`crate::execution_engine::order_registry`'s `KeyIndex`) as a map that owns its values and lets go of what it
//! removes.
//!
//! A few dense WINDOWS of numbers, sorted by their first number (a session's run of mints, a restored session's, the
//! foreign ids'), each slot the first entry filed at that number; each entry its key, its value and the next entry
//! filed at the same number (a group's legs and a replacement's `R<n>` share one, so a chain is one to three long). A
//! find is a binary search over the windows, one index and a walk of the slot's chain comparing keys.
//!
//! **What it holds**: four bytes a slot from a window's first number to its last, holes included. A removal at either
//! end of a window trims its empty slots and an emptied window goes, so a FIFO (a store that forgets its oldest first)
//! holds the numbers between its oldest and its newest key; an entry that outlives many newer ones (an order resting for
//! weeks) keeps its window open back to its number. The registry's own index files positions on the core's path and
//! stays apart: one shared with it would put the core's fold under a change for nothing.

use std::collections::VecDeque;

use vike_model::orders::client_id::OrderIdKey;

/// No entry: an empty slot, the end of a chain.
const NO_ENTRY: u32 = u32::MAX;

/// How far past either end of a window a number may fall and still extend it (empty slots between), else it opens one.
const WINDOW_GAP: u64 = 4096;

/// A run of numbers `[lo, lo + slots.len())` and, at each, the first entry filed at that number.
#[derive(Debug, Clone)]
struct Window {
    lo: u64,
    slots: VecDeque<u32>,
}

impl Window {
    /// How far `number` (at or past `lo`) lies past the window's last slot (0: the next number), `None` when the window
    /// holds it. Never `lo + len`: a key numbered near `u64::MAX` (any text that splits as ours) must not wrap.
    fn past(&self, number: u64) -> Option<u64> {
        (number - self.lo).checked_sub(self.slots.len() as u64)
    }
}

/// One entry: its key, the next entry at its number, its value (`None` on a free entry).
#[derive(Debug, Clone)]
struct Entry<V> {
    key: OrderIdKey,
    next: u32,
    value: Option<V>,
}

/// **A map by order key** (the module doc). Iteration ([`Self::iter`], [`Self::keys`]) is in no particular order: a
/// caller that shows keys to a person renders and sorts them.
#[derive(Debug, Clone)]
pub struct OrderKeyIndex<V> {
    windows: Vec<Window>,
    entries: Vec<Entry<V>>,
    /// The entries a removal freed, for the next insert.
    free: Vec<u32>,
    len: usize,
}

impl<V> Default for OrderKeyIndex<V> {
    fn default() -> Self {
        OrderKeyIndex { windows: Vec::new(), entries: Vec::new(), free: Vec::new(), len: 0 }
    }
}

impl<V> OrderKeyIndex<V> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The window holding `number`, if any.
    fn window(&self, number: u64) -> Option<usize> {
        let w = self.windows.partition_point(|w| w.lo <= number).checked_sub(1)?;
        self.windows[w].past(number).is_none().then_some(w)
    }

    /// The entry filed under `key`, with the entry before it in its chain (`NO_ENTRY`: it heads the slot).
    fn find(&self, key: OrderIdKey) -> Option<(usize, u32, u32)> {
        let w = self.window(key.number())?;
        let window = &self.windows[w];
        let mut prev = NO_ENTRY;
        let mut at = window.slots[(key.number() - window.lo) as usize];
        while at != NO_ENTRY {
            let entry = &self.entries[at as usize];
            if entry.key == key {
                return Some((w, prev, at));
            }
            prev = at;
            at = entry.next;
        }
        None
    }

    pub fn contains_key(&self, key: OrderIdKey) -> bool {
        self.find(key).is_some()
    }

    pub fn get(&self, key: OrderIdKey) -> Option<&V> {
        let (_, _, at) = self.find(key)?;
        self.entries[at as usize].value.as_ref()
    }

    pub fn get_mut(&mut self, key: OrderIdKey) -> Option<&mut V> {
        let (_, _, at) = self.find(key)?;
        self.entries[at as usize].value.as_mut()
    }

    /// The window and slot of `number`, a window opened or grown for it.
    fn slot_of(&mut self, number: u64) -> (usize, usize) {
        if let Some(w) = self.window(number) {
            return (w, (number - self.windows[w].lo) as usize);
        }
        // `before` is the first window past `number`; the one ahead of it ends at or below `number`.
        let before = self.windows.partition_point(|w| w.lo <= number);
        if let Some(w) = before
            .checked_sub(1)
            .filter(|&w| self.windows[w].past(number).is_some_and(|gap| gap <= WINDOW_GAP))
        {
            let len = (number - self.windows[w].lo) as usize + 1;
            self.windows[w].slots.resize(len, NO_ENTRY);
            return (w, len - 1);
        }
        if let Some(next) = self.windows.get_mut(before).filter(|n| n.lo - number <= WINDOW_GAP) {
            for _ in number..next.lo {
                next.slots.push_front(NO_ENTRY);
            }
            next.lo = number;
            return (before, 0);
        }
        self.windows.insert(before, Window { lo: number, slots: VecDeque::from([NO_ENTRY]) });
        (before, 0)
    }

    /// File `value` under `key`: the value it held handed back.
    pub fn insert(&mut self, key: OrderIdKey, value: V) -> Option<V> {
        if let Some((_, _, at)) = self.find(key) {
            return self.entries[at as usize].value.replace(value);
        }
        let (w, i) = self.slot_of(key.number());
        let next = self.windows[w].slots[i];
        let entry = Entry { key, next, value: Some(value) };
        // a store holds far fewer than `u32::MAX` entries: its own bound is thousands
        let at = match self.free.pop() {
            Some(at) => {
                self.entries[at as usize] = entry;
                at
            }
            None => {
                self.entries.push(entry);
                (self.entries.len() - 1) as u32
            }
        };
        self.windows[w].slots[i] = at;
        self.len += 1;
        None
    }

    /// Take `key`'s value out; the window's empty ends are trimmed, an emptied window goes.
    pub fn remove(&mut self, key: OrderIdKey) -> Option<V> {
        let (w, prev, at) = self.find(key)?;
        let next = self.entries[at as usize].next;
        if prev == NO_ENTRY {
            let window = &mut self.windows[w];
            let i = (key.number() - window.lo) as usize;
            window.slots[i] = next;
            if next == NO_ENTRY {
                while window.slots.front() == Some(&NO_ENTRY) {
                    window.slots.pop_front();
                    window.lo += 1;
                }
                while window.slots.back() == Some(&NO_ENTRY) {
                    window.slots.pop_back();
                }
                if window.slots.is_empty() {
                    self.windows.remove(w);
                }
            }
        } else {
            self.entries[prev as usize].next = next;
        }
        let entry = &mut self.entries[at as usize];
        entry.next = NO_ENTRY;
        self.free.push(at);
        self.len -= 1;
        entry.value.take()
    }

    pub fn clear(&mut self) {
        self.windows.clear();
        self.entries.clear();
        self.free.clear();
        self.len = 0;
    }

    /// Every key with its value, in no particular order (the type's doc).
    pub fn iter(&self) -> impl Iterator<Item = (OrderIdKey, &V)> {
        self.entries.iter().filter_map(|e| e.value.as_ref().map(|v| (e.key, v)))
    }

    /// Every key, in no particular order (the type's doc).
    pub fn keys(&self) -> impl Iterator<Item = OrderIdKey> + '_ {
        self.iter().map(|(key, _)| key)
    }
}

#[cfg(test)]
#[path = "order_key_index_tests.rs"]
mod tests;
