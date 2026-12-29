//! HOT: runs on every snapshot publish of a live run (`OrderWindows::publish`); no split without an F0.
//! Which registry orders a publish carries: every order that has not ended, and an ended one for
//! [`ENDED_ORDER_PUBLISH_MS`] after a publish first found it ended (agreed 2026-11-19), let go
//! together with the others past their hour at most once every [`ENDED_ORDER_SWEEP_MS`].
//!
//! The engine registries never evict: the order FSM, reconcile, the risk gate, the core's refusals and
//! the journal read them whole, and nothing here touches them. Only what is PUBLISHED is bounded, so a
//! publish costs the orders the node holds open and those that ended lately, never every order it ended
//! since it started (the production box on 2026-11-19: 2,023 orders after 3 h 20 m, 2,021 of them FILLED, each copied
//! into every publish).
//!
//! [`OrderWindows`] keeps, per engine, the registry indices still published. A publish walks those and
//! the orders registered since the last one, never the rest: a live engine's registry only grows (no order
//! is removed or moved), so an index names one order for the life of the process. A history core's registry
//! frees its finished orders (`vike_execution::execution_engine::OrderRegistry::free_finished`), each leaving a hole
//! that a later free may close by moving every later index: its window is taken in again from the start whenever one
//! was freed.
//!
//! **It keeps the published row of each too, and a publish rebuilds only the rows whose order moved** (agreed
//! 2026-11-20): every other row is the `Arc` the last publish carried, so a publish allocates and frees a row per
//! CHANGED order, plus one list of pointers. An order moved when its registry write stamp did
//! (`vike_execution::execution_engine::OrderRegistry::write_stamp`: another registry in the engine's place moves every
//! one), or, for a refused or modifiable one, when the refusal (its error) or the price of a modify in flight
//! read off the engine's side tables did (`super::build::order_rejection`, `order_pending_price`: those move without a
//! registry write). Measured
//! before it on the production build: a list of 2,002 orders cost every publish 195 µs to build and 131 µs to free.
//!
//! **A window nothing moved in is not walked at all**: while its registry took no write and freed nothing, no modify is
//! in flight and the clock is short of its next sweep (`Unmoved`), a publish hands its kept rows on as they are, a
//! refcount each instead of the per-order checks (~100 instructions an order, the quote-path audit of 2026-12-16).
//!
//! ⚠ **An order made live again over its own key keeps its index** (a re-registration after a reconcile ended
//! it): a publish takes every LIVE order the window let go back in, from the registry's live index
//! (`vike_execution::execution_engine::OrderRegistry::live_positions`), so the desktop, the CLI and the MCP never
//! lose an order that is live. A merge of two ascending lists, no allocation while nothing came back.
//!
//! **A row names the live mount that minted its order** (`OrderView::mount`, the per-owner closing law's reading, read
//! off the core's order facts by the publish's `mounts` answer, never off the registry record): the answer moves only at
//! a mount or an unmount, which moves the core's mount epoch, and a window whose epoch moved rebuilds every kept row, as a
//! moved venue or account does. A node with no mount and a history core ask nothing of it: the answer is `None` at once
//! (`CoreThread::names_owners`).
//!
//! ⚠ **The hour is counted on the CORE clock** ([`OrderWindows::clock`], the reading `CoreThread::dispatch` takes of
//! each message), never on an engine's `now_ms`: a strategy's order stamps its engine with the time of the event that
//! caused it (a fill's, a bar's), which in a paper, scripted or replayed run is another clock, so an hour counted across
//! the two was over at once (the cross-venue hedge of `crates/vike-tradehub-core/tests/scripted/xemm_scripted.rs` left
//! the list the moment it filled).

use std::sync::Arc;

use vike_execution::{Engine, ExecutionClient, OrderCoreId, OrderView};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{MountId, OrderStatus};

/// How long an ENDED order stays on the published list after a publish first found it ended: an hour for a
/// person or a script to read how it ended; the registry, the journal and the closed-trade archive keep it after.
pub const ENDED_ORDER_PUBLISH_MS: i64 = vike_model::MS_PER_HOUR;

/// How far past its hour the oldest ended order gets before every one past its hour goes, together: each order
/// after one the list lets go moves up a place, and a patched observer is sent each of them again, so at most
/// once a minute rather than once per order.
const ENDED_ORDER_SWEEP_MS: i64 = vike_model::MS_PER_MINUTE;

/// **The published orders of each engine** ([`super::build`]'s), primary first, in the order the engines are
/// handed to it: the core only ever appends an engine. The core keeps one across its publishes; a fresh one
/// publishes every order of every registry and starts each ended order's hour at the first publish with a clock.
#[derive(Debug)]
pub struct OrderWindows {
    engines: Vec<OrderWindow>,
    /// The core clock's reading of the message folded last ([`Self::clock`]); [`NO_CLOCK`] before the first, when no
    /// ended order's hour starts and none ends. A bare `i64`, not an `Option`: the fold writes it per message, one store.
    now_ms: i64,
}

/// [`OrderWindows::now_ms`] before the first message: no clock reads it (an epoch-ms reading is never `i64::MIN`).
const NO_CLOCK: i64 = i64::MIN;

impl Default for OrderWindows {
    fn default() -> Self {
        OrderWindows { engines: Vec::new(), now_ms: NO_CLOCK }
    }
}

/// One engine's published orders.
#[derive(Debug, Default)]
struct OrderWindow {
    /// How many registry entries this window has taken in.
    taken: usize,
    /// The registry's `OrderRegistry::frees` when it took them in: every live core's stays 0.
    frees: u64,
    /// The registry orders still published, ascending by index.
    kept: Vec<Kept>,
    /// The venue and the account every kept row was built with: a row names both, so one that moved rebuilds them all.
    venue: Option<vike_model::Venue>,
    account: Option<AccountLabel>,
    /// The core's mount epoch every kept row was built at (`CoreCold::mount_epoch`), `None` while no owner is named: a
    /// row names its live minting mount, so a mount or an unmount rebuilds them all.
    mounts_epoch: Option<u64>,
    /// What the last walk read, while nothing it reads can have moved but these ([`Unmoved`]): the next publish hands
    /// the kept rows on without walking them. `None` after a walk with no clock or with a modify in flight.
    unmoved: Option<Unmoved>,
    /// The core clock at which the next walk sweeps, as the last walk left the window: the oldest ended kept order's
    /// hour plus the sweep's minute, `None` while none has ended ([`OrderWindows::sweep_due`]).
    sweep_at: Option<i64>,
}

/// **The registry and the clock as one [`OrderWindow`] walk left them**: while every fact here stands and the clock is
/// short of the window's next sweep ([`OrderWindow::sweep_at`]), the next walk would find what this one found. No order
/// written, registered, lent or freed (`OrderRegistry::writes`, `frees`, `span`) and no modify in flight (a pending
/// price moves on the clock alone: `Engine::modifies_pending`). A refusal's error moves with a registry write
/// (`Engine::note_rejection` runs where the fold lent the order), and the venue and the account are checked before it.
#[derive(Debug, Clone, Copy)]
struct Unmoved {
    writes: (u64, u64),
    frees: u64,
    span: usize,
}

/// One published registry order.
#[derive(Debug)]
struct Kept {
    index: usize,
    /// The core clock's reading at the publish that first found the order ended (`None` while it has not).
    ended: Option<i64>,
    /// The row the last publish carried and the registry write stamp it was built at; `None` until a publish builds it.
    row: Option<((u64, u64), Arc<OrderView>)>,
}

impl Kept {
    fn new(index: usize) -> Self {
        Kept { index, ended: None, row: None }
    }

    /// Bring the row up to date with its order, rebuilding it only when the order moved (the module doc); the order's
    /// status, `None` when the registry holds no order at the index.
    fn refresh<C: ExecutionClient>(
        &mut self,
        engine: &Engine<C>,
        account: &Option<AccountLabel>,
        mount_of: Option<&dyn Fn(Option<OrderCoreId>, OrderIdKey) -> Option<MountId>>,
    ) -> Option<OrderStatus> {
        let Some(stamp) = engine.registry.write_stamp(self.index) else {
            self.row = None;
            return None;
        };
        // the row's order by the registry's own key at its index (the row holds the published text)
        if let Some((built, row)) = &self.row
            && *built == stamp
            && let Some(order_client_id) = engine.registry.key_at(self.index)
            && row.error.as_ref()
                == super::build::order_rejection(engine, &order_client_id, row.status)
            && row.pending_price
                == super::build::order_pending_price(engine, &order_client_id, row.status)
        {
            return Some(row.status);
        }
        let row = super::build::order_view(engine, account, self.index, mount_of)?;
        let status = row.status;
        self.row = Some((stamp, Arc::new(row)));
        Some(status)
    }
}

impl OrderWindows {
    /// The core clock's reading of the message being folded: what an ended order's hour is counted on.
    pub fn clock(&mut self, now_ms: i64) {
        self.now_ms = now_ms;
    }

    /// The reading [`Self::clock`] last stored: the core clock's reading of the message folded last, `None` before
    /// the first. The trading-status cache stamps its `since_ms` from it (`crate::runtime`'s `trading_status.rs`).
    pub(crate) fn now_ms(&self) -> Option<i64> {
        (self.now_ms != NO_CLOCK).then_some(self.now_ms)
    }

    /// The core clock at which the next publish's walk lets ended orders go, as the last publish left every window:
    /// the earliest window's sweep, `None` while no published order has ended. A core that publishes nothing else
    /// publishes then (`crate::runtime`'s `clock_flags_due_in`), so an ended order never outlives its hour unseen.
    pub(crate) fn sweep_due(&self) -> Option<i64> {
        self.engines.iter().filter_map(|w| w.sweep_at).min()
    }

    /// Push onto `out` the rows the `at`-th engine publishes, in registry order, its account `account`: its window
    /// brought up to date as of [`Self::clock`] (the orders registered since the last publish taken in, the rows of
    /// those that moved rebuilt, an ended one's hour started, the ended ones past their hour let go once the oldest is
    /// [`ENDED_ORDER_SWEEP_MS`] past it). `mounts` answers the live mount that minted an order of the `at`-th engine,
    /// by its number and key, as of the core's mount epoch `mounts_epoch`; with no epoch no owner is named and `mounts`
    /// is never asked (the module doc).
    pub(crate) fn publish<C: ExecutionClient>(
        &mut self,
        at: usize,
        engine: &Engine<C>,
        account: &Option<AccountLabel>,
        mounts: &dyn Fn(usize, Option<OrderCoreId>, OrderIdKey) -> Option<MountId>,
        mounts_epoch: Option<u64>,
        out: &mut Vec<Arc<OrderView>>,
    ) {
        if self.engines.len() <= at {
            self.engines.resize_with(at + 1, OrderWindow::default);
        }
        let now = self.now_ms();
        let window = &mut self.engines[at];
        let registry = &engine.registry;
        // A registry that shrank is no core's (a test assigns the field), and one that FREED an order since (a history
        // core's, `OrderRegistry::free_finished`) may have moved every later index: take it in again. Its indices run
        // to `OrderRegistry::span`, a freed order's hole among them (no stamp: `Kept::refresh` lets it go).
        if registry.span() < window.taken || registry.frees() != window.frees {
            *window = OrderWindow { frees: registry.frees(), ..OrderWindow::default() };
        }
        if window.venue != Some(engine.venue)
            || window.account != *account
            || window.mounts_epoch != mounts_epoch
        {
            window.venue = Some(engine.venue);
            window.account.clone_from(account);
            window.mounts_epoch = mounts_epoch;
            window.kept.iter_mut().for_each(|kept| kept.row = None);
            window.unmoved = None;
        }
        // Nothing the walk reads moved since the last one: it would keep and build what it did, so its rows go again.
        let unmoved = window.unmoved.zip(now).is_some_and(|(u, now)| {
            window.sweep_at.is_none_or(|at| now < at)
                && u.writes == registry.writes()
                && u.frees == registry.frees()
                && u.span == registry.span()
                && !engine.modifies_pending()
        });
        if !unmoved {
            let mount_of = |number, key| mounts(at, number, key);
            let mount_of = mounts_epoch
                .map(|_| &mount_of as &dyn Fn(Option<OrderCoreId>, OrderIdKey) -> Option<MountId>);
            window.walk(engine, account, mount_of, now);
        }
        out.reserve(window.kept.len());
        out.extend(
            window.kept.iter().filter_map(|kept| kept.row.as_ref().map(|(_, row)| Arc::clone(row))),
        );
    }
}

impl OrderWindow {
    /// [`OrderWindows::publish`]'s walk of the window at the clock `now`: the orders registered since taken in, the
    /// live ones let go taken back, each kept row brought up to date, an ended one's hour started and the ended ones
    /// past it let go once the oldest is [`ENDED_ORDER_SWEEP_MS`] past it; then what it read, for the next publish.
    fn walk<C: ExecutionClient>(
        &mut self,
        engine: &Engine<C>,
        account: &Option<AccountLabel>,
        mount_of: Option<&dyn Fn(Option<OrderCoreId>, OrderIdKey) -> Option<MountId>>,
        now: Option<i64>,
    ) {
        let registry = &engine.registry;
        self.kept.extend((self.taken..registry.span()).map(Kept::new));
        self.taken = registry.span();
        readmit_live(&mut self.kept, registry.live_positions());
        let past = |now: i64, ended: Option<i64>, by: i64| {
            ended.is_some_and(|at| now.saturating_sub(at) >= ENDED_ORDER_PUBLISH_MS + by)
        };
        let sweep = now
            .is_some_and(|now| self.kept.iter().any(|k| past(now, k.ended, ENDED_ORDER_SWEEP_MS)));
        self.kept.retain_mut(|kept| {
            let Some(status) = kept.refresh(engine, account, mount_of) else {
                return now.is_none();
            };
            let Some(now) = now else { return true };
            kept.ended = status.is_terminal().then_some(kept.ended.unwrap_or(now));
            !(sweep && past(now, kept.ended, 0))
        });
        self.sweep_at = self
            .kept
            .iter()
            .filter_map(|k| k.ended)
            .min()
            .map(|at| at.saturating_add(ENDED_ORDER_PUBLISH_MS + ENDED_ORDER_SWEEP_MS));
        self.unmoved = (now.is_some() && !engine.modifies_pending()).then(|| Unmoved {
            writes: registry.writes(),
            frees: registry.frees(),
            span: registry.span(),
        });
    }
}

/// Put back into the ascending `kept` every one of the ascending `live` positions it lacks: an order the window let
/// go after it ended, made live again since. One pass over both lists.
/// shortcut: a record written straight to `Liquidated` (not live, not ended) over a let-go key is not taken back;
/// no write site does that today, so upgrade when one does.
fn readmit_live(kept: &mut Vec<Kept>, live: impl Iterator<Item = usize>) {
    let mut at = 0;
    for index in live {
        while kept.get(at).is_some_and(|k| k.index < index) {
            at += 1;
        }
        if kept.get(at).is_none_or(|k| k.index != index) {
            kept.insert(at, Kept::new(index));
        }
        at += 1;
    }
}

#[cfg(test)]
#[path = "order_window_tests.rs"]
mod order_window_tests;
