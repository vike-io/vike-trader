//! HOT: runs on every step and fill of a usual run (`LiveBroker::stepping`); no split without an F0.
//! `LiveBroker` — the live `OrderBroker` the strategy mount drives, the VIEW one hook is lent over a
//! [`LiveBrokerState`]. The module is split by role:
//!
//! - `state.rs`: [`LiveBrokerState`], what a hook reads and buffers, kept between hooks (a mount slot's step broker,
//!   a hook broker, a spare), with its setters and its read rules, and [`MountTradingStatus`];
//! - `slot.rs`: what a mount slot's STEP lends its strategy (`StepReads`: the engine reads and the series' history,
//!   answered on demand) and how the step holds the slot while the strategy runs (`SlotHold`, decision 0302);
//! - `verbs.rs`: the verbs, the sizing ones of [`LiveBroker`], the inherent ones of [`LiveBrokerState`] and the
//!   `OrderBroker` impl;
//! - this file: the view itself, [`LiveBroker`], and its on-demand reads.
//!
//! `use super::*` re-exports the parent runtime module's full import set + items, so nothing about resolution
//! changes. The state's eight on-demand reads and its leverage inputs are `pub(super)`: private to this module.
//!
//! **A hook is lent a `LiveBroker<'a>`, a VIEW; what it reads and buffers is a `LiveBrokerState`** (`runtime/broker/`;
//! `runtime/broker/mod.rs`'s module doc maps its files, its white-box suites are `runtime/broker/tests/`).
//! The state is what a mount slot parks between steps (`strategy_drive.rs`'s `MountBroker`), between hooks
//! (`CoreCold::hook_brokers`, which holds the slot's leverage row: `runtime/plans.rs`) and what a spare is
//! (`CoreCold::spare_brokers`); the view borrows it (`LiveBroker::new`) and derefs to it, and the drain
//! (`drain_broker`) takes the state. A BAR STEP lends it with `LiveBroker::stepping` and the step's engine
//! reads (`StepReads`: the position and its average at the slot's kept index, the contract value and the quote rate), answered
//! when the strategy asks instead of written before every `on_bar`; the four grid limits are the slot's own copy, taken again only
//! when `CoreHot::mount_trading_gen` moves (`refresh_mount_trading`, `grid_moved`). A release-build bar step writes none of those eight per step, so they
//! are PRIVATE to the broker module (`pub(super)` in `state.rs`): every other lane writes them through the state's setters (`set_position`,
//! `set_contract_value`, `set_quote_rate`, `set_grid`; a lane's whole read side through `LiveBrokerState::lend_reads`) and
//! everything reads them through the view (`LiveBroker::position_now`, the `OrderBroker` reads, the sizing verbs), so
//! no read can see the last other lane's; a debug build writes them too and asserts every on-demand answer equals its
//! field. Price, index, time and inputs stay written before the call (the drain and the sandbox's `FoldView::capture` read
//! them as fields); the equity is written first only on a plain moment's step of an account that holds no position
//! (`StepLane::Bar`): every other step and delivery values it when the strategy asks (`StepQuotes::equity`), and a step its
//! drain takes writes that answer, else NaN, back (`hot/strategy_drive.rs`'s `bar_step_call`); the delay label is the slot's copy, taken again only
//! when a new label moves `CoreHot::mount_trading_gen`; a STEP lends the series' HISTORY by borrow
//! (`StepReads::history`), so a hook reads it through `LiveBroker::history` (and `OrderBroker::bars`), never as the
//! state's `bars` field, which on a step is the broker's own empty one (`FoldView::capture` reads it that way too).
//! ⚠ **A STEP and a DELIVERY leave the mount and its step broker IN THEIR SLOTS** (`step_mount_on_bar_over`,
//! `step_mount_on_tick`, `deliver_to_slot`: an order event, a fill and its order's end): each borrows the slot's mount,
//! its broker and the strategy's engine, three fields of the core, apart, under `broker/slot.rs`'s `SlotHold`, whose
//! drop (reached only by an unwind out of the strategy's call; the normal path forgets it) empties the slot's mount and
//! broker, the isolation decision 0302 asks for, as taking the mount out did; the unwind goes on to `fold_guarded`. A
//! hook that buffered nothing is answered in place; one that did is drained with its broker out of the slot
//! (`drain_step_buffered`). Every other hook (`step_mount_hook_any`) still takes the mount out of its slot for the
//! call. Pinned by `runtime/tests/audience/emptied_slots.rs`'s `a_bar_step_that_panics_empties_its_slot_and_the_bar_lane_steps_past_it`
//! and `the_tick_lane_skips_a_slot_left_empty_by_a_hook_panic`, and `runtime/tests/mount/mount_policy.rs`'s
//! `a_fill_delivery_that_panics_empties_its_slot`. A mount's
//! object is `Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>` (inside `Mount::strategy`'s `StrategyMounted`), so a strategy type must implement
//! the trait for every lifetime (`impl Strategy<LiveBroker<'_>> for X`, or generic over the broker); a type that names
//! ONE broker cannot be mounted.
//!

use super::*;

pub(crate) mod slot;
pub(crate) mod state;
mod verbs;

use slot::{StepLane, StepReads};
use state::LiveBrokerState;

/// **The live [`OrderBroker`] one hook is lent**: the mount's [`LiveBrokerState`] (what it reads, what it buffers),
/// and on a BAR STEP the step's engine reads (`StepReads`), answered when the strategy asks instead of written
/// before every `on_bar`. A tick step and an order event's delivery lend them the same way (`Self::stepping`); every
/// other lane writes those into the state first and lends it with [`Self::new`].
/// Derefs to the state: its buffers and its other reads are its fields. A fill lends its series' history by borrow,
/// and a declared mount's fill its legs' positions and prices on demand too ([`Self::filling`]).
pub struct LiveBroker<'a> {
    state: &'a mut LiveBrokerState,
    step: Lent<'a>,
}

/// What a [`LiveBroker`] answers besides the state's fields: nothing (`Fields`), a step's or an order event's engine
/// reads (`Step`, [`StepReads`]), or a fill's series' history, a declared mount's fill's legs' quotes and the fill's
/// quotes that value its hook's price at the ask (`Fill`, whose every other read is a field the fill wrote). One value
/// in place of an `Option` of the step's reads, the same size (asserted below), so no lane writes a field more for the
/// fill's history, legs or price.
enum Lent<'a> {
    Fields,
    Step(StepReads<'a>),
    Fill(Option<&'a BarHistory>, Option<&'a dyn slot::StepQuotes>, &'a dyn slot::StepQuotes),
}

const _: () = assert!(
    std::mem::size_of::<Lent<'static>>() == std::mem::size_of::<Option<StepReads<'static>>>()
);

std::thread_local! {
    /// The book the core's book lane is delivering, by its `Arc`, while its hearers' `on_l2_book` run on this thread
    /// ([`LiveBroker::lending_l2_book`]). A thread-local rather than a broker field, so no step of any other lane writes
    /// or carries one more word.
    static LENT_L2_BOOK: std::cell::RefCell<Option<Arc<vike_marketdata::L2Book>>> =
        const { std::cell::RefCell::new(None) };
}

impl std::ops::Deref for LiveBroker<'_> {
    type Target = LiveBrokerState;
    fn deref(&self) -> &LiveBrokerState {
        self.state
    }
}

impl std::ops::DerefMut for LiveBroker<'_> {
    fn deref_mut(&mut self) -> &mut LiveBrokerState {
        self.state
    }
}

impl<'a> LiveBroker<'a> {
    /// `state` lent as it is: every read is a field of it.
    pub fn new(state: &'a mut LiveBrokerState) -> Self {
        LiveBroker { state, step: Lent::Fields }
    }

    /// `state` lent to a bar step's, a tick step's or an order event's delivery's strategy call, the engine reads
    /// answered by `step` (a debug build has written
    /// them into `state` too, and asserts every answer equals its field).
    pub(crate) fn stepping(state: &'a mut LiveBrokerState, step: StepReads<'a>) -> Self {
        LiveBroker { state, step: Lent::Step(step) }
    }

    /// `state` lent to a fill: every read a field the fill wrote, the history of its series `history` where it lies
    /// (`None`: a mount with no series, which reads the state's own empty one), a declared mount's legs' positions
    /// and prices answered by `legs` when the strategy asks (a debug build wrote the tables too and asserts every
    /// answer), and the hook's price by `priced` ([`slot::StepQuotes::price_asked`]) where the state's is `NAN`.
    pub(crate) fn filling(
        state: &'a mut LiveBrokerState,
        history: Option<&'a BarHistory>,
        legs: Option<&'a dyn slot::StepQuotes>,
        priced: &'a dyn slot::StepQuotes,
    ) -> Self {
        LiveBroker { state, step: Lent::Fill(history, legs, priced) }
    }

    /// **`book` by the `Arc` the core's book lane shares**, while the lane lends exactly that book
    /// ([`Self::lending_l2_book`]): a hook that keeps the book past its call (a sandboxed mount's queue, `RemoteStrategy`
    /// in vike-tradehub-core) takes a refcount instead of copying every level on the fold thread. `None` for a book the
    /// lane did not lend (a test's, one copied before the call).
    pub fn shared_l2_book(
        &self,
        book: &vike_marketdata::L2Book,
    ) -> Option<Arc<vike_marketdata::L2Book>> {
        LENT_L2_BOOK.with_borrow(|lent| {
            lent.as_ref().filter(|lent| std::ptr::eq(Arc::as_ptr(lent), book)).cloned()
        })
    }

    /// Run `f` with `book` lent to every [`Self::shared_l2_book`] this thread asks meanwhile: what the `Ingest::Book` arm
    /// wraps its hearers in, and a test's way to call `on_l2_book` as the lane does. A panic inside `f` leaves the lend
    /// standing until the next one replaces it (it keeps that one book alive, nothing more).
    pub fn lending_l2_book<R>(book: &Arc<vike_marketdata::L2Book>, f: impl FnOnce() -> R) -> R {
        LENT_L2_BOOK.set(Some(Arc::clone(book)));
        let out = f();
        LENT_L2_BOOK.set(None);
        out
    }

    /// The step's engine reads, `None` on a lane that writes them (`Lent::Step`'s).
    #[inline]
    fn step(&self) -> Option<&StepReads<'a>> {
        match &self.step {
            Lent::Step(step) => Some(step),
            Lent::Fields | Lent::Fill(..) => None,
        }
    }

    /// The legs' quotes of a declared mount's hook that answers them at the ask: a [`StepLane::DeclaredBar`] or
    /// [`StepLane::DeclaredTick`] step's, or a declared mount's fill's (`Lent::Fill`); `None` on every other lane.
    #[inline]
    fn legs(&self) -> Option<&'a dyn slot::StepQuotes> {
        match self.step {
            Lent::Step(StepReads {
                lane: StepLane::DeclaredBar(legs) | StepLane::DeclaredTick(legs),
                ..
            })
            | Lent::Fill(_, Some(legs), _) => Some(legs),
            _ => None,
        }
    }

    /// The mount's id counter this hook was lent ([`LiveBrokerState::ids`]): what a sandboxed child's replay lines up
    /// with the ids the child minted (`OrderStrategyIds::next_is`) and reads the mount's last id from.
    #[inline]
    pub fn order_ids(&mut self) -> &mut vike_model::OrderStrategyIds {
        &mut self.state.ids
    }

    /// **Spend the mount's ids through `id`** (decision 0313): ids its strategy heard as its own that the core never
    /// took (a reply its sandbox or its in-process view refused, answered `Rejected`), so no id the core mints for the
    /// mount on its own (a rebalance's child, a leg it denies, `CoreThread::mint_order_id`) is one of them. The drain
    /// takes the raised counter back as a mint's, from a hook that buffered nothing else too
    /// (`CoreThread::take_back_order_ids`); an `id` at or below the counter changes nothing.
    pub fn spend_order_ids_through(&mut self, id: vike_model::OrderStrategyId) {
        if self.state.ids.last() < Some(id) {
            self.state.ids.resume_above(id);
            // a quiet drain takes no counter back (`CoreThread::drain_broker`): this hook's is not quiet
            self.state.buffered = true;
        }
    }

    /// The closed history of the series this hook reads: what `OrderBroker::bars` answers for the mount's own symbol,
    /// and what the sandbox's `FoldView::capture` copies. A step's and a fill's is the series' own, lent by borrow
    /// (`StepReads::history`, [`Self::filling`]) and never written into the state; every other lane's is
    /// [`LiveBrokerState::bars`], which the lane wrote. Read the history here, never as the state's field: on a step
    /// or a fill that field is the broker's own empty one.
    #[inline]
    pub fn history(&self) -> &BarHistory {
        match &self.step {
            Lent::Step(StepReads { history: Some(history), .. })
            | Lent::Fill(Some(history), ..) => history,
            _ => &self.state.bars,
        }
    }

    /// The position of the series this hook dispatched on and its average entry price (`0.0` flat): what a
    /// single-symbol mount's `OrderBroker::position(SymbolId::OWN)` and `average_price(SymbolId::OWN)` answer, and
    /// on a declared mount the dispatching series' (its fill lane: this fill's `position_after`). On a bar step read
    /// off its engine now.
    #[inline]
    pub fn position_now(&self) -> (f64, f64) {
        let Some(step) = self.step() else {
            return (self.state.position, self.state.average_price);
        };
        let read = step.position();
        debug_assert_eq!(
            (read.0.to_bits(), read.1.to_bits()),
            (self.state.position.to_bits(), self.state.average_price.to_bits()),
            "a bar step's position read on demand is not the one written before it"
        );
        read
    }

    /// A declared mount's position row of `symbol` (`LiveBrokerState::positions`, `declared_read`'s answer): where the
    /// hook lends its legs' quotes ([`Self::legs`]) read off the leg's engine now ([`slot::StepQuotes`]; a debug build
    /// lent the table too and asserts the two equal), on every other lane the table's.
    fn declared_position(&self, symbol: vike_marketdata::Symbol) -> Option<f64> {
        let Some(legs) = self.legs() else {
            return self.state.declared_read(&self.state.positions, symbol);
        };
        let read = legs.position(symbol);
        debug_assert_eq!(
            read.map(f64::to_bits),
            self.state.declared_read(&self.state.positions, symbol).map(f64::to_bits),
            "a declared hook's position of a leg read on demand is not its table's row"
        );
        read
    }

    /// [`Self::declared_position`]'s twin for the price row of `symbol` (`LiveBrokerState::prices`).
    fn declared_price(&self, symbol: vike_marketdata::Symbol) -> Option<f64> {
        let Some(legs) = self.legs() else {
            return self.state.declared_read(&self.state.prices, symbol);
        };
        let read = legs.price(symbol);
        debug_assert_eq!(
            read.map(f64::to_bits),
            self.state.declared_read(&self.state.prices, symbol).map(f64::to_bits),
            "a declared hook's price of a leg read on demand is not its table's row"
        );
        read
    }

    /// The strategy equity this hook reads: on a bar step or an order event that values it when the strategy asks
    /// ([`slot::StepQuotes::equity`], kept for the call once valued) that valuation, on every other lane the one the lane
    /// wrote. ⚠ There the state's `equity` field is NOT this hook's: no build writes it before the call.
    #[inline]
    fn equity_now(&self) -> f64 {
        let Lent::Step(StepReads {
            lane:
                StepLane::BarAsked(q)
                | StepLane::DeclaredBar(q)
                | StepLane::TickAsked(q)
                | StepLane::DeclaredTick(q),
            ..
        }) = &self.step
        else {
            return self.state.equity;
        };
        q.equity()
    }

    /// The price this hook reads for the series it dispatched on (`OrderBroker::price` of the mount's own symbol, of a
    /// carried symbol with no row, and the sizing verbs'): the state's `price` field its lane wrote, or, where that
    /// field is `NAN` (an order event's and a fill's delivery, which value their price at the ask), the lane's
    /// valuation ([`Self::price_asked`]). ⚠ On a delivery the field is NOT this hook's price: read it here.
    ///
    /// How often: once per price the strategy reads and per sizing verb, on every lane.
    #[inline]
    fn price_now(&self) -> f64 {
        let price = self.state.price;
        if price.is_nan() { self.price_asked() } else { price }
    }

    /// [`Self::price_now`] where the state's field is `NAN`: a delivery's price, valued off its quotes when the strategy
    /// asks ([`slot::StepQuotes::price_asked`]: an order event's lane, [`StepLane::TickAsked`] or
    /// [`StepLane::DeclaredTick`], and a fill's, `Lent::Fill`); every other lane's `NAN` is its answer.
    ///
    /// How often: once per price a delivery's hook reads (no bench row's hook reads one); and once per price read on a
    /// lane whose price is `NAN`. Cold: most deliveries read none.
    #[cold]
    #[inline(never)]
    fn price_asked(&self) -> f64 {
        match self.step {
            Lent::Step(StepReads {
                lane: StepLane::TickAsked(q) | StepLane::DeclaredTick(q),
                ..
            })
            | Lent::Fill(_, _, q) => q.price_asked(),
            _ => f64::NAN,
        }
    }

    /// What one unit of the step's symbol is worth in its quote currency.
    #[inline]
    fn value_now(&self) -> vike_model::ContractValue {
        let Some(step) = self.step() else { return self.state.contract_value };
        let read = step.account.base_value_of_key(step.position_key.0.symbol);
        debug_assert_eq!(
            read, self.state.contract_value,
            "a bar step's contract value read on demand is not the one written before it"
        );
        read
    }

    /// Decision 0183's factor for the step's symbol.
    #[inline]
    fn quote_rate_now(&self) -> f64 {
        let Some(step) = self.step() else { return self.state.quote_rate };
        let read = step.account.quote_rate_of(step.position_key.0.symbol);
        debug_assert_eq!(
            read.to_bits(),
            self.state.quote_rate.to_bits(),
            "a bar step's quote rate read on demand is not the one written before it"
        );
        read
    }

    /// `[lot_size, tick_size, min_qty, min_notional]` of the mount's own symbol, each `0.0` unset: the grid its own
    /// engine's gate rounds that symbol's orders on (`slot::grid_limits`), as the slot's broker keeps it
    /// (`CoreThread::refresh_mount_trading`) or a hook is lent it, read only when the strategy asks.
    #[inline]
    fn limits_now(&self) -> [f64; 4] {
        self.state.grid()
    }

    /// A debug build's check of a bar step, before its strategy call: every on-demand read equals the field the step
    /// also wrote.
    #[cfg(debug_assertions)]
    pub(crate) fn debug_check_step_reads(&self) {
        self.position_now();
        self.value_now();
        self.quote_rate_now();
        self.limits_now();
    }
}

#[path = "tests/broker.rs"]
#[cfg(test)]
mod broker_tests;

#[path = "tests/strategy_trigger_kinds.rs"]
#[cfg(test)]
mod strategy_trigger_kinds_tests;

#[path = "tests/strategy_order_lists.rs"]
#[cfg(test)]
mod strategy_order_lists_tests;

#[path = "tests/strategy_order_broker.rs"]
#[cfg(test)]
mod strategy_order_broker_tests;

#[path = "tests/buffered_field.rs"]
#[cfg(test)]
mod buffered_field_tests;

#[path = "tests/in_bar_facts.rs"]
#[cfg(test)]
mod in_bar_facts_tests;
