//! HOT: a declared mount's reads on the backtest path: its bar rows and leg values kept in its slot's broker from
//! step to step (`lend_bar_views_in_slot`, `keep_bar_views_in_slot`, `followed_bar_views`, `ready_view_rows`), the
//! venue a declared leg resolves to (`leg_venue`: every order on a core where a mount declared a leg) and the route
//! a strategy's order lowers by (`strategy_route`: every order). The role's contract and its rare code:
//! `crates/vike-core/src/runtime/cold/views.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount `slot`'s bar rows and leg values lent into its step broker, in its slot, for a step or a delivery whose
    /// legs' positions and prices are the hook's to ask (`StepLane::DeclaredBar`, `StepLane::DeclaredTick`, a fill's
    /// `LiveBroker::filling`): its rows made ready ([`Self::ready_view_rows`]), then [`Self::keep_bar_views_in_slot`].
    ///
    /// Out of line: in `deliver_to_slot`, which both delivery loops take in line, the tables' value and its writes laid
    /// out the whole loop anew for a mount that declared none (F0 2026-12-12 with the tables keyed by handle:
    /// tick-core 100 +5 instr/order, core-count +7/fill, all spills and jumps).
    ///
    /// How often: once per delivery to a declared slot (`deliver_to_slot_as`: each order event and each fill a declared
    /// mount hears) and once per rare bar step or tick step that lends a declared mount its extras
    /// (`lend_step_extras`); never for a mount that declared no leg.
    #[inline(never)]
    pub(crate) fn lend_bar_views_in_slot(&mut self, slot: usize) {
        self.ready_view_rows(slot);
        self.keep_bar_views_in_slot(slot);
    }

    /// **A declared hook's tables** (a plain step's, `CoreThread::step_heard_plain_declared`, and a rare step's, a
    /// tick step's and an order event's, [`Self::lend_bar_views_in_slot`]; the slot's rows ready): slot `slot`'s step
    /// broker's bar rows and leg values made this hook's, and NOT its positions and prices, which the hook answers when
    /// the strategy asks (`broker/slot.rs`'s `StepQuotes`). The rows the slot's last hook left in the broker are KEPT
    /// while each still names its series' buffer and the leg values are the slot's: each history moved to its series'
    /// length ([`BarHistory::follow`]: what a clone would be, no refcount taken or dropped); else they are written
    /// anew. A plain step leaves them in place, and so does every other hook while a history run of several engines
    /// steps (`CoreCold::keep_bar_views`); else a hook's end lets them go (a quiet delivery empties them, a drain's
    /// park empties them), and so does the run's end ([`Self::release_kept_views`]), so no broker holds a series'
    /// buffer past the run. A debug build writes the tables the long way too, compares the bar rows, and lends its
    /// positions and prices, so every answer at the ask is compared with its row.
    ///
    /// While a history run keeps them and neither the plan generation nor the series filed moved since they were last
    /// kept or written, the rows are the slot's still and each only follows its series by the id kept with it
    /// ([`Self::followed_bar_views`]), no row or name walked; that check is the call's line, the rest out of it
    /// ([`Self::keep_bar_views_long`]: sharing its frame, the check saved and restored six registers a keep).
    ///
    /// How often: once per declared hearer's plain step of a history run (`step_heard_plain_declared`) and once per
    /// [`Self::lend_bar_views_in_slot`]; never for a mount that declared no leg.
    #[inline]
    pub(crate) fn keep_bar_views_in_slot(&mut self, slot: usize) {
        if !self.followed_bar_views(slot) {
            self.keep_bar_views_long(slot);
        }
        #[cfg(debug_assertions)]
        self.debug_check_kept_views(slot);
    }

    /// [`Self::keep_bar_views_in_slot`]'s fast path: `true` when slot `slot`'s broker's bar rows were kept or written
    /// at this plan generation and series count in a history run that keeps them (`MountBroker::views_at`), its leg
    /// values are the slot's, and each row still names its kept series' buffer, now moved to that series' length;
    /// `false`, and the rows may be part moved (the long check or the write takes them whole), otherwise.
    ///
    /// How often: once per [`Self::keep_bar_views_in_slot`].
    #[inline]
    fn followed_bar_views(&mut self, slot: usize) -> bool {
        let CoreThread { hot: CoreHot { mount_brokers, bars, plan_gen, .. }, cold, .. } = self;
        let Some(Some(mb)) = mount_brokers.get_mut(slot) else { return false };
        if !cold.keep_bar_views
            || mb.views_at != Some((*plan_gen, bars.len()))
            || mb.broker.bar_views.len() != mb.view_series.len()
        {
            return false;
        }
        let same_values = match (&mb.broker.leg_values, cold.mount_leg_values.get(slot)) {
            (Some(kept), Some(values)) => Arc::ptr_eq(kept, values),
            _ => false,
        };
        if !same_values {
            return false;
        }
        // a `for`, not `Iterator::all`: that one stayed a call of its own (52 instructions a keep)
        let series = bars.as_slice();
        for ((_, history), &id) in mb.broker.bar_views.iter_mut().zip(&mb.view_series) {
            if !history.follow(&series[id].closed) {
                return false;
            }
        }
        true
    }

    /// Mount `slot`'s [`ViewRow`]s kept at this plan generation (`CoreCold::mount_view_rows`), else resolved now; a debug
    /// build resolves them afresh and asserts the kept ones equal them (`runtime/plans.rs`).
    ///
    /// How often: once per declared hearer's plain step of a history run (`step_heard_plain_declared`) and once per
    /// [`Self::lend_bar_views_in_slot`]: one generation compare while the slot's rows stand.
    pub(crate) fn ready_view_rows(&mut self, slot: usize) {
        match self.cold.mount_view_rows.get(slot) {
            Some((at, rows)) if *at == self.hot.plan_gen => {
                debug_assert_eq!(
                    **rows,
                    *self.view_rows_now(slot),
                    "slot {slot}'s view rows moved with no writer moving the plan generation"
                );
            }
            _ => self.resolve_view_rows(slot),
        }
    }

    /// **THE one rule for "which venue does this declared leg live on".**
    ///
    /// A `MountLeg::at(symbol, venue)` names its venue; a `MountLeg::same_venue(symbol)` does not, and
    /// falls back to `fallback`.
    ///
    /// ⚠ It exists because the READ side and the WRITE side each had their OWN copy of that
    /// fallback and the two copies DISAGREED. [`Self::declared_views`] fell back to the MOUNT's
    /// venue; [`Self::resolve_intent_key`] falls back to whatever `drain_broker` passed it, which
    /// is the DRAIN's venue. On the bar and tick lanes those are the same string, so nothing showed
    /// — but on the order-event and fill lanes the drain venue is the EVENT's venue, which on a
    /// cross-venue mount is routinely foreign.
    ///
    /// The concrete failure that made this one function: a mount on binance/BTCUSDT declaring
    /// `MountLeg::at("ETHUSDT", vike_model::Venue::Bybit)` and `MountLeg::same_venue("SOLUSDT")`. A hedge fill
    /// arrives on bybit/ETHUSDT; inside `on_fill` the strategy reads SOLUSDT's `position` — served
    /// from BINANCE's engine — then submits SOLUSDT, which routes to BYBIT. Read and write land in
    /// different books, silently, with no error anywhere.
    ///
    /// Both callers pass the SAME `fallback`, so they cannot diverge again: there is one rule and
    /// one place it lives.
    ///
    /// ⚠ **But AGREEING is not the same as being RIGHT, and the first version of this rule agreed
    /// on the wrong answer.** It resolved a `venue: None` leg to `fallback` — the DRAIN's venue —
    /// on both sides. Run the scenario above through that: the hedge fill arrives on bybit, so the
    /// `same_venue("SOLUSDT")` leg resolves to BYBIT for the read *and* the write. They match, the
    /// stated rule holds, and both are wrong — `MountLeg::same_venue` is documented as "a leg on
    /// the mount's OWN venue", SOLUSDT's position is on binance, and the submitted order goes to an
    /// exchange the mount never named. Measured, not reasoned: `position(SOLUSDT)` read `0.0`
    /// against a seeded `11.0`, and the order landed on the hedge client.
    ///
    /// So a DECLARED leg with no venue of its own resolves to the MOUNT's venue, which is what the
    /// constructor means. `fallback` still answers for a symbol that is not a declared leg at all —
    /// the mount's own symbol, which the reads read on the mount's venue and for which
    /// [`Self::resolve_intent_key`] passes the mount's venue as `fallback` (step 12 of the one
    /// broker plan: `""` is the mount's own), and an undeclared symbol the order path is about to
    /// refuse.
    ///
    /// Byte-identical on the bar and tick lanes, which is where every shipped mount lives today: a
    /// same-venue leg's bar arrives on the mount's own venue, so `fallback` already WAS that venue
    /// and the two spellings pick the same string. Only a dispatch whose venue is foreign — a
    /// cross-venue fill or order event — changes, and only to the venue the leg was declared on.
    ///
    /// `a_same_venue_leg_reads_and_writes_the_same_book` is the gate, and it asserts BOTH halves
    /// land on the mount's venue rather than merely landing together — agreement alone is what the
    /// previous rule already had.
    ///
    /// `name` is the leg's name as its KEY (`MountLeg::name_key`, interned where the leg was declared; a strategy
    /// order's, interned where its text entered), so the leg is found by handle and no text is read.
    ///
    /// How often: once per order a strategy places on a core where a mount declared a leg (`resolve_intent_key`, behind
    /// `RARE_MOUNT_MULTI`), and once per leg wherever a declared mount's tables or status rows are built
    /// ([`Self::view_rows_now`], [`Self::leg_rows_of`], [`Self::leg_values_of`], [`Self::declared_views_long`],
    /// `view_keys_of`, `leg_engines_of`, `mount_trading_of`, `mount_sits_on`); never on a core where no mount declared
    /// a leg.
    pub(crate) fn leg_venue(
        &self,
        mount_index: usize,
        name: vike_marketdata::Symbol,
        fallback: vike_model::Venue,
    ) -> vike_model::Venue {
        let Some(leg) = self.hot.mount_symbols[mount_index].iter().find(|l| l.name_key == name)
        else {
            // Not a declared leg: the dispatching series is the right default.
            return fallback;
        };
        if let Some(v) = leg.venue {
            return v;
        }
        // A declared `same_venue` leg: the MOUNT's own venue, by definition of the constructor.
        // A transiently-taken slot leaves that unknown, and guessing is what this method exists to
        // stop, so it declines to the caller's default — `declared_views` already returns empty in
        // that state, and no call site can reach it (each restores the mount before draining).
        self.hot.mounts[mount_index].as_ref().map_or(fallback, |m| m.venue)
    }

    /// **The route a strategy intent of mount `mount_index` lowers by**: [`EngineRoute::Mount`], unless the
    /// intent names an ACCOUNT of the mount's own venue other than the mount's (a leg on another account of
    /// its venue, decision 0293). `EngineRoute::Mount` keeps the mount's own book on its own exchange and
    /// never consults the payload's account there, so such an intent lowers onto that account's engine
    /// ([`EngineRoute::Engine`]), or by the payload ([`EngineRoute::Payload`]) when no engine runs that
    /// account, which refuses it in words rather than placing it on the mount's book. A foreign venue's
    /// account is the payload's to resolve, as before. Order cadence: one match and, for an intent naming
    /// an account, one route-key lookup.
    ///
    /// How often: once per strategy intent lowered (`lower_drained_submit`, `lower_strategy_intent`,
    /// `lower_told_intent`) and once more per intent journaled (`journal_strategy_intent_then`): every order a strategy
    /// places.
    pub(crate) fn strategy_route(&self, mount_index: usize, intent: &OrderIntent) -> EngineRoute {
        // a verb that opens on one book, the core's own table (`OrderIntent::account_address`): a submit, a bracket, an
        // order list, a combo, an arm, an exercise; every other verb keeps the mount's route
        let vike_model::OrderIntentAccount::OneBook { venue, account, .. } =
            intent.account_address()
        else {
            return EngineRoute::Mount(mount_index);
        };
        // an intent naming no account (most) keeps the mount's route with no engine read
        let Some(label) = account else {
            return EngineRoute::Mount(mount_index);
        };
        let mount_engine = self.mount_engine(mount_index);
        let engine_venue = self.engine(mount_engine).venue;
        if engine_venue != venue {
            return EngineRoute::Mount(mount_index);
        }
        let key = mount_account(engine_venue, Some(*label));
        match self.engine_index_for_route_key(key) {
            Some(i) if i == mount_engine => EngineRoute::Mount(mount_index),
            Some(i) => EngineRoute::Engine(i),
            None => EngineRoute::Payload,
        }
    }
}
