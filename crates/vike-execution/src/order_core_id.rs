//! **[`OrderCoreId`] (the `Order<Kind>Id` family: `OrderClientId` is our text id, `OrderVenueId` the venue's,
//! this the core's): a core-local number for one order, and [`OrderSlab`], the slots it names** (the numeric order
//! id work: an order client id STRING becomes a number once where it enters a core, and is a string again only at
//! the boundary: the venue request and its answers, the journal, the wire, the strategy SDK rows).
//!
//! An id is a generational slab handle: the slot of a [`OrderSlab`] and that slot's generation. A lookup is a `Vec`
//! index and one compare, never a hash. A freed slot is reused with its generation + 1, so an id kept anywhere after
//! its order's slot was freed answers "absent", exactly as a missed lookup by name did.
//!
//! **An id is never written anywhere and never decides an order.** It derives no `Ord` (nothing can sort by it), no
//! `Hash` (nothing keys a map by it), no `Display` and no serde: it cannot reach a journal record, a `Snapshot`, an
//! `EngineSnapshot`, the published read model or a log line. A replay core numbers its orders in its own fold order,
//! so the same order carries different ids live and in replay, which is harmless only because of those fences.

use std::num::NonZeroU64;

/// One order of one core, valid only inside that one core process and never written anywhere: a generational
/// slab handle, `(generation << 32) | slot`, the generation starting at 1 so the value is never zero.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OrderCoreId(NonZeroU64);

impl OrderCoreId {
    pub(crate) fn new(slot: u32, generation: u32) -> OrderCoreId {
        // `generation >= 1` (a slot's first generation is 1), so the packed value is never zero
        let packed = (u64::from(generation) << 32) | u64::from(slot);
        OrderCoreId(NonZeroU64::new(packed).unwrap_or(NonZeroU64::MIN))
    }

    /// The slot this id names: the index into every `Vec` keyed by order.
    #[inline]
    pub fn index(self) -> usize {
        (self.0.get() & u64::from(u32::MAX)) as usize
    }

    /// The generation of the slot ([`Self::index`]) this id was minted under.
    #[inline]
    pub fn generation(self) -> u32 {
        (self.0.get() >> 32) as u32
    }
}

struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// The slots [`OrderCoreId`]s name: the one place an id is minted. Iterating it is [`Self::each`]'s alone, whose order is
/// the free list's reuse order, a fact of this process: no caller may let that order decide anything.
pub struct OrderSlab<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    held: usize,
}

impl<T> Default for OrderSlab<T> {
    fn default() -> Self {
        OrderSlab { slots: Vec::new(), free: Vec::new(), held: 0 }
    }
}

impl<T> OrderSlab<T> {
    /// File `value` under a new id: a freed slot (its generation + 1) or a new one.
    pub fn insert(&mut self, value: T) -> OrderCoreId {
        self.held += 1;
        if let Some(slot) = self.free.pop() {
            let s = &mut self.slots[slot as usize];
            s.generation += 1;
            s.value = Some(value);
            return OrderCoreId::new(slot, s.generation);
        }
        // shortcut: a slot index past u32 would need 2^32 orders held at once, which no core reaches
        let slot = self.slots.len() as u32;
        self.slots.push(Slot { generation: 1, value: Some(value) });
        OrderCoreId::new(slot, 1)
    }

    /// The value `id` names, `None` once its slot was freed (a stale id).
    #[inline]
    pub fn get(&self, id: OrderCoreId) -> Option<&T> {
        let s = self.slots.get(id.index())?;
        if s.generation == id.generation() { s.value.as_ref() } else { None }
    }

    /// [`Self::get`], mutably.
    #[inline]
    pub fn get_mut(&mut self, id: OrderCoreId) -> Option<&mut T> {
        let s = self.slots.get_mut(id.index())?;
        if s.generation == id.generation() { s.value.as_mut() } else { None }
    }

    /// Free `id`'s slot, its value dropped where it lies: whether it held one. A slot whose generation would wrap is
    /// retired instead of reused (it takes 2^32 orders through one slot), so no id is ever minted twice. No value is
    /// handed back: moved out, a core's order facts cost their size twice per order's end (callgrind 2026-12-13).
    pub fn remove(&mut self, id: OrderCoreId) -> bool {
        let Some(s) = self.slots.get_mut(id.index()) else { return false };
        if s.generation != id.generation() || s.value.is_none() {
            return false;
        }
        s.value = None;
        self.held -= 1;
        if s.generation < u32::MAX {
            self.free.push(id.index() as u32);
        }
        true
    }

    /// How many orders the slab holds.
    pub fn len(&self) -> usize {
        self.held
    }

    /// Whether the slab holds no order.
    pub fn is_empty(&self) -> bool {
        self.held == 0
    }

    /// Every held order with its id. Debug builds walk the slots BACKWARDS, so a caller that came to depend on slot
    /// order reads another order under test than in release (the module doc: slot order decides nothing).
    pub fn each(&self) -> impl Iterator<Item = (OrderCoreId, &T)> {
        let n = self.slots.len();
        let backwards = cfg!(debug_assertions);
        (0..n).map(move |k| if backwards { n - 1 - k } else { k }).filter_map(move |i| {
            let s = &self.slots[i];
            s.value.as_ref().map(|v| (OrderCoreId::new(i as u32, s.generation), v))
        })
    }

    /// The ids of every held order [`Self::each`] would yield: for a caller that writes while it walks.
    pub fn ids(&self) -> Vec<OrderCoreId> {
        self.each().map(|(id, _)| id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_option_of_an_id_is_one_word() {
        assert_eq!(std::mem::size_of::<Option<OrderCoreId>>(), 8);
    }

    #[test]
    fn a_freed_slot_is_reused_under_a_new_generation_and_the_old_id_answers_none() {
        let mut slab = OrderSlab::default();
        let a = slab.insert("a");
        let b = slab.insert("b");
        assert_eq!((a.index(), a.generation(), b.index()), (0, 1, 1));
        assert!(slab.remove(a));
        assert_eq!(slab.get(a), None);
        let c = slab.insert("c");
        assert_eq!((c.index(), c.generation()), (0, 2));
        assert_ne!(a, c);
        assert_eq!(slab.get(a), None, "a stale id never names the slot's new order");
        assert!(!slab.remove(a), "a stale id frees nothing");
        assert_eq!(slab.get(c), Some(&"c"));
        assert_eq!(slab.len(), 2);
    }

    #[test]
    fn a_slot_at_its_last_generation_is_retired_not_reused() {
        let mut slab: OrderSlab<u8> = OrderSlab::default();
        let a = slab.insert(1);
        slab.slots[0].generation = u32::MAX;
        let last = OrderCoreId::new(0, u32::MAX);
        assert!(slab.remove(last));
        let b = slab.insert(2);
        assert_eq!(b.index(), 1, "the retired slot is never handed out again");
        assert_eq!(slab.get(a), None);
        assert_eq!(slab.len(), 1);
    }

    /// A removed value is dropped in its slot, once, and a second remove drops nothing.
    #[test]
    fn a_removed_value_is_dropped_once() {
        let held = std::rc::Rc::new(());
        let mut slab = OrderSlab::default();
        let a = slab.insert(std::rc::Rc::clone(&held));
        assert_eq!(std::rc::Rc::strong_count(&held), 2);
        assert!(slab.remove(a));
        assert_eq!((std::rc::Rc::strong_count(&held), slab.len()), (1, 0), "dropped where it lay");
        assert!(!slab.remove(a));
        assert_eq!(std::rc::Rc::strong_count(&held), 1);
    }

    #[test]
    fn each_yields_every_held_order_once() {
        let mut slab = OrderSlab::default();
        let ids: Vec<_> = (0..5).map(|k| slab.insert(k)).collect();
        slab.remove(ids[2]);
        let mut seen: Vec<i32> = slab
            .each()
            .map(|(id, v)| {
                assert_eq!(slab.get(id), Some(v));
                *v
            })
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 3, 4]);
        assert_eq!(slab.ids().len(), 4);
    }
}
