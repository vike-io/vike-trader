//! The `LiveBroker` role's root page. `LiveBroker` — the live `OrderBroker` the strategy mount drives, the VIEW one
//! hook is lent over a [`LiveBrokerState`]. The role is three root pages here and four files a side:
//!
//! - this file: the view's types, [`LiveBroker`] and what it lends (`Lent`), the quote rate's read (`quote_rate_now`,
//!   beside `state.rs`'s `set_quote_rate`: below), and the declarations of its white-box suites
//!   (`runtime/broker/tests/`);
//! - `state.rs`: [`LiveBrokerState`], what a hook reads and buffers, kept between hooks (a mount slot's step broker, a
//!   hook broker, a spare), its buffers with their one door, and [`MountTradingStatus`];
//! - `slot.rs`: what a mount slot's STEP lends its strategy (`StepReads`: the engine reads and the series' history,
//!   answered on demand), how the step holds the slot while the strategy runs (`SlotHold`, decision 0302), and
//!   `grid_limits`, which files outside the role name by that path;
//! - the backtest path: `crates/vike-core/src/runtime/hot/broker.rs` (the step's and the fill's lend, the on-demand
//!   reads), `crates/vike-core/src/runtime/hot/broker_slot.rs`, `crates/vike-core/src/runtime/hot/broker_state.rs` (the
//!   setters, a lane's whole lend, the read rules) and `crates/vike-core/src/runtime/hot/broker_verbs.rs` (the sizing
//!   verbs and the `OrderBroker` impl, whole, with the verbs' contract);
//! - the rest: `crates/vike-core/src/runtime/cold/broker.rs` (a lent hook's view, the book lend, a sandboxed mount's
//!   ids), `crates/vike-core/src/runtime/cold/broker_slot.rs`, `crates/vike-core/src/runtime/cold/broker_state.rs` (the
//!   universe, the refusals in words, a leg's status and delay) and `crates/vike-core/src/runtime/cold/broker_verbs.rs`
//!   (the live-only inherent verbs of [`LiveBrokerState`]).
//!
//! `use super::*` re-exports the parent runtime module's full import set + items, so nothing about resolution changes.
//! The state's eight on-demand reads and its leverage inputs are `pub(in crate::runtime)`: the role's two sides read
//! them as fields, and no other code of the runtime does. One row stays `pub(super)`, `quote_rate`, and with it on
//! these root pages the three functions that name it (`set_quote_rate`, `quote_rate_now`, and `lend_reads`, which names
//! every row): a row no code outside the broker module can name keeps a `LiveBrokerState` unbuildable by a struct
//! literal outside it, as before the split.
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
//! are the role's own (`pub(in crate::runtime)` in `state.rs`, `quote_rate` `pub(super)`): every other lane writes them through the state's setters (`set_position`,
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

use slot::StepReads;
use state::LiveBrokerState;

/// **The live [`OrderBroker`] one hook is lent**: the mount's [`LiveBrokerState`] (what it reads, what it buffers),
/// and on a BAR STEP the step's engine reads (`StepReads`), answered when the strategy asks instead of written
/// before every `on_bar`. A tick step and an order event's delivery lend them the same way (`Self::stepping`); every
/// other lane writes those into the state first and lends it with [`Self::new`].
/// Derefs to the state: its buffers and its other reads are its fields. A fill lends its series' history by borrow,
/// and a declared mount's fill its legs' positions and prices on demand too ([`Self::filling`]).
pub struct LiveBroker<'a> {
    pub(in crate::runtime) state: &'a mut LiveBrokerState,
    pub(in crate::runtime) step: Lent<'a>,
}

/// What a [`LiveBroker`] answers besides the state's fields: nothing (`Fields`), a step's or an order event's engine
/// reads (`Step`, [`StepReads`]), or a fill's series' history, a declared mount's fill's legs' quotes and the fill's
/// quotes that value its hook's price at the ask (`Fill`, whose every other read is a field the fill wrote). One value
/// in place of an `Option` of the step's reads, the same size (asserted below), so no lane writes a field more for the
/// fill's history, legs or price.
pub(in crate::runtime) enum Lent<'a> {
    Fields,
    Step(StepReads<'a>),
    Fill(Option<&'a BarHistory>, Option<&'a dyn slot::StepQuotes>, &'a dyn slot::StepQuotes),
}

const _: () = assert!(
    std::mem::size_of::<Lent<'static>>() == std::mem::size_of::<Option<StepReads<'static>>>()
);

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
    /// Decision 0183's factor for the step's symbol.
    #[inline]
    pub(in crate::runtime) fn quote_rate_now(&self) -> f64 {
        let Some(step) = self.step() else { return self.state.quote_rate };
        let read = step.account.quote_rate_of(step.position_key.0.symbol);
        debug_assert_eq!(
            read.to_bits(),
            self.state.quote_rate.to_bits(),
            "a bar step's quote rate read on demand is not the one written before it"
        );
        read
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
