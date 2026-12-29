//! HOT: the broker drain's backtest path, every step and order of a usual run: the drain's door (`drain_broker`,
//! `drain_broker_buffered`), its opening (`drain_opening`, `drain_at`), the fast path of one submission
//! (`drain_submission_alone`), the one body of a submission (`drain_submission`), an intent's key
//! (`resolve_intent_key`) and the fast path's lowering (`lower_drained_submit`, `lower_strategy_with`). The role's
//! contract and its shared types: `crates/vike-core/src/runtime/strategy_drive/broker_drain.rs`; the general drain,
//! the refusals, the leverage cap and the account rules: `crates/vike-core/src/runtime/cold/broker_drain.rs`.

use crate::runtime::cold::broker_drain::{place_heard, submission_terms_refusal};
#[cfg(test)]
use crate::runtime::strategy_drive::broker_drain::DRAINED_PLAIN;
use crate::runtime::strategy_drive::broker_drain::{
    DrainAt, DrainVenue, OpeningHold, lower_drained_submission,
};
use vike_risk::OrderShape;
// The verb tables the drain reads per buffered verb, as constants (decision 0311): the trading status of each and
// whether it opens whatever its legs do.
use vike_model::{OrderIntentKind, OrderIntentStatus, OrderStrategyId};

use super::*;

/// Whether the trading status judges `kind` WHOLE at the drain (`OrderIntentKind::status_judged`'s `Whole`); `false` for
/// a verb judged at its fire (only on what the gate there cannot see). Read in a `const` block, so it costs nothing.
///
/// How often: never at run time: it is evaluated in a `const` block of each drain arm that judges a verb, the fast
/// path's submission (every order of a usual run) among them.
pub(in crate::runtime) const fn judged_whole(kind: OrderIntentKind) -> bool {
    matches!(kind.status_judged(), OrderIntentStatus::Whole)
}

/// Whether `ctx` buffered nothing past its submissions: no bracket, order list, combo, modify, cancel, emulation arm or
/// mass cancel, each buffer asked. The GENERAL drain's quiet test and its return after the submissions; a lane the drain
/// gains joins it. Asked of the buffers there, never of the broker's one bit: the lanes below read the same lengths, so
/// the compiler makes this test the bracket lane's own guard (with the bit in its place every general drain built and
/// dropped an empty bracket drain, 16 instructions a drain, measured 2026-12-25). The drain's DOOR, which decides the
/// fast path, asks the bit (`CoreThread::drain_broker_buffered`).
///
/// How often: once per drain whose hook buffered a verb, in a debug build's assertion at the drain's door (every order
/// of a usual run), and once or twice per general drain.
pub(in crate::runtime) fn quiet_past_submissions(ctx: &LiveBrokerState) -> bool {
    ctx.brackets.is_empty()
        && ctx.order_lists.is_empty()
        && ctx.combos.is_empty()
        && ctx.modifications.is_empty()
        && ctx.cancels.is_empty()
        && ctx.order_emulation_arms.is_empty()
        && !ctx.mass_cancel
}

/// Whether a strategy's intent names an ACCOUNT (a leg named by its account, decision 0293): any verb whose book the
/// core's own table says it names (`OrderIntent::account_address`) and that carries one.
///
/// How often: once per strategy lowering: every order the fast path lowers on a core with no journal (most orders of a
/// usual run), and each lowering of the general drain, the told lane and a journaling core. `#[inline]`: in line, a
/// submit's answer folds to one test of its account; left out of line (a call of 11 instructions on every plain
/// order) where the drain's copies grew (callgrind of `backtestscore core`, 2026-12-27).
#[inline]
pub(in crate::runtime) fn intent_names_an_account(intent: &OrderIntent) -> bool {
    use vike_model::OrderIntentAccount as A;
    match intent.account_address() {
        A::OneBook { account, .. } | A::Reducing { account, .. } => account.is_some(),
        A::EachLeg | A::ByOrder | A::ByArm => false,
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Resolve ONE buffered intent's target symbol against the mount's declaration.
    ///
    /// - This mount declared no extra symbols (every mount when `any_mount_multi` is false, and every
    ///   mount whose strategy declares no `symbols`) ⇒ the mount's own symbol for an intent that
    ///   names none (`""`) or names it;
    ///   one naming ANOTHER symbol ⇒ `None`, REFUSED (a mount that declares nothing trades its own
    ///   and nothing else; live multi-symbol mounts lift this by declaring).
    /// - This mount DID declare, and the intent named its own symbol or a declared one ⇒ that
    ///   symbol. This is the whole point of the lane.
    /// - This mount DID declare, and the intent named nothing (`""`) ⇒ the MOUNT's own symbol
    ///   (decision 0277's rule 1), whichever series dispatched: on a leg's bar or fill the drain series
    ///   is the leg's, and `""` never meant the leg.
    /// - This mount declared, and the intent named something ELSE ⇒ `None`, the order is REFUSED.
    ///
    /// The refusal is deliberate. Silently rewriting a symbol to the mount's own is exactly the bug
    /// this program exists to remove (`multi_symbol_routing.rs`): it turns "trade X" into "trade Y"
    /// with no signal, which the order language's `Tactics::on` made one call away. Shipped
    /// strategies name `""` or the mount's own symbol (a live bar carries its series' symbol, and
    /// `crates/vike-strategy/src/file/params_check.rs`'s `misrouted_params` refuses a params symbol
    /// that is not the mount's), so they route as before.
    ///
    /// **By KEY, no text**: `requested` is the handle the verb interned where the strategy's text entered
    /// (`BufferedSubmit::symbol`), `drain_symbol` the drain series' own, the mount's own symbol its typed key
    /// (`CoreCold::mount_vs`) and a leg its name's handle (`MountLeg::name_key`), so each test is an `Option` test and
    /// handle compares (a pointer first). The answer is one of those handles; everything after the drain reads the
    /// order by it ([`CoreHot::submit_names`]).
    ///
    /// `drain_symbol` is the DRAIN series' symbol, the mount's own on a mount that declared nothing; on a
    /// declared mount the own symbol comes from its slot (the drain's for a transiently-taken slot, which no
    /// call site reaches).
    ///
    /// **The VENUE the resolved symbol trades on for this mount** is the key's other half.
    ///
    /// A declared leg may name a DIFFERENT venue (`MountLeg::at`) — that is what makes a
    /// cross-exchange strategy possible: an xEMM maker rests on one venue and hedges on another,
    /// so its two legs cannot share a venue by construction. Anything not declared, or declared
    /// without a venue, uses the mount's own (`drain_venue`) — so the whole path is one bool read when no mount
    /// declared anything.
    ///
    /// Downstream is ALREADY venue-aware: the lowering routes a leg declared on a FOREIGN venue by the request's
    /// venue (`EngineRoute::Mount` defers to the payload there) and every adapter forwards the request verbatim, so
    /// the venue stamped here is the one the order reaches.
    ///
    /// The mount's OWN symbol, unless a leg declares it on another venue, trades on the mount's own
    /// venue whichever series dispatched: `""` is the mount's own (rule 1), so its venue is too.
    ///
    /// How often: once per buffered verb the drain resolves: every order of a usual run (the fast path's submission),
    /// and each verb of the general drain and of a rebalance.
    pub(crate) fn resolve_intent_key(
        &self,
        mount_index: usize,
        requested: Option<vike_marketdata::Symbol>,
        drain_symbol: vike_marketdata::Symbol,
        drain_venue: vike_model::Venue,
    ) -> Option<vike_model::InstrumentKey> {
        let symbol = self.resolve_intent_symbol_of(mount_index, requested, drain_symbol)?;
        let venue = if self.rare & RARE_MOUNT_MULTI != 0 {
            let own_venue = self.hot.mounts[mount_index]
                .as_ref()
                .filter(|_| self.mount_v(mount_index).symbol == symbol)
                .map_or(drain_venue, |m| m.venue);
            self.leg_venue(mount_index, symbol, own_venue)
        } else {
            drain_venue
        };
        Some(vike_model::InstrumentKey { venue, symbol })
    }

    /// [`Self::resolve_intent_key`]'s symbol rule, by handle.
    ///
    /// How often: once per [`Self::resolve_intent_key`]: every order of a usual run.
    fn resolve_intent_symbol_of(
        &self,
        mount_index: usize,
        requested: Option<vike_marketdata::Symbol>,
        drain_symbol: vike_marketdata::Symbol,
    ) -> Option<vike_marketdata::Symbol> {
        if self.rare & RARE_MOUNT_MULTI == 0 || self.hot.mount_symbols[mount_index].is_empty() {
            return match requested {
                Some(r) if r != drain_symbol => None,
                _ => Some(drain_symbol),
            };
        }
        let declared = &self.hot.mount_symbols[mount_index];
        let own = self.hot.mounts[mount_index]
            .as_ref()
            .map_or(drain_symbol, |_| self.mount_v(mount_index).symbol);
        match requested {
            None => Some(own),
            Some(r) if r == own => Some(own),
            Some(r) if declared.iter().any(|l| l.name_key == r) => Some(r),
            Some(_) => None,
        }
    }

    /// Whether the core HOLDS a strategy order carrying `release` on the leg `name` (its key, on `venue`) until the
    /// release (`held_release.rs`), where the cap judges it instead of here: every release but a time-only
    /// one the order's engine's venue holds itself (`release_held_by_venue`), which is judged here. In line, so an
    /// order with no release (most) pays one test and no call; the rest is [`Self::held_until_release_of`].
    ///
    /// How often: once per buffered submission that is not PLAIN (a reduce-only limit, a trigger, trailing or timed
    /// kind): its one test of the release; the call behind it only for an order that carries one.
    #[inline]
    fn held_until_release(
        &self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: vike_marketdata::Symbol,
        release: Option<vike_model::OrderRelease>,
    ) -> bool {
        release.is_some_and(|release| self.held_until_release_of(mount_index, venue, name, release))
    }

    /// Mint → RiskGate → client for each buffered submission, then resolve buffered modifications
    /// (the mount's id → order client id) and route them. Shared by the bar path ([`Self::moment_steps`]) and the tick
    /// path ([`drive_strategy_tick`]) so all order construction flows through the ONE hot-path literal
    /// and the ONE live path. Submits are processed before modifications so a submit-then-modify
    /// within the SAME handler call resolves against the id filed this call; an id names one order for ever, so a
    /// cancel of an older order and a place in one hook never reach each other's order.
    ///
    /// `venue`/`symbol` are the DRAIN SERIES — whichever series this dispatch was about; `venue` is asked on the
    /// slow path only, so a quiet step or delivery reads no venue at all. They are
    /// the default target of a symbol-less intent of a mount that declares no legs (a mount with legs
    /// sends it to its own symbol, [`Self::resolve_intent_key`]); an id is the MOUNT's whatever the series.
    ///
    /// The mount's id counter the hook was lent ([`LiveBrokerState::ids`]) comes back here first, before anything is
    /// judged, so a nested hook of the drain and the next hook mint above every id this one minted.
    ///
    /// `mount_index` is the buffering mount's index into `self.hot.mounts` / `self.hot.mount_states` — every
    /// call site already has it on hand (it is how the mount was found/taken in the first place).
    /// Portfolio-observer PR-4 T5: while that mount is [`MountState::Pending`] (only reachable when
    /// [`CoreConfig::readiness_gate`] is on — every mount is `Ready` immediately otherwise), the
    /// ENTIRE buffered `ctx` — submissions, brackets, order lists, modifications, cancels,
    /// conditionals, mass_cancel — is DISCARDED right here, before any of it reaches `apply_intent`. The strategy
    /// hook that filled `ctx` already ran at the call site (warmup/observation is unaffected); only
    /// the order OUTPUT of this one dispatch is dropped. This is a single choke point rather than a
    /// check duplicated at each of the six call sites, and it leaves NO residue by construction: `ctx`
    /// is drained in place (each buffer emptied as it is lowered), and what an early return here leaves
    /// is cleared, with the broker's buffered field, by whoever keeps `ctx` after it (a slot broker's
    /// `park_mount_broker`, a hook broker's `park_broker`, both `LiveBrokerState::clear_buffers`), or
    /// dropped with a fresh one — nothing can accumulate across ticks regardless of how many consecutive
    /// dispatches stay Pending.
    ///
    /// `#[inline]`: most steps and deliveries buffer nothing, publish no forecast and read no input, and then the
    /// whole drain below is what this gate does (`dirty`, unless the mount is not yet priced); everything else runs it.
    /// Returns whether the hook was that quiet one (it buffered nothing and read no input), so a caller that keeps the
    /// broker (the bar step's `park_mount_broker`) does not ask again. `symbol` is the drain series' key, held by every
    /// caller (a step's or a delivery's series, a hook's mount), so no drain reads text.
    ///
    /// How often: once per hook a mount was lent a broker for: every bar step, tick, order event and fill delivered to
    /// a mount of a usual run; a quiet one (nothing buffered, no input read) ends here.
    #[inline]
    pub(in crate::runtime) fn drain_broker(
        &mut self,
        ctx: &mut LiveBrokerState,
        venue: DrainVenue,
        symbol: vike_marketdata::Symbol,
        now: i64,
        mount_index: usize,
    ) -> bool {
        if ctx.inputs.is_none() && !ctx.buffers_anything() {
            if self.hot.mount_states[mount_index] != MountState::Pending {
                self.hot.dirty = true;
            }
            return true;
        }
        self.drain_broker_buffered(ctx, venue, symbol, now, mount_index);
        false
    }

    /// [`Self::drain_broker`]'s body: a hook that buffered a verb or a forecast, or read an input. The opening
    /// ([`Self::drain_opening`]), then a hook that buffered ONE submission and nothing past it (most hooks that place: a
    /// `place`) takes [`Self::drain_submission_alone`], in line here, and every other the general drain
    /// ([`Self::drain_buffered_general`]). Both judge and lower a submission through one body
    /// ([`Self::drain_submission`]), so the two cannot differ in a refusal or a record. `symbol` is the drain series'
    /// key. `#[cold]`: its call stays out of every quiet step's line.
    ///
    /// How often: once per hook that buffered a verb or a forecast or read an input: every step that places an order in
    /// a usual run (order cadence); never for a quiet step.
    #[cold]
    #[inline(never)]
    fn drain_broker_buffered(
        &mut self,
        ctx: &mut LiveBrokerState,
        venue: DrainVenue,
        symbol: vike_marketdata::Symbol,
        now: i64,
        mount_index: usize,
    ) {
        // the core clock's one floor (`seen_clock`), here so no hook's or delivery's line pays for it: what a lent hook or
        // an order event's delivery placed is born no earlier than the close of the newest bar its mount was lent; a
        // step, a tick and an `on_fill` keep their own time
        let seen = matches!(venue, DrainVenue::Lent | DrainVenue::Of(_));
        let Some((venue, stale)) = self.drain_opening(ctx, venue, symbol, mount_index) else {
            return;
        };
        // Whether the hook buffered nothing past its submissions, as ONE bit
        // (`LiveBrokerState::buffered_past_submissions`, which the one door to those seven buffers sets), read where the
        // seven were asked: the fast path's whole question. Read before the drain takes a row out of any of the seven,
        // so the bit says what they hold: a debug build asks them and asserts it (a row buffered past the door would be
        // skipped by the fast path, and lost).
        let quiet = !ctx.buffered_past_submissions;
        debug_assert_eq!(
            quiet,
            quiet_past_submissions(ctx),
            "the broker's bit for a verb past its submissions says what those seven buffers hold"
        );
        // A step that buffered no verb (most bars, most deliveries) has nothing below to judge or lower: what the loops
        // would leave is `dirty`, and the input's staleness above is judged whatever was buffered.
        if ctx.submissions.is_empty() && quiet {
            self.hot.dirty = true;
            return;
        }
        let now = if seen { self.seen_clock(mount_index, now) } else { now };
        let at = self.drain_at(mount_index, venue, symbol, now, stale);
        // a white-box test's word (`CoreCold::drain_general`): the general drain, the twin the fast path is compared with
        #[cfg(test)]
        if self.cold.drain_general {
            self.drain_buffered_general(ctx, at);
            return;
        }
        if ctx.submissions.len() == 1 && quiet {
            self.drain_submission_alone(ctx, at);
        } else {
            self.drain_buffered_general(ctx, at);
        }
    }

    /// [`Self::drain_broker_buffered`]'s fast path: ONE submission buffered and nothing else past the submissions.
    /// Exactly what the general drain ([`Self::drain_buffered_general`]) does for it (the same body, then `dirty`, as
    /// its return after the submissions), without its loop and its other lanes. In line: one caller.
    ///
    /// **THE ONE FORK OF THE PLAIN ORDER PATH** (the owner's order of 2026-12-25) is here, before anything an order
    /// meets: a PLAIN row (`BufferedSubmit::plain` and not reduce-only: a market order or a limit at a finite price,
    /// `Gtc`, with no trigger, no release and no term a drain rule reads) takes the body's `PLAIN` copy
    /// ([`Self::drain_submission`]), which asks nothing an order kind brings, down to its lowering
    /// ([`Self::lower_drained_submit`], `lower_submit_as`'s `PLAIN`); a plain row that is a reduce-only MARKET order
    /// (a strategy's market close, `Tactics::send_close`'s) takes the `PLAIN` copy that is `REDUCE_ONLY`, out of line
    /// ([`Self::drain_submission_plain_reduce_only`]), which judges the flag wherever the body that is not `PLAIN`
    /// does; every other row takes the body that is not `PLAIN`. One
    /// test of two bytes of the row for a plain order that is not reduce-only, as before.
    ///
    /// ⚠ **It is the ONLY guard of the engine's plain door** (`Engine::submit_order_owned_plain`): that lowering writes
    /// its request plain right before the door (`vike_model::OrderRequestPlain::write`, which REWRITES the request's
    /// kind and tests nothing but a limit's price), so a row of another kind taken down this fork would leave as a
    /// plain order. `BufferedSubmit::plain` says nothing of `reduce_only` (`LiveBroker::place` sets it for a market
    /// order or a finite limit whatever that flag is): both are asked here, and `PLAIN` and `REDUCE_ONLY` are made
    /// `true` nowhere else. A reduce-only LIMIT keeps the body that is not `PLAIN`.
    ///
    /// How often: once per drain whose hook buffered one submission and nothing past it: most orders of a usual run.
    #[inline]
    fn drain_submission_alone(&mut self, ctx: &mut LiveBrokerState, at: DrainAt) {
        #[cfg(test)]
        {
            self.cold.drained_alone += 1;
        }
        // the one row, taken out by the buffer's own door, as the general drain takes each
        if let Some(mut s) = ctx.submissions.pop() {
            if s.plain && !s.reduce_only {
                #[cfg(test)]
                DRAINED_PLAIN.set(DRAINED_PLAIN.get() + 1);
                self.drain_submission::<true, true, false>(s, at);
            } else if s.plain && matches!(s.order_type, vike_model::OrderType::Market) {
                #[cfg(test)]
                DRAINED_PLAIN.set(DRAINED_PLAIN.get() + 1);
                std::mem::swap(&mut self.cold.close_row, &mut s);
                self.drain_submission_plain_reduce_only(at);
            } else {
                self.drain_submission::<true, false, false>(s, at);
            }
        }
        self.hot.dirty = true;
    }

    /// [`Self::drain_submission_alone`]'s fork for a plain reduce-only MARKET row (a strategy's market close): the
    /// body's `PLAIN` copy that is `REDUCE_ONLY` ([`Self::drain_submission`]), OUT of that line. A third copy in line
    /// grew the fast path past its own inlining into [`Self::drain_broker_buffered`], and every order, a plain entry
    /// too, paid the call and its frame (+21 instructions an order, callgrind of `backtestscore core`, 2026-12-27);
    /// out of line, a close pays one call and the fast path stays as it was for every other row. The row comes PARKED
    /// in `CoreCold::close_row` (the fork swaps it in) and is taken here, so the call carries no row. Against main
    /// `bc9bf97bd8` (perf, 2026-12-27): passed by value, the fast path copied it on every order's line (`xv-core
    /// 100000` +1 instruction an order); lent (`&mut`), `sampled-core 100000 arms` was +35K; parked, every core row
    /// is at or under main.
    ///
    /// How often: once per plain reduce-only market row drained alone: every market close of a strategy.
    #[inline(never)]
    fn drain_submission_plain_reduce_only(&mut self, at: DrainAt) {
        let s = std::mem::take(&mut self.cold.close_row);
        self.drain_submission::<true, true, true>(s, at);
    }

    /// **The opening of every drain** ([`Self::drain_broker_buffered`]'s): the mount's id counter back, a bar step's
    /// equity kept, the drain's venue, the step's forecasts journaled, then `None` for a mount not yet priced (its
    /// output dropped), else the venue and the input that holds the mount's opening orders, if one does. In line: one
    /// caller.
    ///
    /// How often: once per drain whose hook buffered something ([`Self::drain_broker_buffered`]): every step that
    /// places an order in a usual run.
    #[inline]
    fn drain_opening(
        &mut self,
        ctx: &LiveBrokerState,
        venue: DrainVenue,
        symbol: vike_marketdata::Symbol,
        mount_index: usize,
    ) -> Option<(vike_model::Venue, Option<crate::runtime::inputs::StaleInput>)> {
        // the mount's id counter, back from the hook it was lent to (a hook that minted an id buffered a verb, one that
        // spent ids set the field, `LiveBroker::spend_order_ids_through`); the
        // slot's step broker (a step, a tick, a delivery) keeps its own copy, so only a lent broker's return reaches it
        self.take_back_order_ids(mount_index, ctx.ids, !matches!(venue, DrainVenue::Lent));
        // A bar step's equity, before anything below folds: nothing folded since it was valued (the hook only buffers),
        // kept for its orders' events to reuse (`kept_step_equity`). A step that values it on demand wrote it after its
        // call, its strategy's answer, or NaN when it asked none (`bar_step_call!`): nothing is kept then, and an order
        // event's hook values it when it asks (a NaN equity asked is valued again, to NaN).
        if let DrainVenue::Step(engine_index) = venue {
            if ctx.equity.is_nan() {
                self.hot.step_equity = None;
            } else {
                debug_assert_eq!(
                    ctx.equity.to_bits(),
                    self.broker_equity(engine_index).to_bits(),
                    "the step's equity, as it was lent"
                );
                self.keep_step_equity(engine_index, ctx.equity);
            }
        }
        let venue = match venue {
            // the slot's mount's, else (a slot a hook's panic emptied) its engine's, which is the mount's
            DrainVenue::Mount | DrainVenue::Lent | DrainVenue::Step(_) => {
                match self.hot.mounts[mount_index].as_ref() {
                    Some(m) => m.venue,
                    None => self.engine(self.mount_engine(mount_index)).venue,
                }
            }
            DrainVenue::Of(venue) => venue,
            // `Engine::on_event` keeps only its own venue's fills: the folding engine's
            DrainVenue::Fill(engine_index, venue) => {
                let own = self.engine(engine_index);
                if own.venue == venue {
                    own.venue
                } else {
                    self.kept_venue(venue).unwrap_or(own.venue)
                }
            }
        };
        // The step's FORECASTS (book W35) are journaled, never sent, and BEFORE the gate below: a forecast is
        // not an order, so a latched or not-yet-priced mount's are recorded too. One `is_empty()` for a step
        // that published none (every strategy that does not publish). Only a core told to
        // (`CoreConfig::journal_forecasts`, the run profile's `sinks.forecasts`, OFF by default) journals them:
        // otherwise they drop here and the journal's format never moves (REVIEW-LIVE-MONEY M1).
        // At most `MAX_FORECASTS_PER_STEP` of them (`journal_forecasts` holds the cap, REVIEW-LIVE-MONEY M3).
        if !ctx.forecasts.is_empty() && self.hot.config.journal_forecasts {
            self.journal_forecasts(mount_index, venue, symbol, ctx.now, &ctx.forecasts);
        }
        // Discard this mount's buffered intents while it is not yet priced (readiness gate,
        // portfolio-observer PR-4 T5): the strategy hook already ran at the call site; only its ORDER
        // OUTPUT is dropped. A budget-LATCHED mount's output is never dropped in silence: the latch is
        // its trading status (`Reducing`, `MountBudgetLatch`, decision 0305), and each of its verbs below but
        // a cancel is refused by name before the mint (`status_gate.rs`), its reduces too.
        if self.hot.mount_states[mount_index] == MountState::Pending {
            return None; // every buffered intent in ctx is dropped at its park's clear — nothing reaches the engine
        }
        // A STALE INPUT (decision 0271, `CoreThread::input_hold`) holds this mount's OPENING orders, each
        // refused by name; a covered reduce, a cancel, a modify and a mass cancel pass (0243's posture for a
        // stale rate). One `Option` read for a mount that reads no input. A mount its not-active policy STOPPED
        // is held the same way, whatever its inputs say ([`OpeningHold::Stopped`]): one `Vec` read.
        let stale =
            ctx.inputs.as_ref().map(InputsAt::at).and_then(|at| self.input_hold(mount_index, at));
        Some((venue, stale))
    }

    /// What every submission of a drain is judged at ([`Self::drain_submission`]), read once per drain: the mount's
    /// opening hold and whether its budget caps its leverage.
    ///
    /// How often: once per drain whose hook buffered a verb: every step that places an order in a usual run.
    #[inline]
    fn drain_at(
        &self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        now: i64,
        stale: Option<crate::runtime::inputs::StaleInput>,
    ) -> DrainAt {
        // the mount's policy row holds both the stop and the held step: one read
        let hold = match self.hot.mount_policy.get(mount_index) {
            Some(p) if p.stopped => Some(OpeningHold::Stopped),
            Some(p) if p.awaiting => Some(OpeningHold::Awaiting),
            _ => stale.map(OpeningHold::Stale),
        };
        // A mount's LEVERAGE cap (`MountBudget::max_leverage`, decision 0249's leverage arm) refuses its OPENING
        // orders past it by name, each judged on the mount's OWN book with its resting orders, the callback's
        // earlier verbs among them (`Self::leverage_refusal_on`), LAST in each arm, after every other refusal of
        // the drain. One read for a mount whose budget states none. The account rules, a book that asked for the
        // in-bar facts and a mount still warming (`CoreThread::warming_hold`): one bool (`RARE_DRAINS_LATE`).
        let late = self.mount_capped(mount_index) || self.rare & RARE_DRAINS_LATE != 0;
        DrainAt { mount_index, venue, symbol, now, hold, late }
    }

    /// Whether mount `mount_index`'s budget caps its leverage (`MountBudget::max_leverage`): one read for a mount whose
    /// budget states none, [`RARE_MOUNT_LEVERAGE_CAP`] while none does.
    ///
    /// How often: once per drain whose hook buffered a verb ([`Self::drain_at`]): every order of a usual run; again per
    /// submission of a capped mount's late judges and per general drain.
    #[inline]
    pub(in crate::runtime) fn mount_capped(&self, mount_index: usize) -> bool {
        self.rare & RARE_MOUNT_LEVERAGE_CAP != 0
            && self.mount_max_leverage_stated(mount_index).is_some()
    }

    /// **One buffered submission, judged and lowered**: its arm of the drain, the same in the fast path
    /// ([`Self::drain_submission_alone`]) and the general drain ([`Self::drain_buffered_general`]). The refusals in
    /// their order (the symbol, the strategy's own, the opening hold, the lifetime and the terms, the trading status,
    /// the warmup, the leverage cap), then the request and its lowering: through
    /// `apply_strategy_intent_with_cancel_intent` in the general drain, through [`Self::lower_drained_submit`]
    /// (`ALONE`) in the fast one, which lowers a submit as that does. One body; each drain calls its copy once, so it
    /// lands in line.
    ///
    /// **`PLAIN`: the fast path's copy for a PLAIN row** ([`Self::drain_submission_alone`]'s fork: `s.plain`, and a
    /// market where it is reduce-only). Such a row is no rebalance and no refusal of the strategy's own, meets no term
    /// rule and carries no release (so the core never holds it for one), so that copy asks none of the four: the
    /// rebalance arm, the strategy's refusal, the terms rules and the release hold are each the constant `false` there,
    /// never a second spelling, and a debug build asserts the row is what the fork took it for. **`REDUCE_ONLY`** is
    /// the row's reduce-only flag, the fork's word (`false` with `PLAIN` off, where the row's flag is read as ever): the
    /// copy of a plain row that is not reduce-only reads no flag, and a reduce-only one's (a market close) judges it
    /// wherever the body that is not `PLAIN` does, its trading status and the account rules here, down to its lowering
    /// and its engine's plain door. Everything that is no order kind judges it as ever: the symbol, the opening hold,
    /// the trading status (whole: nothing holds it), the late judges. Its request's kind fields are written as
    /// constants (`lower_drained_submission!`'s `$plain`) and its lowering is the plain one
    /// ([`Self::lower_drained_submit`]). The general drain's copy is never `PLAIN`: a row buffered beside others takes
    /// the body that is not.
    ///
    /// How often: once per buffered submission: every order of a usual run (the fast path's copies), and each
    /// submission the general drain lowers; the `REDUCE_ONLY` copy once per plain market close drained alone.
    #[inline]
    #[expect(
        clippy::too_many_lines,
        reason = "the one body of a drained submission, every refusal in its order, not cut yet"
    )]
    pub(in crate::runtime) fn drain_submission<
        const ALONE: bool,
        const PLAIN: bool,
        const REDUCE_ONLY: bool,
    >(
        &mut self,
        s: BufferedSubmit,
        at: DrainAt,
    ) {
        let DrainAt { mount_index, venue, symbol, now, hold, late, .. } = at;
        // What a PLAIN row is (the method doc), each skipped step's predicate: a debug build asks them all. ⚠ It is the
        // row's spelling of `vike_model::OrderRequest::is_plain`, field for field: the plain lowering's last write
        // (`vike_model::OrderRequestPlain::write`, `lower_submit_as`'s `PLAIN`) REWRITES every kind field of the
        // request and tests none, so each must already be on this row what that writer stores. The request's kind
        // fields this row has no field for (the links, the list, the contingency type, the combo legs and the
        // backtest's five) the request write below stores at the writer's values for every row. Both are named whole
        // (no `..`): a field a row gains does not compile here until someone decides whether it breaks plain.
        debug_assert!(
            !PLAIN || {
                let BufferedSubmit {
                    order_type,
                    price,
                    trigger,
                    reduce_only,
                    time_in_force,
                    terms,
                    plain,
                    rebalance,
                    // which order it is, where it goes and how much: an order of any kind has them
                    symbol: _,
                    side: _,
                    qty: _,
                    id: _,
                    label: _,
                } = &s;
                let BufferedSubmitTerms {
                    trail,
                    limit_offset,
                    gtd_expiry,
                    release,
                    attributes,
                    trail_percent,
                    adjust,
                    peg,
                    display_quantity,
                    refused,
                    // the in-bar facts: told to a book, no field of the request
                    exit: _,
                    delivered_at: _,
                } = BufferedSubmitTerms::of(terms.as_deref());
                let kind_terms = trail.is_some()
                    || limit_offset.is_some()
                    || gtd_expiry.is_some()
                    || release.is_some()
                    || attributes.is_some()
                    || trail_percent.is_some()
                    || adjust.is_some()
                    || peg.is_some()
                    || display_quantity.is_some();
                ALONE
                    && *plain
                    && *reduce_only == REDUCE_ONLY
                    && (!reduce_only || matches!(order_type, vike_model::OrderType::Market))
                    && rebalance.is_none()
                    && match order_type {
                        vike_model::OrderType::Market => price.is_none(),
                        vike_model::OrderType::Limit => price.is_some_and(f64::is_finite),
                        _ => false,
                    }
                    && trigger.is_none()
                    && matches!(time_in_force, vike_model::TimeInForce::Gtc)
                    && refused.is_none()
                    && !kind_terms
            },
            "a PLAIN row is a market order with no price or a limit at a finite one, `Gtc`, with no trigger and no \
             kind term, reduce-only exactly where the fork said so and then a market: the plain writer would change \
             its request"
        );
        const { assert!(PLAIN || !REDUCE_ONLY, "`REDUCE_ONLY` is a PLAIN copy's word") };
        // A REBALANCE rides this lane (`LiveBroker::rebalance`): its own arm, before anything an order meets. Never a
        // PLAIN row (`LiveBroker::rebalance` buffers none).
        if !PLAIN && let Some(request) = s.rebalance {
            self.drain_rebalance(mount_index, venue, symbol, *request, now);
            return;
        }
        let Some(vike_model::InstrumentKey { venue: ven, symbol: symbol_name }) =
            self.resolve_intent_key(mount_index, s.symbol, symbol, venue)
        else {
            // refused: the intent named a symbol this mount does not trade (one it did not
            // declare, or any other than its own on a mount that declared none). No order, and
            // VISIBLE: the strategy hears a Denied lifecycle event under the submit's id (an inherent verb's
            // none, `place_heard`) and the operator sees an `OrderDenied` line. See `deny_undeclared_symbol`.
            let refused = (s.symbol, place_heard(s.id));
            self.deny_undeclared_symbol(mount_index, venue, refused, symbol.as_str(), now);
            return;
        };
        if !PLAIN && let Some(why) = s.terms.as_deref().and_then(|t| t.refused.as_ref()) {
            // the strategy's own refusal (`OrderBroker::deny`, `RefusalOrderDenial::StrategyRefused`), heard as any
            // denial here is: its error the strategy's own (SPEC_NO_TEXT §2.2), lent from the terms it waits in
            let refusal = (vike_model::RefusalOrderDenial::StrategyRefused, "", Some(why));
            self.deny_legs_as_parts(mount_index, ven, symbol_name, place_heard(s.id), refusal, now);
            return;
        }
        if let Some(stale) = hold
            && (const { OrderIntentKind::Submit.opens_whatever_its_legs() }
                || self.opens_on_mount(mount_index, ven, symbol_name, s.side, s.qty))
        {
            let refusal = self.opening_hold_refusal(mount_index, stale);
            self.deny_legs_as(mount_index, ven, symbol_name, place_heard(s.id), refusal, now);
            return;
        }
        // The two rules the node's door and the CLI apply to an operator's order, applied here to the
        // strategy's: a lifetime the order cannot carry (`lifetime_refusal`: a lifetime other than
        // `gtc` off a limit, a `gtd` with no expiry or one not after this dispatch's `now`, an expiry
        // on any other lifetime) and prices it cannot be sent with (`order_terms_refusal`: a trigger
        // kind with no trigger above zero, a stop-limit with no limit above zero, a price that is no
        // finite number). Refused in their words before anything is minted or journaled, so the
        // replay core (which runs no drain) never sees them. The release rides the same rule: one not after `now`, or a
        // `gtd` that would expire before it, is refused here too, and so is a price condition that
        // names a venue (decision 0267's 2.13: the operator's doors alone send one, so the simulator
        // and the live core never disagree; a strategy reads another venue through its own leg). The
        // attributes wave's terms ride their two rules (`attributes_refusal`, `stop_adjust_refusal`) and the
        // percent trail the terms rule.
        // the terms a plain order carries none of, all `None` for one that names none (`BufferedSubmitTerms::of`)
        let t = BufferedSubmitTerms::of(s.terms.as_deref());
        // A PLAIN order (`BufferedSubmit::plain`: a market, or a limit at a finite price, `Gtc`, no term these rules
        // read) meets none of them: each refuses only a term it does not carry (a lifetime but `gtc`, an expiry, a
        // release, a trail, an offset, a peg, a percent, a visible size, an attribute, an adjustment), a price or trigger
        // no finite number, or a kind it is not (a trigger, trailing, pegged or market-to-limit kind).
        let refused = if PLAIN || s.plain {
            debug_assert!(
                submission_terms_refusal(&s, t, now).is_none(),
                "a plain order meets no term rule of the drain"
            );
            None
        } else {
            submission_terms_refusal(&s, t, now)
        };
        if let Some(refusal) = refused {
            self.deny_legs_as(mount_index, ven, symbol_name, place_heard(s.id), refusal, now);
            return;
        }
        // The TRADING STATUS (decision 0305, `status_gate.rs`), before the mint: an order that leaves now on
        // the whole status, one the core holds for its release only on what its release's gate cannot see. A PLAIN row
        // names no release, so nothing holds it.
        let held = !PLAIN && self.held_until_release(mount_index, ven, symbol_name, t.release);
        // a PLAIN row's flag is the fork's word (`REDUCE_ONLY`), read off no row
        let reduce_only = if PLAIN { REDUCE_ONLY } else { s.reduce_only };
        let shape = OrderShape::Order { side: s.side, qty: s.qty, reduce_only };
        let legs = [(shape, symbol_name)];
        let whole = const { judged_whole(OrderIntentKind::Submit) } && !held;
        if let Some(denial) = self.status_denial(mount_index, ven, symbol_name, &legs, whole) {
            self.deny_status(mount_index, ven, symbol_name, place_heard(s.id), denial, now);
            return;
        }
        // The warmup, the leverage cap and the account rules of `[risk]`, last, out of line
        // ([`Self::drain_submission_late`]), behind one flag; with none the order goes out as buffered.
        if late {
            self.drain_submission_late::<PLAIN, REDUCE_ONLY>(
                s,
                held,
                mount_index,
                ven,
                symbol_name,
                now,
            );
            return;
        }
        lower_drained_submission!(
            self,
            s,
            t,
            s.qty,
            mount_index,
            ven,
            symbol_name,
            now,
            PLAIN,
            REDUCE_ONLY,
            // the general drain's default box is one call out of its line (`spare_request_new`, which says why)
            if ALONE {
                self.hot.spare_request.take().unwrap_or_default()
            } else {
                self.hot.spare_request.take().unwrap_or_else(Self::spare_request_new)
            },
            |req, owned| {
                if ALONE {
                    self.lower_drained_submit::<PLAIN, REDUCE_ONLY>(
                        req,
                        now,
                        mount_index,
                        owned.as_slice(),
                    );
                } else {
                    self.apply_strategy_intent_with_cancel_intent(
                        OrderIntent::Submit(req),
                        now,
                        mount_index,
                        OrderCancelIntent::Unspecified,
                        owned.as_slice(),
                    );
                }
            }
        );
    }

    /// **The mount's id counter, back from the hook it was lent to** ([`LiveBrokerState::ids`], decision 0313): what
    /// the next hook of the mount mints above. The whole of the hook's minting, so `ids` is written over the slot's
    /// counter. A return from a lent hook broker (`from_step` false: anything but the slot's own step broker, which
    /// holds the counter it returns) writes the counter into that step broker where it is parked, and otherwise (it is
    /// out, or not made yet) moves [`CoreHot::mount_trading_gen`], so it takes the counter again before its next
    /// step. A return that minted nothing new moves nothing: a counter only rises.
    ///
    /// How often: once per drain whose hook buffered something ([`Self::drain_opening`]): every step that places an
    /// order in a usual run.
    #[inline]
    pub(crate) fn take_back_order_ids(
        &mut self,
        mount_index: usize,
        ids: vike_model::OrderStrategyIds,
        from_step: bool,
    ) {
        match self.hot.mount_order_ids.get_mut(mount_index) {
            // a hook that minted nothing new (a delivery's that only read, a broker taken before a nested hook minted)
            // moves nothing: a counter only rises
            Some(held) if ids.last() <= held.last() => return,
            Some(held) => *held = ids,
            None => {
                self.hot
                    .mount_order_ids
                    .resize(mount_index + 1, vike_model::OrderStrategyIds::default());
                self.hot.mount_order_ids[mount_index] = ids;
            }
        }
        if !from_step {
            match self.hot.mount_brokers.get_mut(mount_index) {
                // the slot's step broker is parked: its counter is written in place, so no step takes it again
                Some(Some(mb)) => mb.broker.ids = ids,
                // it is out (a hook nested in its step or delivery) or not made yet: it takes the counter again
                _ => self.order_ids_moved(),
            }
        }
    }

    /// Mount `mount_index`'s venue and the symbol its own series holds interned, read by number with no text interned
    /// again; `None` for an empty slot and before the series' first bar. The registry handle of an undeclared mount's
    /// order (`submit_strategy_order`).
    ///
    /// How often: once per [`Self::mount_order_names`] of a mount that declared no leg and books no leg row.
    pub(crate) fn own_series_names(
        &self,
        mount_index: usize,
    ) -> Option<(vike_model::Venue, vike_marketdata::Symbol)> {
        let venue = self.hot.mounts[mount_index].as_ref()?.venue;
        let series = &self.hot.bars[self.mount_series_id(mount_index)?];
        Some((venue, series.key.symbol))
    }

    /// The `(venue, symbol)` an order lowered on `route` carries, its mount's venue and the symbol its series holds
    /// interned ([`Self::own_series_names`]): a mount that declared no leg and books no leg row trades its own pair
    /// alone (`resolve_intent_key`; its latch closes its own row). `None` for any other route or mount. The
    /// order's registry handle takes them as they are (`vike_execution::Engine::submit_judged_as`).
    ///
    /// How often: once per submit lowered without the drain's names (`lower_submit`'s copies that are not `DRAINED`:
    /// the general drain's, a journaling core's, a rebalance's), and once per watchdog close and per denial candidate;
    /// never for a submit the fast path lowers on a core with no journal.
    pub(crate) fn mount_order_names(
        &self,
        route: EngineRoute,
    ) -> Option<(vike_model::Venue, vike_marketdata::Symbol)> {
        let EngineRoute::Mount(m) = route else { return None };
        if !self.hot.mount_symbols[m].is_empty() || !self.hot.mount_attribution[m].legs.is_empty() {
            return None;
        }
        self.own_series_names(m)
    }

    /// The slot an order lowered on `route` is born at for its engine's gate: its mount's own series id, read by
    /// number ([`CoreHot::mount_series`]), under which the gate keeps the number of the order's row of per-symbol
    /// limits and reads that row by it next time (`vike_risk::RiskGate::symbol_limits_of`, which confirms it by
    /// the order's handle). `None` for any other route (an operator's order, a replay's) and before the series' first
    /// bar: the gate then finds the row by handle.
    ///
    /// How often: once per submit lowered (`lower_submit`): every order of a usual run.
    pub(crate) fn risk_hint_slot(&self, route: EngineRoute) -> Option<usize> {
        let EngineRoute::Mount(m) = route else { return None };
        self.hot.mount_series.get(m).copied().flatten()
    }

    /// The drain's fast path's lowering of its submit ([`Self::drain_submission_alone`]): exactly
    /// [`Self::apply_strategy_intent_with_cancel_intent`]'s of it. A journaling core takes that whole (its write-ahead,
    /// its denial markers); a core with none lowers it through [`Self::lower_strategy_with`], the body
    /// [`Self::lower_strategy_intent`] runs, with the arm the dispatcher (`apply_intent_routed`) gives a submit
    /// (`lower_submit`) in place of the dispatcher and its other arms, under the same guard (`denial_streaks.rs`'s
    /// `DenialMarks`).
    ///
    /// `PLAIN` and `REDUCE_ONLY` ([`Self::drain_submission`]'s): the row is a PLAIN order, reduce-only where the second
    /// says so, so either core lowers it by the plain lowering (`lower_submit_as`'s `PLAIN`), which asks nothing an
    /// order kind brings. One caller a copy, so it lands in line: the late judges lower their PLAIN row by the same
    /// copies through [`Self::apply_journaled_strategy_intent`], never here.
    ///
    /// How often: once per submission the fast path lowers: most orders of a usual run.
    #[inline]
    fn lower_drained_submit<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        req: Box<OrderRequest>,
        now: i64,
        mount_index: usize,
        owned: &[(OrderStrategyId, &str)],
    ) {
        let intent = OrderIntent::Submit(req);
        if self.rare & RARE_JOURNAL != 0 {
            // `apply_strategy_intent_with_cancel_intent`'s arm for a core that journals, asked here already
            self.apply_journaled_strategy_intent::<PLAIN, REDUCE_ONLY>(
                intent,
                now,
                mount_index,
                OrderCancelIntent::Unspecified,
                owned,
            );
            return;
        }
        let mut marks = crate::runtime::denial_streaks::DenialMarks(self);
        // the route and the account question `lower_strategy_intent` asks, of the same intent
        let route = marks.strategy_route(mount_index, &intent);
        let names_account = intent_names_an_account(&intent);
        // the dispatcher's arm for a submit, which reads no cancel intent; its `else` never runs. Drained, on a core
        // that journals nothing: the steps its request makes moot are skipped (`lower_submit`'s `DRAINED`)
        let OrderIntent::Submit(req) = intent else { return };
        marks.lower_strategy_with(mount_index, owned, names_account, |core| {
            core.lower_submit_as::<true, false, PLAIN, REDUCE_ONLY>(req, now, route)
        });
    }

    /// **The body of every strategy lowering** ([`Self::lower_strategy_intent`]'s, and the drain's fast path's,
    /// [`Self::lower_drained_submit`]): the owner, the lists lent to the lowering and its placing id, then `lower`, the
    /// intent lowered on its route ([`Self::strategy_route`]), then the ownership of what it minted. `lower` is the
    /// dispatcher (`apply_intent_routed`) for the first and its submit arm for the second; `names_account` is
    /// `intent_names_an_account` of the intent. One body; each calls its copy once.
    ///
    /// How often: once per strategy lowering: every order the fast path lowers on a core with no journal (most orders
    /// of a usual run), and each lowering of the general drain, the told lane and a journaling core.
    #[inline]
    pub(in crate::runtime) fn lower_strategy_with(
        &mut self,
        mount_index: usize,
        owned: &[(OrderStrategyId, &str)],
        names_account: bool,
        lower: impl FnOnce(&mut Self) -> Vec<OrderClientId>,
    ) -> Vec<OrderClientId> {
        // An intent naming an account, whatever engine route it ends on (that one, or the payload's
        // account resolved below), is still the MOUNT's: its id carries the mount's code and a core-held arm
        // it becomes is the mount's. Every other intent keeps the owner already set.
        let owner = self.hot.order_client_id_owner;
        if names_account {
            self.hot.order_client_id_owner = Some(mount_index);
        }
        // A held leg the book drops inside this lowering is told once its ids are attributed, below. They go in the
        // list the last lowering that dropped none left behind (`CoreHot::held_legs_spare`).
        let outer =
            self.hot.held_legs_dropped.replace(self.hot.held_legs_spare.take().unwrap_or_default());
        // The numbers the lowering mints, one per order client id it returns (`number_lowered`): its orders are
        // owned by number below, never looked up by name again. They go in the last lowering's buffer: its numbers were
        // read when it returned.
        let mut buffer = std::mem::take(&mut self.hot.last_lowered);
        buffer.clear();
        let outer_lowered = self.hot.lowered.replace(buffer);
        // a single order's id, for an arm the lowering makes (`OrderEmulationArmRoute::id`)
        let placing = match owned {
            [(id, _)] => Some(*id),
            _ => None,
        };
        let outer_placing = std::mem::replace(&mut self.hot.placing_id, placing);
        let order_client_ids = lower(self);
        self.hot.placing_id = outer_placing;
        let mut lowered =
            std::mem::replace(&mut self.hot.lowered, outer_lowered).unwrap_or_default();
        let dropped = std::mem::replace(&mut self.hot.held_legs_dropped, outer).unwrap_or_default();
        self.hot.order_client_id_owner = owner;
        // steal/core-per-mount-budget ATTRIBUTION: own every order client id this mount's intent minted back to
        // the mount, so its fills fold into the mount's ledger and its resting orders can be canceled
        // scoped-to-this-mount on a budget breach. `apply_intent` returns the order client ids of orders it
        // SUBMITTED (empty for modify/cancel/arm), so nothing is over-owned. The ownership is written even with no
        // budget (attribution is always-on + read-only — it changes no fold decision).
        // `own_order_client_id` also records the ownership for the next boot when the ownership file is on, and files
        // each order under the id `owned` names for it, in mint order.
        // A submit that asked by number (`submit_by_number`) returned no name for the order it sent and numbered: it is
        // owned by its number, and filed by it (`last_lowered`).
        let by_number = order_client_ids.is_empty() && !lowered.is_empty();
        if by_number {
            for (n, order) in lowered.iter().enumerate() {
                if let Some(order) = *order {
                    self.own_order(order, mount_index, owned.get(n).map(|o| o.0));
                }
            }
        }
        // The buffer holds this lowering's numbers alone, in the order of its names: a lowering nested in its pump
        // keeps none of its numbers in it (`pump_client_events` cuts them off). So the returned orders are the numbers,
        // by position, and nothing is asked by name. A test-build check: each lowering numbers every order it returns.
        debug_assert!(
            by_number || lowered.len() >= order_client_ids.len(),
            "every order a lowering returns is numbered"
        );
        lowered.truncate(if by_number { lowered.len() } else { order_client_ids.len() });
        for (n, &order) in lowered.iter().enumerate().take(order_client_ids.len()) {
            let Some(order) = order else { continue };
            // a test-build check of the positional rule, by the text the lowering returned (an order freed inside its
            // own lowering, a refused one, answers no text)
            debug_assert!(
                self.hot.orders.name(order).is_none_or(|t| *t == order_client_ids[n]),
                "the lowering's number {n} is its order {n}"
            );
            self.own_order_client_id(order, mount_index, owned.get(n).copied());
        }
        if dropped.is_empty() {
            // kept, not dropped: the next lowering lends it again (the spare was taken above, so nothing is replaced)
            self.hot.held_legs_spare.get_or_insert(dropped);
        } else {
            self.tell_held_legs_of_lowering(dropped);
        }
        // A `fill = "close"` mount's bar step on a paper engine files what it placed, by number (`closing_ids`).
        self.hot.last_lowered = lowered;
        if self.rare & RARE_CLOSING_IDS != 0 {
            self.file_closing_ids(mount_index);
        }
        order_client_ids
    }
}
