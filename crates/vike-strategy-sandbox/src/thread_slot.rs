//! **A `!Send` strategy mounted on the history core as a `Send` one** ([`StrategyThreadSlot`]): a strategy file's host
//! (`vike_rust_strategy::host::StrategyFileHost`) holds the file's raw handle, so it is `!Send`, and the core mounts a
//! `Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>`. The strategy lives in a slot of its thread's slab and the handle
//! is `Send` (the slot's number and the thread's id), with no `unsafe`. Every hook and read is the strategy's own, on
//! the core's own `LiveBroker`: nothing is copied or replayed.
//!
//! **One thread.** A hook or a read on another thread than the mounting one panics, touching no slot: mount it where
//! the core steps it (`vike_core::history::CoreStepper` runs every hook on its caller's thread). On a spawned core its
//! first hook panics on the core's thread, and the core halts (`crates/vike-core/src/runtime/mod.rs`'s panic policy).
//! A drop on its own thread frees the slot; on another it is said at `error` and the slot is left (a leak, never a use
//! from the wrong thread). The thread's slab stays borrowed while a hook runs, so a mount, a call or a drop of any
//! slot from inside that hook panics.
//!
//! **The thread check reads the slab, not the thread.** A hook runs once a bar, so it never calls
//! `std::thread::current()` (a shared handle's clone and drop, with two atomic steps): the slab keeps the id of the
//! thread it belongs to, set by its mount, and a handle's hook compares its owner with that id.

use std::cell::{Cell, RefCell};
use std::thread::ThreadId;

use vike_core::LiveBroker;
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::{
    BarStep, FeedStatus, Fill, FlowToxicity, OrderEvent, OrderStrategyId, Strategy,
    StrategyFailures, StrategyParams, StrategyState, TickMark,
};

/// What a slot holds.
type Held = Box<dyn for<'a> Strategy<LiveBroker<'a>>>;

/// One thread's slab: whose it is, and its mounted strategies.
struct Slab {
    /// The id of the thread this slab belongs to, set by its first mount; `None` on a thread that mounted nothing.
    owner: Cell<Option<ThreadId>>,
    /// The mounted strategies, by slot; a freed slot is `None` and taken by the next mount.
    slots: RefCell<Vec<Option<Held>>>,
}

thread_local! {
    /// This thread's slab.
    static SLAB: Slab = const { Slab { owner: Cell::new(None), slots: RefCell::new(Vec::new()) } };
}

/// The words a hook or a read on another thread than the mounting one panics with.
const ON_ITS_THREAD: &str = "StrategyThreadSlot: a strategy runs on the thread that mounted it";

/// The core's `Send` handle on a strategy that lives in its mounting thread's slab: the module doc.
pub(crate) struct StrategyThreadSlot {
    slot: usize,
    owner: ThreadId,
}

impl StrategyThreadSlot {
    /// Put `strategy` in a slot of this thread's slab: the handle is called on this thread alone.
    #[must_use]
    pub(crate) fn mount(strategy: Held) -> Self {
        let owner = std::thread::current().id();
        let slot = SLAB.with(|slab| {
            slab.owner.set(Some(owner));
            let mut slots = slab.slots.borrow_mut();
            match slots.iter().position(Option::is_none) {
                Some(free) => {
                    slots[free] = Some(strategy);
                    free
                }
                None => {
                    slots.push(Some(strategy));
                    slots.len() - 1
                }
            }
        });
        StrategyThreadSlot { slot, owner }
    }

    /// This thread's slab now, as how many strategies it holds and how many slots it has.
    #[cfg(test)]
    fn slab_on_this_thread() -> (usize, usize) {
        SLAB.with(|slab| {
            let slots = slab.slots.borrow();
            (slots.iter().flatten().count(), slots.len())
        })
    }

    /// Run `f` on this handle's strategy; on another thread than the mounting one, panic with [`ON_ITS_THREAD`].
    fn with<R>(&self, f: impl FnOnce(&mut Held) -> R) -> R {
        // `try_with`, not `with`: it is inlined, so a hook reaches its slot with no call of its own
        let ran = SLAB.try_with(|slab| {
            // a slab holds its own thread's id, so the handle's owner matches it on the mounting thread alone
            let home = slab.owner.get() == Some(self.owner);
            match slab.slots.borrow_mut().get_mut(self.slot).and_then(Option::as_mut) {
                Some(strategy) if home => Some(f(strategy)),
                _ => None,
            }
        });
        match ran {
            Ok(Some(ran)) => ran,
            // the slot lives until this handle's drop, on its own thread: only another thread misses it (or a hook
            // called while this thread's slab is torn down)
            _ => panic!("{ON_ITS_THREAD}"),
        }
    }
}

impl Drop for StrategyThreadSlot {
    fn drop(&mut self) {
        if std::thread::current().id() != self.owner {
            tracing::error!(
                slot = self.slot,
                "a strategy's slot handle was dropped on another thread than the \
                one that mounted it: its strategy stays in its slot"
            );
            return;
        }
        // out of the slab before it drops, so a strategy whose drop drops a handle finds the slab free; nothing to free
        // while the thread's slab is being torn down
        let gone =
            SLAB.try_with(|slab| slab.slots.borrow_mut().get_mut(self.slot).and_then(Option::take));
        drop(gone);
    }
}

/// Every hook and read of the trait, each the strategy's own on the core's broker.
impl<'b> Strategy<LiveBroker<'b>> for StrategyThreadSlot {
    fn warmup(&self) -> usize {
        self.with(|s| Strategy::<LiveBroker<'b>>::warmup(&**s))
    }
    fn inputs(&self) -> Vec<String> {
        self.with(|s| Strategy::<LiveBroker<'b>>::inputs(&**s))
    }
    fn symbols(&self) -> Vec<String> {
        self.with(|s| Strategy::<LiveBroker<'b>>::symbols(&**s))
    }
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        self.with(|s| Strategy::<LiveBroker<'b>>::commission_stated(&**s))
    }
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        self.with(|s| Strategy::<LiveBroker<'b>>::stated_slippage(&**s))
    }
    fn hears_bar_steps(&self) -> bool {
        self.with(|s| Strategy::<LiveBroker<'b>>::hears_bar_steps(&**s))
    }
    fn hears_order_events(&self) -> bool {
        self.with(|s| Strategy::<LiveBroker<'b>>::hears_order_events(&**s))
    }
    fn hears(&self) -> vike_model::StrategyHears {
        self.with(|s| Strategy::<LiveBroker<'b>>::hears(&**s))
    }
    fn on_start(&mut self, broker: &mut LiveBroker<'b>) {
        self.with(|s| (**s).on_start(broker));
    }
    fn on_bar(&mut self, broker: &mut LiveBroker<'b>, bar: &Bar) {
        self.with(|s| (**s).on_bar(broker, bar));
    }
    fn on_bar_step(&mut self, broker: &mut LiveBroker<'b>, step: &BarStep<'_>) {
        self.with(|s| (**s).on_bar_step(broker, step));
    }
    fn on_tick_quote(&mut self, broker: &mut LiveBroker<'b>, q: &TickQuote) {
        self.with(|s| (**s).on_tick_quote(broker, q));
    }
    fn on_tick_trade(&mut self, broker: &mut LiveBroker<'b>, t: &TickTrade) {
        self.with(|s| (**s).on_tick_trade(broker, t));
    }
    fn on_l2_book(&mut self, broker: &mut LiveBroker<'b>, book: &L2Book) {
        self.with(|s| (**s).on_l2_book(broker, book));
    }
    fn on_fill(&mut self, broker: &mut LiveBroker<'b>, fill: &Fill) {
        self.with(|s| (**s).on_fill(broker, fill));
    }
    fn on_feed_status(&mut self, broker: &mut LiveBroker<'b>, status: FeedStatus) {
        self.with(|s| (**s).on_feed_status(broker, status));
    }
    fn on_trading_status(
        &mut self,
        broker: &mut LiveBroker<'b>,
        status: &vike_model::TradingStatus,
    ) {
        self.with(|s| (**s).on_trading_status(broker, status));
    }
    fn on_tick_mark(&mut self, broker: &mut LiveBroker<'b>, mark: &TickMark) {
        self.with(|s| (**s).on_tick_mark(broker, mark));
    }
    fn on_tick_quote_reference(
        &mut self,
        broker: &mut LiveBroker<'b>,
        venue: vike_model::Venue,
        q: &TickQuote,
    ) {
        self.with(|s| (**s).on_tick_quote_reference(broker, venue, q));
    }
    fn on_flow_toxicity(&mut self, broker: &mut LiveBroker<'b>, flow: FlowToxicity) {
        self.with(|s| (**s).on_flow_toxicity(broker, flow));
    }
    fn on_order_event(&mut self, broker: &mut LiveBroker<'b>, event: &OrderEvent) {
        self.with(|s| (**s).on_order_event(broker, event));
    }
    fn on_order_resized(
        &mut self,
        broker: &mut LiveBroker<'b>,
        order: OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.with(|s| (**s).on_order_resized(broker, order, asked, sent));
    }
    fn on_strategy_params(&mut self, broker: &mut LiveBroker<'b>, params: &StrategyParams) {
        self.with(|s| (**s).on_strategy_params(broker, params));
    }
    fn on_stop(&mut self, broker: &mut LiveBroker<'b>) {
        self.with(|s| (**s).on_stop(broker));
    }
    fn params(&self) -> Option<StrategyParams> {
        self.with(|s| Strategy::<LiveBroker<'b>>::params(&**s))
    }
    fn save_state(&self) -> Option<StrategyState> {
        self.with(|s| Strategy::<LiveBroker<'b>>::save_state(&**s))
    }
    fn load_state(
        &mut self,
        state: &StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        self.with(|s| Strategy::<LiveBroker<'b>>::load_state(&mut **s, state))
    }
    fn failures(&self) -> StrategyFailures {
        self.with(|s| Strategy::<LiveBroker<'b>>::failures(&**s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A strategy that does nothing, on any broker.
    struct Idle;

    impl<B: vike_model::OrderBroker> Strategy<B> for Idle {
        fn warmup(&self) -> usize {
            7
        }
    }

    #[test]
    fn a_slot_answers_its_strategys_reads_on_its_thread() {
        let slot = StrategyThreadSlot::mount(Box::new(Idle));
        assert_eq!(Strategy::<LiveBroker<'_>>::warmup(&slot), 7);
    }

    #[test]
    #[should_panic(expected = "runs on the thread that mounted it")]
    fn a_slot_called_on_another_thread_panics() {
        // a slot 0 on this thread too, so only the thread check stands between the call and it
        let _here = StrategyThreadSlot::mount(Box::new(Idle));
        let there = std::thread::spawn(|| StrategyThreadSlot::mount(Box::new(Idle)))
            .join()
            .expect("the mounting thread");
        Strategy::<LiveBroker<'_>>::warmup(&there);
    }

    #[test]
    #[should_panic(expected = "runs on the thread that mounted it")]
    fn a_slot_called_on_a_thread_that_mounted_nothing_panics() {
        // this thread's slab has no owner yet
        let there = std::thread::spawn(|| StrategyThreadSlot::mount(Box::new(Idle)))
            .join()
            .expect("the mounting thread");
        Strategy::<LiveBroker<'_>>::warmup(&there);
    }

    #[test]
    fn dropping_a_slot_frees_it() {
        // a thread of its own, so the slab starts empty
        std::thread::spawn(|| {
            let held = StrategyThreadSlot::mount(Box::new(Idle));
            assert_eq!(StrategyThreadSlot::slab_on_this_thread(), (1, 1), "a mount takes a slot");
            for _ in 0..1000 {
                drop(StrategyThreadSlot::mount(Box::new(Idle)));
            }
            assert_eq!(
                StrategyThreadSlot::slab_on_this_thread(),
                (1, 2),
                "each drop freed the slot the next took"
            );
            drop(held);
            assert_eq!(
                StrategyThreadSlot::slab_on_this_thread(),
                (0, 2),
                "every drop freed its slot"
            );
        })
        .join()
        .expect("the slab's thread");
    }

    #[test]
    fn a_handle_dropped_on_another_thread_leaves_its_strategy_in_its_slot() {
        let (handle_to, handle) = std::sync::mpsc::channel();
        let (dropped_to, dropped) = std::sync::mpsc::channel::<()>();
        let owner = std::thread::spawn(move || {
            handle_to.send(StrategyThreadSlot::mount(Box::new(Idle))).expect("the test thread");
            dropped.recv().expect("the drop");
            StrategyThreadSlot::slab_on_this_thread()
        });
        drop(handle.recv().expect("the handle"));
        dropped_to.send(()).expect("the owning thread");
        assert_eq!(
            owner.join().expect("the owning thread"),
            (1, 1),
            "the strategy stays in its slot"
        );
    }
}
