//! [`TimerWheel`] — an allocation-free, deterministic deadline timer facility (audit co6).
//!
//! One O(1)-insert / O(1)-cancel timer wheel that the runtime advances ONCE per drain-loop
//! boundary (never per message — the p99<10µs core fold is untouched). It is the single facility
//! meant to consolidate the ad-hoc timers (stuck-order watchdog, data-freshness, dead-man,
//! order-TTL); this increment wires exactly ONE of them (the stuck-order watchdog sweep cadence,
//! see `runtime.rs`), keeping the rest as follow-ups.
//!
//! **Deterministic — no wall clock inside.** Every method that needs "now" takes it as an injected
//! `now_ms` (epoch milliseconds), matching the codebase's `Clock::now_ms`-fed style. The wheel is a
//! pure function of its inserts/cancels and the `now_ms` values passed to [`TimerWheel::advance`];
//! it reads no clock of its own, so a replay/harness driving it with recorded stamps reproduces the
//! exact expiries.
//!
//! **Structure — a hashed timing wheel over a slab.** Deadlines are quantized to ticks of
//! `tick_ms` (the resolution) and hashed into `number_slots` (a power of two) intrusive doubly-linked
//! lists carved out of one pre-allocated node slab with a free list. Insert reuses a free node
//! (no allocation on the steady path); cancel is an O(1) unlink; the slab grows only when more
//! timers are concurrently armed than ever before.
//!
//! **Advance cost.** A monotonically-maintained lower bound on all armed deadlines (`min_tick`)
//! makes the common boundary advance — "no timer is due yet" — a single integer compare, O(1),
//! regardless of how many timers are armed. When something IS due, expiry walks only the crossed
//! slots (bounded by `number_slots`) and emits the expired payloads; the exact `min_tick` is then
//! re-established by one slot scan (O(number_slots + armed)). Firing is the rare path (the wheel is
//! advanced far more often than a timer fires), so this keeps the hot boundary check at O(1).
//!
//! **Ordering.** Within one [`TimerWheel::advance`] call, expired payloads are appended to
//! the caller's buffer in nondecreasing deadline order; payloads sharing a tick come out in an
//! unspecified-but-deterministic order.

/// Sentinel "no node" index for the intrusive lists and the free list.
const NIL: u32 = u32::MAX;

/// A handle to one armed timer, returned by [`TimerWheel::insert`] and consumed by
/// [`TimerWheel::cancel`]. Carries a generation so a stale id (whose slab slot has since
/// been reused by a different timer) is rejected rather than cancelling the wrong timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerId {
    index: u32,
    generation: u32,
}

/// One slab node: a timer when `in_use`, otherwise a free-list link. `next`/`previous` are the
/// intrusive doubly-linked slot list while armed, and `next` alone is the free-list link when free.
struct Node<T> {
    /// absolute deadline in ticks; meaningful only while `in_use`.
    deadline_tick: i64,
    next: u32,
    previous: u32,
    /// bumped on every free, so a `TimerId` minted before the free no longer matches.
    generation: u32,
    in_use: bool,
    /// `Some` while armed; `take`n on expiry/cancel.
    item: Option<T>,
}

impl<T> Default for Node<T> {
    fn default() -> Self {
        Node {
            deadline_tick: 0,
            next: NIL,
            previous: NIL,
            generation: 0,
            in_use: false,
            item: None,
        }
    }
}

/// An allocation-free hashed timing wheel keyed by absolute `now_ms` deadlines. See the module docs.
pub struct TimerWheel<T> {
    /// resolution: one tick = `tick_ms` milliseconds (deadlines quantized up to the next tick).
    tick_ms: i64,
    /// `number_slots - 1`; `number_slots` is a power of two so `slot = tick as usize & mask`.
    mask: usize,
    /// per-slot intrusive-list head (`NIL` when empty). Length `number_slots`, allocated once.
    slots: Box<[u32]>,
    /// the node slab; grows only past the historical high-water-mark of concurrent timers.
    nodes: Vec<Node<T>>,
    /// free-list head (`NIL` when the slab is fully in use).
    free_head: u32,
    /// number of currently-armed timers.
    len: usize,
    /// last tick advanced to (all armed deadlines are `> cursor_tick` after any advance).
    cursor_tick: i64,
    /// whether [`Self::advance`] has been called yet (first call pins the cursor).
    cursor_init: bool,
    /// a valid LOWER BOUND on every armed deadline tick (exact after any firing advance);
    /// `i64::MAX` when empty. The O(1) "nothing due yet" fast path compares against this.
    min_tick: i64,
    /// reusable scratch for the rare full-rotation expiry pass (kept to avoid steady-state alloc).
    scratch: Vec<u32>,
}

impl<T> TimerWheel<T> {
    /// Build a wheel with `tick_ms` resolution and `number_slots` buckets. `number_slots` is rounded up to
    /// a power of two (min 2); `tick_ms` must be `>= 1`. A deadline never fires EARLY — it is
    /// quantized up to the next tick, so a coarser `tick_ms` only makes a timer fire up to `tick_ms`
    /// late. Panics on `tick_ms < 1` (a programmer error, not a runtime condition).
    pub fn new(tick_ms: i64, number_slots: usize) -> Self {
        assert!(tick_ms >= 1, "tick_ms must be >= 1");
        let number_slots = number_slots.max(2).next_power_of_two();
        TimerWheel {
            tick_ms,
            mask: number_slots - 1,
            slots: vec![NIL; number_slots].into_boxed_slice(),
            nodes: Vec::new(),
            free_head: NIL,
            len: 0,
            cursor_tick: 0,
            cursor_init: false,
            min_tick: i64::MAX,
            scratch: Vec::new(),
        }
    }

    /// Number of currently-armed timers.
    pub fn len(&self) -> usize {
        self.len
    }

    /// True when no timer is armed — the runtime's boundary gate, so advancing an empty wheel is
    /// skipped entirely (the default path stays byte-identical to a wheel-free runtime).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The earliest `now_ms` at which [`Self::advance`] fires an armed timer (its deadline quantized up to
    /// a tick), `None` when none is armed. O(number_slots + armed): a history driver's question, asked once
    /// per instant of history (`crate::history::CoreStepper::next_deadline`), never by the live core.
    pub fn next_deadline(&self) -> Option<i64> {
        (!self.is_empty()).then(|| self.recompute_min().saturating_mul(self.tick_ms))
    }

    /// The slab's node count — the allocation-free-steady-state probe used by tests: it only grows
    /// past the historical peak of concurrently-armed timers, never on the reuse path.
    pub fn node_capacity(&self) -> usize {
        self.nodes.len()
    }

    /// Ceil-quantize a millisecond deadline to a tick, so a timer never fires before its deadline.
    fn to_tick_ceil(&self, ms: i64) -> i64 {
        if ms <= 0 { 0 } else { (ms - 1) / self.tick_ms + 1 }
    }

    /// Floor-quantize a millisecond "now" to the tick it belongs to.
    fn to_tick_floor(&self, ms: i64) -> i64 {
        if ms <= 0 { 0 } else { ms / self.tick_ms }
    }

    /// Arm a timer for `deadline_ms` (epoch ms) carrying `item`; returns its [`TimerId`]. O(1),
    /// allocation-free once the slab has reached its concurrent-timer peak. A deadline already in
    /// the past (at/behind the cursor) is clamped to fire on the next [`Self::advance`].
    pub fn insert(&mut self, deadline_ms: i64, item: T) -> TimerId {
        let mut dt = self.to_tick_ceil(deadline_ms);
        if self.cursor_init && dt <= self.cursor_tick {
            dt = self.cursor_tick + 1; // never strand a past deadline in a not-yet-visited slot
        }
        let index = self.alloc_node();
        {
            let node = &mut self.nodes[index as usize];
            node.deadline_tick = dt;
            node.in_use = true;
            node.item = Some(item);
            node.previous = NIL;
        }
        let slot = (dt as usize) & self.mask;
        let head = self.slots[slot];
        self.nodes[index as usize].next = head;
        if head != NIL {
            self.nodes[head as usize].previous = index;
        }
        self.slots[slot] = index;
        self.len += 1;
        if dt < self.min_tick {
            self.min_tick = dt;
        }
        TimerId { index, generation: self.nodes[index as usize].generation }
    }

    /// Cancel an armed timer, returning its payload if `id` is still live (unmatched generation or
    /// an already-fired/cancelled timer returns `None`). O(1) — an intrusive doubly-linked unlink.
    /// A cancel may leave `min_tick` a loose (still valid) lower bound; the next firing advance
    /// re-tightens it, so cancel never scans.
    pub fn cancel(&mut self, id: TimerId) -> Option<T> {
        let i = id.index as usize;
        if i >= self.nodes.len() {
            return None;
        }
        let (in_use, generation) = {
            let n = &self.nodes[i];
            (n.in_use, n.generation)
        };
        if !in_use || generation != id.generation {
            return None;
        }
        self.unlink(id.index);
        let item = self.nodes[i].item.take();
        self.free_node(id.index);
        item
    }

    /// Advance the wheel to `now_ms`, appending every timer whose deadline is `<= now_ms` to `out`
    /// (in nondecreasing deadline order) and removing them. Time only moves forward: a `now_ms`
    /// at/behind the current cursor is a no-op. This is the ONLY method the runtime calls per
    /// drain-loop boundary; the "nothing due yet" case is a single compare (O(1)).
    pub fn advance(&mut self, now_ms: i64, out: &mut Vec<T>) {
        let target = self.to_tick_floor(now_ms);
        if !self.cursor_init {
            self.cursor_init = true;
            self.cursor_tick = target;
            if self.min_tick <= target {
                self.full_pass(target, out);
                self.min_tick = self.recompute_min();
            }
            return;
        }
        if target <= self.cursor_tick {
            return; // no forward progress
        }
        if target < self.min_tick {
            self.cursor_tick = target; // nothing can be due — the O(1) hot path
            return;
        }
        let span = target - self.cursor_tick;
        if span >= self.slots.len() as i64 {
            // the crossed span covers at least a full rotation — visit every slot exactly once.
            self.full_pass(target, out);
        } else {
            // walk only the crossed ticks' slots, in ascending order (⇒ ascending deadline).
            let mut t = self.cursor_tick + 1;
            while t <= target {
                self.expire_tick(t, target, out);
                t += 1;
            }
        }
        self.cursor_tick = target;
        self.min_tick = self.recompute_min();
    }

    /// Expire the due nodes hashed to tick `t`'s slot (those with `deadline_tick <= target`),
    /// appending their payloads to `out`. Used on the bounded stepping path.
    fn expire_tick(&mut self, t: i64, target: i64, out: &mut Vec<T>) {
        let slot = (t as usize) & self.mask;
        let mut current = self.slots[slot];
        while current != NIL {
            let next = self.nodes[current as usize].next;
            if self.nodes[current as usize].deadline_tick <= target {
                self.unlink(current);
                if let Some(item) = self.nodes[current as usize].item.take() {
                    out.push(item);
                }
                self.free_node(current);
            }
            current = next;
        }
    }

    /// Full-rotation expiry: collect every due node across all slots, emit in deadline order.
    /// Only taken when a single advance crosses a whole rotation (a long idle gap) — rare, so the
    /// sort is affordable; `scratch` is reused to keep it allocation-free on the steady path.
    fn full_pass(&mut self, target: i64, out: &mut Vec<T>) {
        self.scratch.clear();
        for slot in 0..self.slots.len() {
            let mut current = self.slots[slot];
            while current != NIL {
                let next = self.nodes[current as usize].next;
                if self.nodes[current as usize].deadline_tick <= target {
                    self.scratch.push(current);
                }
                current = next;
            }
        }
        // ascending deadline order for a stable, sorted emission across the whole batch.
        let nodes = &self.nodes;
        self.scratch.sort_by_key(|&i| nodes[i as usize].deadline_tick);
        let n = self.scratch.len();
        for k in 0..n {
            let index = self.scratch[k];
            self.unlink(index);
            if let Some(item) = self.nodes[index as usize].item.take() {
                out.push(item);
            }
            self.free_node(index);
        }
        self.scratch.clear();
    }

    /// Exact minimum armed deadline tick (or `i64::MAX` when empty). O(number_slots + armed); called
    /// only after a firing advance to re-tighten `min_tick`.
    fn recompute_min(&self) -> i64 {
        let mut m = i64::MAX;
        for slot in 0..self.slots.len() {
            let mut current = self.slots[slot];
            while current != NIL {
                let n = &self.nodes[current as usize];
                if n.deadline_tick < m {
                    m = n.deadline_tick;
                }
                current = n.next;
            }
        }
        m
    }

    /// Unlink a node from its slot's doubly-linked list (does NOT free it).
    fn unlink(&mut self, index: u32) {
        let (previous, next, dt) = {
            let n = &self.nodes[index as usize];
            (n.previous, n.next, n.deadline_tick)
        };
        if previous != NIL {
            self.nodes[previous as usize].next = next;
        } else {
            let slot = (dt as usize) & self.mask;
            self.slots[slot] = next;
        }
        if next != NIL {
            self.nodes[next as usize].previous = previous;
        }
    }

    /// Reserve a slab node, reusing a freed one if any (no allocation on the reuse path).
    fn alloc_node(&mut self) -> u32 {
        if self.free_head != NIL {
            let index = self.free_head;
            self.free_head = self.nodes[index as usize].next;
            index
        } else {
            let index = self.nodes.len() as u32;
            assert!(index != NIL, "timer wheel slab exhausted (u32::MAX nodes)");
            self.nodes.push(Node::default());
            index
        }
    }

    /// Return a node to the free list, bumping its generation so any lingering [`TimerId`] for it
    /// no longer matches. The caller must have already unlinked it and taken its item.
    fn free_node(&mut self, index: u32) {
        let node = &mut self.nodes[index as usize];
        node.in_use = false;
        node.generation = node.generation.wrapping_add(1);
        node.deadline_tick = 0;
        node.previous = NIL;
        node.next = self.free_head;
        self.free_head = index;
        self.len -= 1;
    }
}

#[path = "timer_wheel_tests.rs"]
#[cfg(test)]
mod timer_wheel_tests;
