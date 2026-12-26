//! Liveness sweeps: the dead-man's switch and the per-link connection dead-man, and the trading-state writers
//! (node-wide, per account, the account hold, the venue resume, the drawdown raise). Each writer refreshes the
//! trading-status cache after its write and names the cause of what it set (`runtime/cold/trading_status.rs`).
//!
//! **One account's engine has its own trading state, and the STRICTER state wins** (decision 0188; the operator's precedence table is
//! `docs/ops/kill-switches.md`'s "One account's state"). `Command::SetAccountTradingState { route_key, state }` (the CLI's
//! `trade account`) goes to `CoreThread::set_account_trading_state` and `Command::HoldAccount { route_key, hold }` (the account
//! watcher's door for a lane twin it keeps up only to be closed; no wire door) to `hold_account`, from the `Command`
//! arms of `dispatch`. Per COMMAND, never per message.
//! The precedence (a state looser than `CoreCold::node_floor` lands AT it, `CLAMPED`; a link-held engine is `SKIPPED`; an
//! unknown route key or a STOPPED account is `REFUSED`) is `set_account_trading_state`'s doc. What bites:
//! - **`CoreCold::account_holds`** is keyed to the ENGINE and not serialized (its doc): a restart keeps the engine's restored
//!   state (so it fails closed) and forgets the hold. A hold only raises (to at least `Reducing`); its release lifts exactly what
//!   it set, `max(free, node_floor)`, and only if the engine is still at the hold's own `Reducing`, so an operator's account halt,
//!   a `Reducing` that was there first and a restarted account (a NEW engine) are left alone. The node-wide `set_trading_state`
//!   never takes a held engine below `Reducing` and REOPENS an account's own stricter word with a WARN
//!   `node-wide <word> REOPENED N account(s)`.
//! - **`account_command_lands`** (asked by the `journaled` match of `dispatch`) keeps out of the journal a command that could not land: an
//!   unknown or stopped account, a release with no hold, a hold already held, a state the engine already holds, a word dropped for a
//!   link-held engine. So a no-op never reaches the journal and a replay core never folds what the live core refused.
//! - **Replay.** A replay core has neither the link overlay nor the latch behind the floor, so a call whose outcome differs from `state`
//!   (clamped or skipped), a hold or release on a link-held engine, a release that depends on the floor, and a node-wide state that keeps
//!   a venue halted or runs with holds, each write a `Snapshot` of the engines as they are (`write_snap`), which the restore takes as its base
//!   with an empty tail; an unclamped call folds the same in both cores (`crates/vike-core/tests/journal/account_trading_state.rs`). `write_snap` leaves a
//!   stopped extra out of the `Snapshot` once a later engine carries its key (and never journals a placeholder), so a replay
//!   core never holds two engines of one key; a stopped extra not replaced is journaled, and a command for a
//!   stopped account is refused live and never journaled. DECLARED windows: a crash between the journaled record and the `Snapshot` it writes
//!   in the same step folds the unclamped word when the floor came from a source that is not journaled (the latch, the silence dead-man);
//!   a hold or a state whose effect depends on the floor is exact only while the floor is reproducible; and the `replay_offline` fence is
//!   single-engine (a multi-engine tail is folded by the boot restore, `restore_for_boot`, and tested there).

use super::*;
use vike_model::TradingStatusCause;

/// The floor a [`Command::HoldAccount`] puts under an engine: closing-only.
const HOLD_FLOOR: TradingState = TradingState::Reducing;

/// The stricter of two trading states (`a` on a tie).
///
/// How often: where a trading-state writer or a `Snapshot`'s journaled state weighs two states; never per bar, quote,
/// order or fill.
fn stricter_of(a: TradingState, b: TradingState) -> TradingState {
    if b.strictness() > a.strictness() { b } else { a }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Does `venue` hold anything the link dead-man would be protecting: an engine of it with a live
    /// order (`OrderStatus::is_live`, the opposite of `cold/watchdog_orders.rs`'s `is_terminal_status`) or a NON-FLAT
    /// position on that venue. ⚠ NOT a mere admitted symbol (`Engine::extra_symbols`): an admission puts
    /// nothing at risk and stays until it is given back (decision 0205), so counting one would keep a
    /// price-only venue armed with nothing at risk, and a hub outage past the grace would trip it. Read
    /// only for the venues of [`CoreConfig::price_only`], by the link sweep and the `StreamStatus` arm's gate
    /// ([`Self::link_window_may_open`]); a venue this core runs no engine for holds nothing.
    ///
    /// How often: once per price-only venue of a link dead-man sweep and once per `Disconnected` disclosed for one;
    /// never per bar, quote, order or fill.
    pub(crate) fn venue_holds(&self, venue: vike_model::Venue) -> bool {
        self.engines_of_venue(venue).into_iter().any(|i| {
            let e = self.engine(i);
            e.registry.live().next().is_some()
                || e.account.positions.iter().any(|((k, _), p)| k.venue == venue && p.size != 0.0)
        })
    }

    /// May a `Disconnected` disclosed for `venue` OPEN a link dead-man window? Always, except for a
    /// price-only venue ([`CoreConfig::price_only`]) that holds nothing ([`Self::venue_holds`]): its
    /// window would be parked at the next sweep anyway, but a sweep that has not run yet when
    /// something is admitted or ordered would let the idle-time window survive and trip up to a sweep
    /// interval before the grace of the thing now held. The `StreamStatus` arm REMEMBERS such a
    /// disclosure instead (`DeadManLink::remember_down`), and the sweep that finds the venue holding
    /// something opens a fresh window from it. One `Option` test for every other core; the scan
    /// ([`Self::venue_holds`]) runs for a `Disconnected` on a price-only venue only.
    ///
    /// How often: once per `Disconnected` a stream status discloses (the `StreamStatus` arm, a transition); never per
    /// bar, quote, order or fill.
    pub(crate) fn link_window_may_open(&self, venue: vike_model::Venue) -> bool {
        match self.hot.config.price_only.as_ref() {
            Some(po) if po.venues.contains(&venue) => self.venue_holds(venue),
            _ => true,
        }
    }

    /// The silence dead-man's sweep (`crates/vike-core/src/runtime/cold/deadman.rs`'s module doc): the AUTOMATIC
    /// counterpart to the manual HALT sentinel. Runs at the drain-loop boundary on the
    /// [`super::TimerKind::DeadManSweep`] cadence (NEVER the per-message fold), driven by the injected
    /// clock's `now`. A no-op when the switch is disabled (`CoreCold::deadman` is `None`, the default) or
    /// when the feed is still fresh / has already tripped this outage.
    ///
    /// On TRIP (data/events silent past `timeout`, first time this outage): it cancels EVERY resting
    /// order through the ONE order-write vocabulary (`cold/apply.rs`'s `apply_intent_with_cancel_intent`, an
    /// `OrderIntent::MassCancel`, so nothing bypasses mint/route/gate), and, for
    /// [`vike_model::DeadManAction::CancelAllAndHalt`], engages HALT two ways: the in-process
    /// `trading_state = Halted` on every engine (the `RiskGate` then refuses every opening order; a covered
    /// reduce still passes, as under any halt) AND, when [`DeadManSilenceConfig::halt_file`] is configured, a
    /// best-effort write of that SAME cross-process HALT sentinel the venue adapter's `ExecutionClientActor`
    /// submit boundary checks, so new-order refusal is consistent whether or not the runtime loop is still
    /// responsive. ONE `tracing::warn!` (a fault transition, within the logging budget) is emitted per trip,
    /// and a second only when the HALT sentinel write fails. The switch re-arms itself on recovery (see
    /// [`DeadManSilence::check`]).
    ///
    /// How often: once per dead-man sweep timer (`TimerKind::DeadManSweep`); never per bar, quote, order or fill.
    pub(crate) fn sweep_deadman(&mut self, now: i64) {
        // Evaluate the pure trip logic; release the `self.cold.deadman` borrow before acting on `self`.
        let action = match self.cold.deadman.get_mut() {
            Some(dm) => match dm.check(now) {
                Some(a) => a,
                None => return, // fresh, or already tripped this outage
            },
            None => return, // switch disabled (default) — inert
        };
        tracing::warn!(
            target: "vike_core::deadman",
            ?action,
            "DEAD-MAN'S SWITCH TRIPPED: market data / venue events silent past timeout — cancelling all resting orders"
        );
        // Cancel every resting order via the single order-write path (also clears any armed
        // conditional books — a dead-man pulls ALL exposure). RISK-OFF, declared: a switch that
        // tripped because the feed went silent must not have its cancels shed by a venue budget.
        self.apply_intent_with_cancel_intent(
            OrderIntent::MassCancel { venue: None, symbol: None, account: None },
            now,
            OrderCancelIntent::RiskOff,
        );
        let halted = action.engages_halt();
        if halted {
            // A node-wide stop replaces any venue-scoped link halt: nothing may re-arm over it.
            self.clear_link_halts();
            // In-process gate: the RiskGate now refuses every opening order on every engine.
            self.cold.node_floor = TradingState::Halted; // an account-scoped state cannot reopen it
            self.hot.status.node_cause = TradingStatusCause::SilenceDeadman;
            self.hot.engine.trading_state = TradingState::Halted;
            for (_, e) in self.hot.extra_engines.iter_mut() {
                e.trading_state = TradingState::Halted;
            }
            // …and a journal fence halt's exit `Snapshot` states this one, which a restart keeps (`JournalFenceHalt`).
            if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
                fence.raise(TradingState::Halted);
            }
            // Cross-process sentinel: write the SAME HALT file the venue ExecutionClientActor checks, so its own
            // submit thread also refuses new orders. Best-effort — a failed write must not panic the
            // core (the in-process gate above already stops new orders through this runtime).
            if let Some(path) = self.hot.config.deadman.as_ref().and_then(|c| c.halt_file.clone())
                && let Err(e) = std::fs::File::create(&path)
            {
                tracing::warn!(
                    target: "vike_core::deadman",
                    error = %e,
                    path = %path.display(),
                    "dead-man's switch: failed to write HALT sentinel (best-effort; in-process HALT still engaged)"
                );
            }
        }
        self.say_liveness(if halted {
            NoteCoreLiveness::DeadmanTrippedHalted
        } else {
            NoteCoreLiveness::DeadmanTripped
        });
        self.hot.dirty = true;
        self.refresh_status();
    }

    /// CONNECTION-state dead-man sweep (M13; see [`vike_execution::link_deadman`]) — the switch
    /// that trips on a socket the BRIDGE reports dead and stays quiet through a market that merely
    /// closed. Runs at the drain-loop boundary on the [`super::TimerKind::LinkDeadManSweep`]
    /// cadence (NEVER the per-message fold), driven by the injected clock's `now`. A no-op when the
    /// switch is disabled (`CoreCold::link_deadman` is `None`, the default); when no armed link's grace
    /// has expired it only says the market-clock lines and releases a recovered venue
    /// ([`Self::rearm_link_halted`]).
    ///
    /// **BOTH the CANCEL and the HALT are scoped to the venue whose link died** (owner ruling
    /// 2026-10-18, decision 0180: a link loss on one venue must never stop another). A bybit
    /// socket death must not pull a binance book or stop binance trading — a link that is up is a
    /// link a strategy can still manage its orders through — so the cancel goes out as
    /// `OrderIntent::MassCancel { venue: Some(v), symbol: None, account: None }` through the ONE order-write
    /// vocabulary, so nothing bypasses mint/route/gate and the armed conditional books are that
    /// path's job as always. HALT, under [`vike_model::DeadManAction::CancelAllAndHalt`], sets `Halted` on
    /// every engine of THAT venue (each engine's prior state kept in the latch,
    /// [`DeadManLink::record_halt`]) and writes NO sentinel file: the sentinel is read by every
    /// venue's `ExecutionClientActor` and would stop them all. The venue's own gate refuses its opening
    /// orders (reduce-only covered exits still pass, as under any halt). The venue is released by
    /// [`Self::rearm_link_halted`] at a sweep once none of its links is down, back to the prior
    /// state of each engine; an operator's `SetTradingState` ([`Self::set_trading_state`]) releases it
    /// only if the venue's links are up (else `trade venue resume --force`). A venue with no engine here is
    /// recorded halted all the same, so an account hot-started into the outage joins the halt.
    ///
    /// ⚠ **A LINK DEATH IS AN EXCHANGE FACT, SO EVERY ENGINE OF THAT EXCHANGE IS CANCELLED**:
    /// [`Self::engines_of_venue`], one `MassCancel` per match through
    /// [`Self::apply_intent_routed`] with an explicit [`super::EngineRoute::Engine`]. A process can
    /// hold two accounts of one exchange (`vike_tradehub_core::make_engine_accounts` starts one engine
    /// per account that runs), and a cancel that reached the venue's DEFAULT account alone would leave
    /// the labelled account's orders resting behind the dead link. An empty engine list (a trip on
    /// a venue this core runs no engine for) cancels NOTHING and says so, rather than taking the
    /// unrouted arm's engine-0 fallback (`cold/routing.rs`'s `exit_scope_engines`) into some other venue's book.
    ///
    /// The per-engine fan is explicit on purpose, although an unrouted `MassCancel { venue: Some(v) }`
    /// fans over `exit_scope_engines` too (`cold/exit.rs`'s `lower_mass_cancel`): naming the engine is
    /// what the empty-list refusal above is built on, and `exit_scope_engines` answers a named engine
    /// with exactly that one, so the two spellings cannot double-cancel.
    ///
    /// ONE `tracing::warn!` per tripped WINDOW, naming the venue, the symbol, the SOURCE,
    /// the grace and the action (plus one more when a further source trips while another is still
    /// down), and one per VENUE it halted or found no engine for; the recovery `info!` lives on the
    /// observe hook (`cold/dispatch.rs`'s `note_stream_status`). The switch re-arms
    /// per link on the next `FeedStatus::Live` (see [`DeadManLink::observe`]), and the halted
    /// venue is released by the first sweep after its last link is up.
    ///
    /// **Acting again for a later source is safe by construction.** The venue halt is a state whose
    /// FIRST prior the latch keeps (a second `record_halt` changes nothing), and the venue
    /// `MassCancel` re-requests the cancel of every order that is live NOW
    /// — a no-op on an empty book, and the only thing that reaches an order placed since the
    /// first trip. An order whose first cancel is still unanswered is asked again, which a venue
    /// answers as a benign unknown/already-cancelled order.
    ///
    /// How often: once per link dead-man sweep timer (`TimerKind::LinkDeadManSweep`); never per bar, quote, order or
    /// fill.
    pub(crate) fn sweep_link_deadman(&mut self, now: i64) {
        // The price-only venues that hold nothing right now are not armed: `check` discards their
        // windows. Computed before the latch is borrowed (it reads the engines); empty, and no
        // allocation, whenever `CoreConfig::price_only` is `None`.
        let idle: Vec<vike_model::Venue> = self
            .hot
            .config
            .price_only
            .as_ref()
            .map(|po| po.venues.iter().copied().filter(|v| !self.venue_holds(*v)).collect())
            .unwrap_or_default();
        // Evaluate the pure trip logic; release the `self.cold.link_deadman` borrow before acting.
        let (tripped, action, market_hours) = match self.cold.link_deadman.as_mut() {
            Some(ldm) => (ldm.check(now, &idle), ldm.action(), ldm.take_market_hours()),
            None => return, // switch disabled (default) — inert
        };
        if !market_hours.asleep.is_empty() || !market_hours.woke.is_empty() {
            self.say_link_market_hours(market_hours);
        }
        self.rearm_link_halted();
        if tripped.is_empty() {
            return; // every armed link is up, inside its grace, or already tripped this outage
        }
        let grace_ms =
            self.hot.config.link_deadman.as_ref().map_or(0, |c| c.grace.as_millis() as i64);
        let halted = action.engages_halt();
        for DeadManLinkTrip { venue, symbol, source, also_tripped } in &tripped {
            tracing::warn!(
                target: "vike_core::link_deadman",
                %venue,
                %symbol,
                ?source,
                grace_ms,
                ?action,
                "LINK DEAD-MAN TRIPPED: this venue's feed has reported the link DISCONNECTED for \
                 longer than the grace — cancelling every resting order on THIS VENUE (and \
                 halting THIS VENUE only, if the action halts)"
            );
            if !also_tripped.is_empty() {
                // Not suppressed, and said out loud: a SECOND source of this key tripped while
                // others still hold their own trips. Acting again is deliberate (an operator may
                // have cleared HALT, and a `cancel_all` trip never halted, so orders can have been
                // placed since the first trip).
                tracing::warn!(
                    target: "vike_core::link_deadman",
                    %venue,
                    %symbol,
                    ?source,
                    ?also_tripped,
                    "LINK DEAD-MAN: a further source of this venue/symbol tripped while the \
                     sources listed in `also_tripped` are still down — acting again for it: the \
                     cancel is re-requested for whatever rests now and the venue's HALT (if the \
                     action engages it) is re-asserted"
                );
            }
        }
        // ONE cancel pass per VENUE, not per link: two symbols of one venue (or two sources of one
        // key) expiring in the same sweep are one exchange fact, and a `MassCancel` with no symbol
        // already pulls that engine's whole book. The `warn!` above stays per window, because which
        // links died is what an operator reads. The dedupe is within THIS sweep only: a window that
        // expires in a LATER sweep acts again (the latch does not suppress across sweeps).
        // In the trips' order, the latch's (its words'), so a sweep that trips two venues cancels them in one
        // reproducible order.
        let mut cancelled: Vec<vike_model::Venue> = Vec::new();
        for &DeadManLinkTrip { venue, .. } in &tripped {
            if cancelled.contains(&venue) {
                continue;
            }
            cancelled.push(venue);
            // EVERY engine of this EXCHANGE, not the venue's default account: this method's doc has
            // the two-account case.
            let engines = self.engines_of_venue(venue);
            if engines.is_empty() {
                // The venue is still recorded halted (no engines in the entry): an account of it
                // hot-started while the window is down joins the halt (`add_engine_hot`).
                if halted && let Some(ldm) = self.cold.link_deadman.as_mut() {
                    ldm.record_venue_halt(venue);
                }
                tracing::warn!(
                    target: "vike_core::link_deadman",
                    %venue,
                    "link dead-man tripped for a venue this core runs no engine for — nothing to \
                     cancel. Nothing is routed to a fallback engine: that would cancel some other \
                     venue's book; the venue is recorded halted for an account started later"
                );
                continue;
            }
            for index in engines {
                // RISK-OFF, declared, for the same reason the silence switch declares it: a cancel
                // issued because a link died must not be shed by a venue's own cancel budget.
                self.apply_intent_routed(
                    // `engines_of_venue` found this engine by `venue`: its own venue is the typed one.
                    OrderIntent::MassCancel {
                        venue: Some(self.engine(index).venue),
                        symbol: None,
                        account: None,
                    },
                    now,
                    OrderCancelIntent::RiskOff,
                    EngineRoute::Engine(index),
                );
                if halted {
                    // The venue's OWN gate: the RiskGate now denies this engine's opening orders.
                    // No other venue's engine is touched and no sentinel is written.
                    let prior = self.engine(index).trading_state;
                    if let Some(ldm) = self.cold.link_deadman.as_mut() {
                        ldm.record_halt(venue, index, prior);
                    }
                    self.engine_mut(index).trading_state = TradingState::Halted;
                }
            }
            if halted {
                tracing::warn!(
                    target: "vike_core::link_deadman",
                    %venue,
                    "LINK DEAD-MAN HALTED THE VENUE: {venue}'s engines are Halted (opening orders \
                     refused, covered reduces still admitted) until its links are Live again or \
                     an operator runs `trade venue resume` (a node-wide resume leaves it halted while a \
                     link is down). No HALT sentinel was written: every other \
                     venue keeps trading"
                );
            }
        }
        if self.keeps_recent() {
            let links = NoteCoreItem::list(
                tripped
                    .iter()
                    .map(|t| NoteCoreItem::Link {
                        venue: t.venue,
                        symbol: t.symbol,
                        source: AsDebug(t.source),
                    })
                    .collect(),
            );
            self.say_liveness(if halted {
                NoteCoreLiveness::LinkDeadmanTrippedHalted { links }
            } else {
                NoteCoreLiveness::LinkDeadmanTripped { links }
            });
        }
        self.hot.dirty = true;
        self.refresh_status();
    }

    /// The link dead-man's two market-clock lines (decision 0336), one INFO per venue: a venue whose
    /// market closed with a link down (the window parked, no trip while closed), and one whose market
    /// woke with a link still down (a fresh window from this sweep). Nothing else on the clock is said.
    ///
    /// How often: once per link dead-man sweep in which a venue's market closed or woke with a link down.
    #[cold]
    #[inline(never)]
    fn say_link_market_hours(&self, LinkMarketHours { asleep, woke }: LinkMarketHours) {
        let config = self.hot.config.link_deadman.as_ref();
        let grace_ms = config.map_or(0, |c| c.grace.as_millis());
        let reopen_min =
            config.and_then(|c| c.clock.as_ref()).map_or(0, |c| c.reopen_grace.as_secs() / 60);
        // a plain inner function: a log line's words, built outside the core's generic code
        fn cells(
            links: &[(
                vike_model::Venue,
                vike_marketdata::Symbol,
                vike_venues::link_deadman::DeadManLinkSource,
            )],
        ) -> String {
            links.iter().map(|(_, s, src)| format!("{s} [{src:?}]")).collect::<Vec<_>>().join(", ")
        }
        for links in asleep.chunk_by(|a, b| a.0 == b.0) {
            let (venue, links) = (links[0].0, cells(links));
            tracing::info!(
                target: "vike_core::link_deadman",
                %venue,
                "LINK DEAD-MAN ASLEEP with a link down: {venue}'s market closed while {links} was \
                 down. No trip while it is closed; a link still down {reopen_min} min after the open \
                 gets a fresh {grace_ms} ms window"
            );
        }
        for links in woke.chunk_by(|a, b| a.0 == b.0) {
            let (venue, links) = (links[0].0, cells(links));
            tracing::info!(
                target: "vike_core::link_deadman",
                %venue,
                "LINK DEAD-MAN AWAKE with a link still down: {venue}'s market has been open \
                 {reopen_min} min and {links} is still down; it trips in {grace_ms} ms unless it \
                 comes back"
            );
        }
    }

    /// Release every venue the link dead-man halted whose links are all up again: each engine goes
    /// back to the state it held BEFORE the halt, and only if it is still `Halted` (anything else
    /// moved it on, and re-arming never loosens). Runs at every link sweep, so a `Live` is honoured
    /// within one sweep, and so is a window that was forgotten (an account stopped on purpose) or
    /// discarded (an idle price-only venue). A core that has FAULTED (`CoreCold::fault`: the panic safe
    /// state) releases nothing, and no operator word loosens that either ([`Self::set_trading_state`]'s
    /// doc). A release waits for NO reconcile pass: a lost
    /// price stream loses no fill, and a trade link that may have lost events says so itself
    /// (`vike_execution::TradingStatusFact::EventsMissed`), as a resume the gatewayhub's ring served does not.
    ///
    /// How often: once per link dead-man sweep of a core whose link dead-man is armed.
    fn rearm_link_halted(&mut self) {
        if self.cold.fault.is_some() {
            return;
        }
        let Some(recovered) = self.cold.link_deadman.as_mut().map(DeadManLink::take_recovered)
        else {
            return;
        };
        let released = !recovered.is_empty();
        for (venue, engines) in recovered {
            for (index, prior) in engines {
                let e = self.engine_mut(index);
                if e.trading_state == TradingState::Halted {
                    e.trading_state = prior;
                }
            }
            tracing::info!(
                target: "vike_core::link_deadman",
                %venue,
                "LINK DEAD-MAN RE-ARMED THE VENUE: every link of {venue} is up again, so its \
                 engines are back to the trading state they held before the halt"
            );
            self.say_liveness(NoteCoreLiveness::LinkDeadmanRearmed { venue });
            self.hot.dirty = true;
        }
        if released {
            self.refresh_status();
        }
    }

    /// The operator's `trade venue resume` (`Command::ResumeVenue`, decision 0180): release the link
    /// dead-man's halt of ONE venue early and touch nothing else, which `SetTradingState` cannot do
    /// (it also clears every other venue's halt and the drawdown latch). The verdict is a WARN either
    /// way, and a ring note: an operator verb's outcome must survive a `warn` file level, because the
    /// hub's audit line only says the command reached the queue.
    ///
    /// See [`Self::try_resume_venue`] for the rules.
    ///
    /// How often: once per operator `Command::ResumeVenue` (`trade venue resume`).
    pub(crate) fn resume_venue(&mut self, venue: vike_model::Venue, force: bool) {
        match self.try_resume_venue(venue, force) {
            Ok(said) => {
                tracing::warn!(
                    target: "vike_core::link_deadman",
                    %venue,
                    force,
                    "OPERATOR RESUMED THE VENUE: {said}"
                );
                self.say_liveness(NoteCoreLiveness::VenueResumed { venue, said });
            }
            Err(why) => {
                tracing::warn!(
                    target: "vike_core::link_deadman",
                    %venue,
                    force,
                    "OPERATOR RESUME OF THE VENUE REFUSED, nothing changed: {why}"
                );
                self.say_liveness(NoteCoreLiveness::VenueResumeRefused { venue, why });
            }
        }
        self.hot.dirty = true;
        self.refresh_status();
    }

    /// The rules of [`Self::resume_venue`], as a verdict. Refused (and NOTHING changed) when: the core
    /// has faulted (the panic safe state, which no operator word loosens: [`Self::set_trading_state`]'s
    /// doc); the link dead-man is not armed here; the core runs no engine of `venue` and the latch holds
    /// no halt of it; one of the venue's links is still down and
    /// `force` is not given; or the latch holds no halt of the venue AND the node is `Halted` (that is
    /// a node-wide halt, `resume`'s to lift) or none of the venue's engines is `Halted`.
    ///
    /// Otherwise each `Halted` engine of the venue goes back to the state the latch recorded before
    /// the halt. A halt the latch does not hold (the overlay is not journaled, so a halt restored from
    /// a Snapshot after a restart has none) goes to THE NODE'S state ([`CoreCold::node_floor`], which a
    /// restart rebuilds as the minimum across the restored engines): an operator `halt` or a drawdown
    /// `Reducing` that landed on a link-halted venue is the node's and stays, while another ACCOUNT's own
    /// `halt`/`reduce` is not a fact about the node and is not read. The verb never loosens the node.
    /// A forced resume with a link down starts the venue's windows over (see
    /// [`DeadManLink::restart_windows`]).
    ///
    /// How often: once per operator `Command::ResumeVenue` ([`Self::resume_venue`]).
    fn try_resume_venue(
        &mut self,
        venue: vike_model::Venue,
        force: bool,
    ) -> Result<NoteCoreVenueResumed, RefusalCoreVenueResume> {
        let engines = self.engines_of_venue(venue);
        if self.cold.fault.is_some() {
            return Err(RefusalCoreVenueResume::Faulted);
        }
        let Some(ldm) = self.cold.link_deadman.as_ref() else {
            return Err(RefusalCoreVenueResume::NotArmed { venue });
        };
        if engines.is_empty() && !ldm.is_venue_halted(venue) {
            return Err(RefusalCoreVenueResume::NoEngine { venue });
        }
        let down = ldm.down_links(venue);
        if !down.is_empty() && !force {
            return Err(RefusalCoreVenueResume::LinkDown {
                venue,
                down: vike_errors::List::texts(&down),
            });
        }
        let recorded = ldm.is_venue_halted(venue);
        // The fallback state: THE NODE'S (`node_floor`), read BEFORE anything changes. Only needed (and
        // only able to refuse) when the latch holds nothing for the venue. ⚠ Never another account's own
        // state: an account-scoped `halt` or `reduce` of a sibling is not a fact about the node.
        let beyond = self.cold.node_floor;
        if !recorded && beyond == TradingState::Halted {
            return Err(RefusalCoreVenueResume::NodeHalt { venue });
        }
        let mut resumed = 0usize;
        // The route keys of the engines the NO-OVERLAY fallback lifts: it cannot tell a halt the dead-man set
        // (lost to a restart) from one an operator set on that account (`trade account`), so it lifts
        // every `Halted` engine of the venue, and the note names them.
        let mut lifted: Vec<String> = Vec::new();
        match self.cold.link_deadman.as_mut().and_then(|ldm| ldm.take_halt(venue)) {
            Some(priors) => {
                for (index, prior) in priors {
                    let e = self.engine_mut(index);
                    if e.trading_state == TradingState::Halted {
                        e.trading_state = prior;
                        resumed += 1;
                    }
                }
            }
            None => {
                for index in engines {
                    // A held twin comes back closing-only, whatever the node's state is.
                    let to = if self.cold.account_holds.contains_key(&index) {
                        stricter_of(beyond, HOLD_FLOOR)
                    } else {
                        beyond
                    };
                    let e = self.engine_mut(index);
                    if e.trading_state == TradingState::Halted {
                        e.trading_state = to;
                        resumed += 1;
                        lifted.push(e.route_key.to_string());
                    }
                }
                if resumed == 0 {
                    return Err(RefusalCoreVenueResume::NothingHalted { venue });
                }
            }
        }
        let now = self.hot.engine.now_ms;
        let restarted = !down.is_empty();
        if restarted && let Some(ldm) = self.cold.link_deadman.as_mut() {
            ldm.restart_windows(venue, now);
        }
        let lifted = vike_errors::List::texts(lifted);
        let (down_count, down) = (down.len(), vike_errors::List::texts(&down));
        Ok(match (recorded, restarted) {
            (true, false) => NoteCoreVenueResumed::Restored { resumed },
            (false, false) => NoteCoreVenueResumed::Unrecorded { resumed, lifted },
            (true, true) => NoteCoreVenueResumed::Forced { resumed, down_count, down },
            (false, true) => {
                NoteCoreVenueResumed::UnrecordedForced { resumed, lifted, down_count, down }
            }
        })
    }

    /// The operator's node-wide `SetTradingState(st)` (`resume` is `Active`). Every engine goes to `st`
    /// EXCEPT those of a venue whose link is still down: that venue stays `Halted` (its link
    /// dead-man halt is not the operator's to reopen blind; the latch's priors become `st`), the core
    /// logs `RESUME LEFT <venue> HALTED` and says it in the ring (`NoteCoreLiveness::ResumeLeftHalted`), and `Command::ResumeVenue` with
    /// `force` is the override. A venue whose links are all up is simply set to `st` and its overlay
    /// forgotten; an engine of no halted venue, the drawdown latch and an operator halt behave as
    /// they always did (`st` replaces the state, nothing re-arms over it). ONE exception, by design: an
    /// engine under an ACCOUNT HOLD (`Command::HoldAccount`, a lane twin kept up only to be closed) is
    /// never set below `Reducing`; the word becomes the state it returns to when the hold is released.
    ///
    /// ⚠ The command is journaled and a replay core (the boot restore's tail, the offline verifier) has
    /// no link dead-man, so it would apply `st` to EVERY engine. When this call keeps a venue halted it
    /// therefore writes a `Snapshot` of the engines as they are, which the restore takes as its base with
    /// nothing after it (`write_snap`; the journal format is untouched). The offline determinism fence
    /// cannot reproduce such a journal, but a core running the link dead-man journals its waker records
    /// (`journal_waker_records`) and the verifying scope refuses a tail with one
    /// (`JournalReplayRefoldOptions::VERIFY`).
    ///
    /// **A FAULTED core is not reopened** (decision 0302, the owner's ruling of 2026-11-23, which amends 0188 and
    /// keeps 0273's "until the process restarts"): a word looser than `Halted` changes nothing, is said (`REFUSED`) and is not journaled
    /// ([`Self::reopens_a_faulted_core`], read by `dispatch`'s `journaled` guard), because a panic may have left
    /// an engine half-folded and only a restart's journal restore is trusted to rebuild it.
    ///
    /// How often: once per node-wide `SetTradingState` command.
    pub(crate) fn set_trading_state(&mut self, st: TradingState) {
        // `reopens_a_faulted_core` holds only while a fault is set.
        if self.reopens_a_faulted_core(st)
            && let Some(fault) = self.cold.fault.as_ref().map(NoteCoreFault::of)
        {
            let state = AsDebug(st);
            // A journal fence halt keeps the word for its exit `Snapshot` (`JournalFenceHalt`): a stricter one binds the
            // clean restart, as an account-scoped one does.
            let note = match self.cold.journal_fence_halt.get_mut() {
                Some(fence) => {
                    fence.raise_node(st, TradingStatusCause::Operator);
                    NoteCoreLiveness::NodeStateRefusedFence { state, fault }
                }
                None => NoteCoreLiveness::NodeStateRefusedFault { state, fault },
            };
            tracing::warn!(target: "vike_core::core", "{note}");
            self.say_liveness(note);
            self.hot.dirty = true;
            return;
        }
        // An operator's `halt` while the journal fence's halt holds is journaled, and the exit `Snapshot` states it.
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            fence.raise(st);
        }
        // The accounts this word REOPENS: engines that are stricter than it leaves them and stricter than the
        // node's own state, i.e. an account halted or reduced on its own (`trade account`). Read BEFORE
        // anything moves; a link-held engine is the dead-man's, not the account's, and a node-wide halt or
        // latch that set an engine is the node's (the engine is not stricter than the old floor).
        let was = self.cold.node_floor;
        let reopened: Vec<NoteCoreItem> = (0..=self.hot.extra_engines.len())
            .filter(|&index| !self.is_retired(index) && !self.link_held(index))
            .filter_map(|index| {
                let before = self.engine(index).trading_state;
                let after = if self.cold.account_holds.contains_key(&index) {
                    stricter_of(st, HOLD_FLOOR)
                } else {
                    st
                };
                (before.strictness() > after.strictness() && before.strictness() > was.strictness())
                    .then(|| NoteCoreItem::Reopened {
                        account: self.engine(index).route_key,
                        before: AsDebug(before),
                    })
            })
            .collect();
        // The node-wide word REPLACES the floor, so only a node-wide `Active` clears what a latch or an
        // earlier node-wide halt holds against an account-scoped state ([`Self::set_account_trading_state`]).
        self.cold.node_floor = st;
        // The operator's word, the profile's initial state among them (`send_initial_trading_state`).
        self.hot.status.node_cause = TradingStatusCause::Operator;
        let kept =
            self.cold.link_deadman.as_mut().map(|ldm| ldm.resume_halts(st)).unwrap_or_default();
        let kept_any = !kept.is_empty();
        // A held engine keeps its closing-only floor; the word is what it returns to when released.
        for hold in self.cold.account_holds.values_mut() {
            hold.free = st;
        }
        for index in 0..=self.hot.extra_engines.len() {
            if self.link_held(index) {
                // A still-down venue's engine stays Halted; a hold on it still binds the state it returns to.
                if self.cold.account_holds.contains_key(&index)
                    && let Some(ldm) = self.cold.link_deadman.as_mut()
                {
                    ldm.raise_prior_of(index, HOLD_FLOOR);
                }
                continue;
            }
            let held = self.cold.account_holds.contains_key(&index);
            self.engine_mut(index).trading_state =
                if held { stricter_of(st, HOLD_FLOOR) } else { st };
        }
        for (venue, links) in kept {
            tracing::warn!(
                target: "vike_core::link_deadman",
                %venue,
                links = %links.join(", "),
                "RESUME LEFT {venue} HALTED: its link is still down (use trade venue resume {venue} --force)"
            );
            self.say_liveness(NoteCoreLiveness::ResumeLeftHalted { venue });
            self.hot.dirty = true;
        }
        if !reopened.is_empty() {
            let (count, accounts) = (reopened.len(), NoteCoreItem::list(reopened));
            let note = NoteCoreLiveness::NodeReopened {
                state: AsDebug(st),
                count,
                accounts: accounts.clone(),
            };
            tracing::warn!(target: "vike_core::core", %accounts, "{note}");
            self.say_liveness(note);
            self.hot.dirty = true;
        }
        if kept_any || !self.cold.account_holds.is_empty() {
            // The journaled `SetTradingState` replays as "every engine" (a replay core has no link
            // dead-man, and no account hold: neither is in a `Snapshot`), which would reopen the venue this
            // call just kept halted, or loosen a held engine below its closing-only floor. A `Snapshot` after
            // it is the latest restore base, holding the engines as they ARE, and the tail after it is
            // empty. Journal-less cores write nothing. Cold: one operator verb.
            let now = self.hot.engine.now_ms;
            self.write_snap(now);
        }
        self.refresh_status();
    }

    /// Forget every venue-scoped link halt: a node-wide stop (the silence dead-man) halted every
    /// engine, and nothing may re-arm over it.
    ///
    /// How often: once per trip of the silence dead-man that engages HALT ([`Self::sweep_deadman`]).
    pub(crate) fn clear_link_halts(&mut self) {
        if let Some(ldm) = self.cold.link_deadman.as_mut() {
            ldm.clear_halts();
        }
    }

    /// The operator's ACCOUNT-scoped state (`Command::SetAccountTradingState`): the engine of
    /// `route_key` goes to `st` and no other engine is touched, which the node-wide
    /// [`Self::set_trading_state`] cannot do (it also loosens every engine a latch or an operator halt
    /// holds). Cold: one operator verb or one account-watcher edge, never the fold.
    ///
    /// **Precedence: the stricter state wins, and only a node-wide `Active` clears what the node
    /// holds.** [`CoreCold::node_floor`] is the strictest state any node-wide rule asked for (the
    /// drawdown latch, a node-wide `halt`/`reduce`, the silence dead-man, a faulted core); a state looser
    /// than it lands AT it, said in the ring and the log, and a tighter one always lands. So an
    /// account-scoped `Active` can lift what an earlier account-scoped state put on the engine, or what a
    /// restart restored (a refused snapshot's `Halted`, with no node rule behind it), and can never lift
    /// the latch's `Reducing`.
    ///
    /// **A link-held engine is skipped.** An engine the link dead-man holds `Halted` (its venue's link is
    /// down) keeps that hold, and only [`Command::ResumeVenue`] releases it: a tighter state is remembered
    /// for when the venue is released (`DeadManLink::raise_prior_of`), a looser one is dropped, and the
    /// ring says which. An unknown route key, and a STOPPED account (decision 0169), are refused.
    ///
    /// ⚠ Journaled, and a replay core has neither the link overlay nor the latch behind the floor, so
    /// it would apply `st` where this call refused or clamped it. Exactly as [`Self::set_trading_state`]
    /// does when it keeps a venue halted, a call whose outcome differs from `st` writes a `Snapshot` of the
    /// engines as they are, which the restore takes as its base with nothing after it.
    ///
    /// How often: once per `SetAccountTradingState` command (an operator verb or an account-watcher edge).
    #[inline(never)]
    pub(crate) fn set_account_trading_state(&mut self, route_key: AccountRef, st: TradingState) {
        let Some(index) = self.running_engine_of(route_key) else {
            self.refuse_unrunning_account(route_key);
            return;
        };
        let now = self.hot.engine.now_ms;
        if self.link_held(index) {
            let tighter =
                self.cold.link_deadman.as_mut().is_some_and(|ldm| ldm.raise_prior_of(index, st));
            // The operator's word is also what a HELD engine returns to when its hold is released (the
            // non-link branch below writes it the same way), and a looser one never replaces a stricter.
            let free_tighter = self.cold.account_holds.get_mut(&index).is_some_and(|hold| {
                let tighter = st.strictness() > hold.free.strictness();
                if tighter {
                    hold.free = st;
                }
                tighter
            });
            let (account, state) = (route_key, AsDebug(st));
            let note = if tighter || free_tighter {
                NoteCoreLiveness::AccountStateSkippedRemembered { account, state }
            } else {
                NoteCoreLiveness::AccountStateSkippedDropped { account, state }
            };
            tracing::warn!(target: "vike_core::link_deadman", %route_key, "{note}");
            self.say_liveness(note);
            // Journaled only when something was remembered (`account_command_lands`), and then a replay
            // core, which has no link overlay, would apply the word to the engine: the `Snapshot` holds it as it IS.
            if tighter || free_tighter {
                self.write_snap(now);
                // What the engine returns to at the release is the operator's word now.
                self.status_account_cause(index, TradingStatusCause::OperatorAccount);
                self.refresh_status();
            }
            return;
        }
        let held = self.cold.account_holds.contains_key(&index);
        let before = self.engine(index).trading_state;
        let target = self.account_state_target(index, st);
        // While the journal fence's halt holds the engine stays `Halted` (clamped below) and its `Snapshot` states the
        // prior (`journaled_trading_state`): a stricter word raises that, written at once so a crash keeps it.
        if self.cold.journal_fence_halt.get_mut().is_some_and(|fence| fence.raise_engine(index, st))
        {
            self.write_snap(now);
        }
        if let Some(hold) = self.cold.account_holds.get_mut(&index) {
            hold.free = st; // the operator's word is what the engine returns to when the hold is released
        }
        self.engine_mut(index).trading_state = target;
        if target == st {
            tracing::info!(target: "vike_core::core", %route_key, state = ?st, "account trading state set");
            self.say_liveness(NoteCoreLiveness::AccountStateSet {
                account: route_key,
                state: AsDebug(st),
            });
        } else {
            // The engine lands at the node's floor: `target` is that floor.
            let note = NoteCoreLiveness::AccountStateClamped {
                account: route_key,
                asked: AsDebug(st),
                floor: AsDebug(target),
            };
            tracing::warn!(target: "vike_core::core", %route_key, "{note}");
            self.say_liveness(note);
            // Journaled only when it changed something (`account_command_lands`), and then a replay core,
            // which has not got the latch behind the floor, may fold the unclamped word: the `Snapshot` holds
            // the engines as they ARE.
            if held || target != before {
                self.write_snap(now);
            }
        }
        // A clamped word reads as the floor's cause: the explain chain asks the floor before this one.
        self.status_account_cause(index, TradingStatusCause::OperatorAccount);
        self.refresh_status();
    }

    /// **HOLD one account's engine closing-only, or release it** (`Command::HoldAccount`): the account
    /// watcher's door for a lane twin it keeps up only to be closed.
    ///
    /// A hold is a FLOOR on the engine at `Reducing` that the node-wide [`Self::set_trading_state`] cannot
    /// loosen, so a `trade halt` then `trade resume`, or the profile's `initial_trading_state`, leaves a
    /// kept-up twin closing-only. It only RAISES: an engine already `Halted` stays `Halted`. The state the
    /// engine would hold without the hold is remembered ([`AccountHold::free`]) and a RELEASE lifts exactly
    /// that, and only if the engine is still at the hold's own `Reducing`: an operator's account-scoped
    /// `Halted`, or a `Reducing` that was there before the hold, is left alone, and an engine with no hold
    /// (an account restarted meanwhile is a NEW engine) is not touched at all. A lift never goes below the
    /// node's own state ([`CoreCold::node_floor`]).
    ///
    /// An engine the link dead-man holds `Halted` stays so: the hold raises the state it returns to, and a
    /// release of it is not lowered here. Journaled; a replay core has no link overlay and no latch behind
    /// the node's floor, so a call whose outcome depends on either writes a `Snapshot`, as the account-scoped
    /// state does. Cold, never the fold.
    ///
    /// How often: once per `HoldAccount` command (the account watcher's edge).
    #[inline(never)]
    pub(crate) fn hold_account(&mut self, route_key: AccountRef, hold: bool) {
        let Some(index) = self.running_engine_of(route_key) else {
            self.refuse_unrunning_account(route_key);
            return;
        };
        let now = self.hot.engine.now_ms;
        let link_held = self.link_held(index);
        if hold {
            if self.cold.account_holds.contains_key(&index) {
                return; // already held: said when it was set
            }
            let free = self
                .cold
                .link_deadman
                .as_ref()
                .and_then(|ldm| ldm.prior_of(index))
                .unwrap_or(self.engine(index).trading_state);
            self.cold.account_holds.insert(index, AccountHold { free });
            if link_held {
                if let Some(ldm) = self.cold.link_deadman.as_mut() {
                    ldm.raise_prior_of(index, HOLD_FLOOR);
                }
                self.write_snap(now);
            } else {
                let held = stricter_of(free, HOLD_FLOOR);
                self.engine_mut(index).trading_state = held;
            }
            tracing::warn!(target: "vike_core::core", %route_key, "account HELD closing-only (Reducing)");
            self.say_liveness(NoteCoreLiveness::AccountHeld { account: route_key });
            self.refresh_status();
            return;
        }
        let Some(AccountHold { free }) = self.cold.account_holds.remove(&index) else {
            return; // no hold on this engine (a restarted account is a new engine): nothing to release
        };
        let now_state = self.engine(index).trading_state;
        let to = stricter_of(free, self.cold.node_floor);
        // While a journal fence halt holds the engine stays `Halted`; the release is what its exit `Snapshot` states.
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            fence.release_hold(index, HOLD_FLOOR, free);
        }
        if link_held {
            if let Some(ldm) = self.cold.link_deadman.as_mut() {
                ldm.release_prior_of(index, HOLD_FLOOR, to);
            }
            self.write_snap(now);
        } else if now_state == HOLD_FLOOR && free.strictness() < HOLD_FLOOR.strictness() {
            self.engine_mut(index).trading_state = to;
            // A replay core folds the release without the latch's floor.
            if to != free {
                self.write_snap(now);
            }
        }
        tracing::info!(target: "vike_core::core", %route_key, "account hold released");
        let after = AsDebug(self.engine(index).trading_state);
        self.say_liveness(NoteCoreLiveness::AccountHoldReleased {
            account: route_key,
            from: AsDebug(now_state),
            to: after,
        });
        self.refresh_status();
    }

    /// Whether `cmd`, an account-scoped command, would CHANGE anything given the core as it stands: what
    /// the `journaled` match of `dispatch` asks, so a command that cannot land (an unknown or stopped
    /// account, a release with no hold, a hold already held, a state the engine already holds) is never
    /// journaled. Without it a no-op would stamp the segment format 21 and close the rollback door for
    /// nothing, and a replay core, which has no retirement, could fold what the live core refused.
    /// Any other command is `true`. A single read of the engine tables, per COMMAND.
    ///
    /// `#[inline(never)]` on this and the two helpers that apply the commands: each has ONE call site in
    /// `dispatch`, the shape the optimizer inlines first, and `dispatch` is the function the core-hop p99
    /// gate runs through (vike-core is the latency-measured crate). Cold code stays out of its frame.
    ///
    /// How often: once per `SetAccountTradingState` or `HoldAccount` command, asked by `dispatch`'s `journaled` match.
    #[inline(never)]
    pub(crate) fn account_command_lands(&self, cmd: &Command) -> bool {
        match cmd {
            Command::SetAccountTradingState { route_key, state } => {
                let Some(index) = self.running_engine_of(*route_key) else { return false };
                if let Some(prior) =
                    self.cold.link_deadman.as_ref().and_then(|ldm| ldm.prior_of(index))
                {
                    // A link-held engine stays `Halted`: the word lands only where something is
                    // REMEMBERED, a stricter state than the venue returns to or than a hold returns to.
                    let free_tighter = self
                        .cold
                        .account_holds
                        .get(&index)
                        .is_some_and(|hold| state.strictness() > hold.free.strictness());
                    return state.strictness() > prior.strictness() || free_tighter;
                }
                self.cold.account_holds.contains_key(&index)
                    || self.account_state_target(index, *state) != self.engine(index).trading_state
            }
            Command::HoldAccount { route_key, hold } => {
                let Some(index) = self.running_engine_of(*route_key) else { return false };
                self.cold.account_holds.contains_key(&index) != *hold
            }
            _ => true,
        }
    }

    /// Whether the node-wide `st` would loosen a core that has FAULTED ([`Self::set_trading_state`] refuses it):
    /// any word but `Halted` once `fault` is set. Per command, never the fold.
    ///
    /// How often: once or twice per node-wide `SetTradingState` command (`dispatch`'s `journaled` match, then
    /// [`Self::set_trading_state`]).
    pub(crate) fn reopens_a_faulted_core(&self, st: TradingState) -> bool {
        self.cold.fault.is_some() && st != TradingState::Halted
    }

    /// The RUNNING engine of `route_key` (a stopped account is none: [`Self::is_retired`]).
    ///
    /// How often: where an account-scoped command or the trading-status cache names an account by its route key; never
    /// per bar, quote, order or fill.
    pub(crate) fn running_engine_of(&self, route_key: AccountRef) -> Option<usize> {
        self.engine_index_for_route_key(route_key).filter(|&i| !self.is_retired(i))
    }

    /// Whether the link dead-man holds engine `index` `Halted` (its venue's link is down).
    ///
    /// How often: per engine where a trading-state writer, a journal stall's lift, a status refresh or a `Snapshot`
    /// asks; never per bar, quote, order or fill.
    pub(crate) fn link_held(&self, index: usize) -> bool {
        self.cold.link_deadman.as_ref().is_some_and(|ldm| ldm.prior_of(index).is_some())
    }

    /// **The trading state engine `index`'s `Snapshot` journals** (`write_snap`): its own, except in the EXIT `Snapshot`
    /// of a node the journal fence halted (`write_exit_snap`), which states the state the engine held before that halt
    /// (`JournalFenceHalt::prior`), so a clean restart does not restore the fence's halt (the owner's 2A of
    /// 2026-11-24). Every earlier `Snapshot` states the halt: a crash refolds its tail from one, and a refold over
    /// the pre-halt state would accept what the halted node denied. In the exit one a kept-up twin's hold, which a
    /// restart forgets, keeps its closing-only floor, and an engine the link dead-man holds journals its own `Halted`,
    /// as without the fence. Per engine at `Snapshot` cadence, never the fold.
    ///
    /// How often: once per engine of each journal `Snapshot` written and of a journal stall's lift.
    pub(crate) fn journaled_trading_state(&self, index: usize) -> TradingState {
        match self.cold.journal_fence_halt.as_ref() {
            Some(fence) if fence.at_exit && !self.link_held(index) => {
                let prior = fence.prior(index);
                if self.cold.account_holds.contains_key(&index) {
                    stricter_of(prior, HOLD_FLOOR)
                } else {
                    prior
                }
            }
            _ => self.engine(index).trading_state,
        }
    }

    /// The state an account-scoped `st` leaves engine `index` in: the stricter of `st`, the node's state and,
    /// for a held engine, the hold's `Reducing`.
    ///
    /// How often: once per account-scoped state command, and once more where `dispatch`'s `journaled` match asks
    /// whether it lands.
    fn account_state_target(&self, index: usize, st: TradingState) -> TradingState {
        let floor = if self.cold.account_holds.contains_key(&index) {
            stricter_of(self.cold.node_floor, HOLD_FLOOR)
        } else {
            self.cold.node_floor
        };
        stricter_of(st, floor)
    }

    /// One refusal of an account-scoped command: the route key names no RUNNING engine. A WARN and a ring
    /// note, nothing changed (and, being refused, nothing journaled: [`Self::account_command_lands`]).
    ///
    /// How often: once per account-scoped command whose route key names no running engine.
    fn refuse_unrunning_account(&mut self, route_key: AccountRef) {
        let (why, note) = if self.engine_index_for_route_key(route_key).is_some() {
            (
                "the account is STOPPED (not running)",
                NoteCoreLiveness::AccountStateRefusedStopped { account: route_key },
            )
        } else {
            (
                "no engine for that route key",
                NoteCoreLiveness::AccountStateRefusedUnknown { account: route_key },
            )
        };
        tracing::warn!(target: "vike_core::core", %route_key, "account-scoped state REFUSED: {why}");
        self.say_liveness(note);
    }

    /// RAISE every engine to at least `st`, never loosening one: the drawdown latch is node-wide, and
    /// an engine the link dead-man holds `Halted` stays so while the state it returns to rises. The latch
    /// (`cold/risk.rs`'s `apply_latch_events`) is its one writer, so a floor it raises reads `DrawdownLatch`.
    ///
    /// How often: once per trip of the drawdown latch (`apply_latch_events`).
    pub(crate) fn raise_trading_state(&mut self, st: TradingState) {
        if st.strictness() > self.cold.node_floor.strictness() {
            self.cold.node_floor = st; // the latch's word binds every account-scoped state too
            self.hot.status.node_cause = TradingStatusCause::DrawdownLatch;
        }
        if let Some(ldm) = self.cold.link_deadman.as_mut() {
            ldm.raise_priors(st);
        }
        // ...and what a journal fence halt goes back to: a stall's lift and a clean restart keep the latch's floor.
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            fence.raise_node(st, TradingStatusCause::DrawdownLatch);
        }
        for index in 0..=self.hot.extra_engines.len() {
            let e = self.engine_mut(index);
            if e.trading_state.strictness() < st.strictness() {
                e.trading_state = st;
            }
        }
        self.refresh_status();
    }
}
