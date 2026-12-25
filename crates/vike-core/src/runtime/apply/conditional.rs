//! HOT: tests `reduce_only` on every order of a usual run (`arm_core_held_stop`); no split without an F0.
//! The emulated-conditional arms of `apply_intent_routed` — `ArmConditional` and
//! `DisarmConditional` — one method each.
//!
//! **An operator's CORE-HELD reduce-only stop** (the rule of 2026-10-26: a stop-loss on every venue). `lower_submit` calls
//! `crates/vike-core/src/runtime/apply/conditional.rs`'s `arm_core_held_stop` BEFORE the order client id mint (and AFTER the explicit-id
//! check, whose id the arm keeps: the cancel rule below). Its doc is the eligibility rule: a reduce-only `stop` with a trigger price (the
//! operator's `--type stop --reduce-only`, or a mounted strategy's `LiveBrokerState::submit_stop_reduce`: the route only says who owns the
//! arm; a mounted strategy's stop: `crates/vike-core/CLAUDE.md`'s "Local traps"), and since wave 3 and decision 0267 the other trigger kinds and the attribute forms, whose ROUTED engine's
//! capability row refuses it (`PreflightDeny::Trigger`, `PreflightDeny::ReduceOnly`, or `PreflightDeny::Attribute` of `adjust`) is armed through
//! `arm_conditional_as(.., reduce_only = true, ..)` instead of refused; anything else, entries included, falls through to the unchanged
//! mint and refusal.
//! ⚠ **The fire is the reduce-only MARKET every row lists** (`reduce_only_kinds_are_a_subset_of_the_kinds_and_keep_the_market_close`
//! in `vike-venues` is what makes that true for a row that gains this shape), so the venue is never asked for what its row refused; a
//! stop-limit, a limit-if-touched take-profit and a trailing-limit FIRE A REDUCE-ONLY LIMIT (`OrderEmulationFire::limit`, `fired_request`),
//! so they are held only where the row takes a reduce-only `limit` (a row whose reduce-only kinds hold no `limit` refuses them at accept, decision 0219's shape); and
//! ⚠ **a BRACKET never reaches `arm_core_held_stop`** (`lower_bracket` preflights its legs and refuses the whole bracket), so a bracket on
//! such a row stays refused whole and arms nothing. Two roster matrix tests in
//! `crates/vike-core/src/runtime/tests/apply/conditionals_preflight/core_held_stop.rs`,
//! `only_a_reduce_only_stop_the_row_refuses_is_held_and_every_other_order_is_judged_as_before` and
//! `the_attribute_waves_forms_are_held_exactly_where_the_row_refuses_them`, pin the held set, every venue x kind, by name: a row edit
//! that adds or retires a venue or a kind is read, not missed. The book applies the forms' laws through the oracle
//! (`crate::emulator`'s module doc); `reconcile_stops` counts a percent trail and an adjustable stop as cover, a trailing take-profit not.
//! ⚠ **`arm_conditional_as` arms nothing its journal
//! record cannot restate whole** (`OrderEmulationArm::from_record(&OrderEmulationRecord::of_arm(..)) == armed`, per arm, cold): a restart and every
//! `Snapshot` re-arm from that record, so a term `vike_model::ConditionalKindTerms` does not carry would come back as ANOTHER order; such an arm keeps the
//! row's refusal instead. A new arm term goes into `ConditionalKindTerms` first. **Every arm's trigger rests on its engine's grid** (ruling
//! G1): `arm_conditional_as` puts a stop's, a stop-limit's and a take-profit's trigger on `gate.limits.grid_for(symbol)` by the gate's own rule
//! (`vike_risk::working_trigger_on_grid`) before it journals the arm, so the record, a `Snapshot` and a restore carry the level it fires at; an
//! arm restored from a journal written before that keeps its stated level. ⚠ An adjustment is market data like a trailing extreme: the
//! replay fence (`crates/vike-core/src/replay/entry.rs`'s `conditionals_hash`) hashes an arm that still carries one AS ITS TARGET, so a stop that
//! adjusted between two `Snapshot`s is no divergence (`tests/journal/conditional_journal/adjusted_stop_fence.rs`).
//! ⚠ **The decision reads the request, the capability table at the routed engine's stated tier, the stopped-account list and the registry (an explicit id), and NO setting**:
//! the operator's `Command` is re-applied through here by the replay core, whose `CoreConfig` takes every setting from `default()`, so a branch on a setting would
//! arm live and refuse in replay (an `order_client_id_sequence` and registry mismatch). The flag lives in `OrderEmulationArmRoute::reduce_only` (`cond_engine`) and on
//! the journaled `vike_journal::OrderEmulationRecord::reduce_only`, NOT on `OrderEmulationArm`; `write_snap`
//! captures it from `cond_engine`, and ⚠ **`restore_arm_routes` must re-insert it**: a single-account box journals no route key and the arm has
//! no mount, so the old lookup found no engine and the flag was lost (a reduce-only arm with no placeable engine is DISARMED, said by
//! name). `submit_fired` spends the row first, then `core_held_fire_quantity` caps the close (a market, or the limit its kind releases) to the arm's own engine's
//! `Engine::gate_position_size_of_key` LESS the reduce-only closes already in flight (`core_held_closes_in_flight`: `closes_in_flight`'s markets and crossing limits, the margin call's own
//! netting: the folded book still shows the whole position while a flatten's, a liquidation's or a first crossed stop's close waits for its
//! fill, and on a venue that sends no reduce-only flag two closes flip the position) and sends it `reduce_only`, or `drop_core_held_fire`
//! journals a `OrderEmulationDisarmed` and sends nothing; the capped request is what the write-ahead `OrderEmulationFire` carries. A core-held
//! fire nets through `core_held_closes_in_flight`, which ALSO counts every live reduce-only LIMIT a fire released
//! (`CoreCold::fired_limit_closes`, crossing or not: a gapped stop-limit's limit rests above a falling market), so a second limit fire
//! is capped or dropped in words; the risk sweeps keep `closes_in_flight` (a resting limit must not stop a margin call). Core memory:
//! after a restart such a limit counts only when it crosses.
//! `note_core_held_fire` says on the ring which order carries the spent stop (`CORE-HELD STOP <id> FIRED ... as <order client id>`, and `UNPROTECTED`
//! when that order is refused at once); a refusal that comes later from the venue is the order client id's own line. ⚠ The tick check
//! (`drive_strategy_tick`'s `RARE_TICK_CONDITIONALS` test) sits OUTSIDE the block that gives the price to the venue's DEFAULT engine: an arm
//! fires onto its own account, so a stop on a labelled account for a symbol the default engine does not hold (an admitted one) must still
//! see the venue's tick. Both lanes check a stop on its SIDE (ruling of 2026-11-15): a SELL arm on the bid, a BUY arm on the ask
//! (`ConditionalArms::check_quote` / `check_mark`; a trade print or a venue's real mark pass one price for both), and so does a
//! closed bar that carries its QUOTE SIDES (`ConditionalArms::check_bar`: a sell on the bid's path, a buy on the ask's; a bar with no
//! sides is judged on its own OHLC for both, as before). A labelled
//! engine's OWN symbol reaches this core as the price tap's top of book on the mark lane (decision 0198, 0208's amendment), and the
//! mark lane checks only `trigger_by = Mark` arms; whether a quote of that symbol also reaches the tick lane was NOT checked, so a core-held stop on a
//! labelled account's own symbol may be armed and never fire (known-limitations). `OrderIntent::Cancel` of the arm id disarms it
//! (`cancel_armed`, beside `cancel_held`; `report_unheld_cancel` knows the id), and so does a cancel of the EXPLICIT id the operator
//! armed it under: the arm keeps that id's key beside its own, ONE live arm per id (`crate::emulator`'s `OrderEmulationArmRoute::named`, its row's,
//! journaled on `vike_journal::OrderEmulationRecord::order_client_id`, restored with the arm, listed on `OrderEmulationStopView` and the
//! emulated row; decision 0207's amendment of 2026-11-26), `lower_submit` asks that id BEFORE `arm_core_held_stop`, and the id is SPENT
//! for the node's life (`OrderEmulationBook::spent_order_client_ids`, carried in every `Snapshot`'s `recent_order_client_ids`, so a refold
//! refuses it as the live core does; a fire, a clear or a cancel frees nothing). Every site an arm leaves its book calls
//! `OrderEmulationBook::forget_arm`, which takes the arm's tie out with it; a fire hands the id to the fired stop's record
//! (`OrderEmulationStopClose::named`), so a re-arm after a failed close is tied to it again, and a cancel naming a
//! FIRED stop by either id withdraws its re-arm (`withdraw_fired_stop`: the watch is live-only, the cancel's own path runs
//! unchanged, so a replay core folds the same); a MOUNT's fired stop is also named by its close's key, which the strategy's
//! `cancel(id)` and its unmount's cancel reach. ⚠ **The tick lane is `RARE_TICK_CONDITIONALS`**
//! (one bit of the rare word per tick), the profile's knob OR a core-held
//! arm resting; `refresh_tick_conditionals` recomputes it wherever an arm leaves `cond_engine`, so a new removal site calls
//! the refresh. NOT restart-proof protection: it protects only while the node runs (`docs/ops/reconcile-on-restart.md`, "A core-held
//! reduce-only stop"). ⚠ The per-tick guard is on the per-message path; the latency harness's `stop-none` / `stop-held` book variants read it.
//! ⚠ **The bit gates the LANE, the arm decides its law**: with the knob off the lane judges the core-held arms alone
//! (`fire_conditionals_at_quote`), so a strategy's plain arm keeps its bar-close law whatever else rests (the filter is
//! `ConditionalArms::check_tick`'s: written in that caller's body it moved every trading bar row +0.21 instr/bar); and a closed
//! bar judges no arm a tick judged since the book's last bar (`ConditionalArms::check_bar`, a memory-only mark per arm,
//! never in a `Snapshot` or `conditionals_hash`: `crate::emulator`'s module doc). ⚠ **ONE lane judges a book at a time**
//! (`crate::emulator`'s `LaneOrder`, memory only): the venue's LEAD tick lane, the one its tick backtest replays
//! (`vike_venues::venue_history_facts::tick_tape_lead_for`, whose arms say which venue leads with prints
//! and which with quotes), then the other of quotes and prints, then a book's top, each only after the one above has been silent
//! `LANE_SILENT_MS`; the mark lane the same, the venue's mark above the price tap's top. Two lanes of one symbol do not
//! arrive in time order, so a new caller of `drive_strategy_tick` names its lane's tag (`QuoteTick`, `TradeTick`, `BookTick`).
//! A restart is one more gap: an arm a tick lane judges (the knob, or a core-held stop) is restored MARKED, at a boot
//! and at a late join alike (`crates/vike-core/src/runtime/assemble.rs`'s `restore_conditional_books_into`), so the bar open across the restart does
//! not judge again the prices the ticks judged before the stop; the next tick judges it. A paper engine's arm, which its
//! book's quotes judge, is marked once its engine is resolved (`crates/vike-core/src/runtime/boot_restore.rs`'s
//! `restore_arm_routes`: one tier read there, the book walk in the non-generic `mark_restored_on_paper`).

use super::conditional_notes::core_held_terms;
use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// The [`OrderIntent::ArmConditional`] arm of [`Self::apply_intent_routed`]: refuse an
    /// ambiguous venue or an `Index` trigger, then mint an arm id, journal the arm and add it to its
    /// book. Arms nothing that reaches a venue, so it always returns an empty list.
    pub(super) fn arm_conditional(
        &mut self,
        c: ConditionalIntent,
        now: i64,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        self.arm_conditional_as(c, false, None, now, route);
        Vec::new()
    }

    /// [`Self::arm_conditional`] with the arm's `reduce_only` standing, and the minted arm id back, its key and its text
    /// (`None` = refused or ignored, as the note said). `reduce_only` is true for exactly two callers,
    /// [`Self::arm_core_held_stop`] (the operator's reduce-only stop on a venue with no native reduce-only
    /// stop) and the sweep that arms such a stop again after its close failed
    /// (`CoreThread::rearm_core_held_stop`, `core_held.rs`).
    /// It rides the journaled [`vike_journal::OrderEmulationRecord`] and the arm's [`OrderEmulationArmRoute`], and the
    /// fire reads it (`submit_fired`). `named` is the key of the operator's explicit id the arm keeps beside its arm id
    /// (`arm_core_held_stop` passes the submit's, `rearm_core_held_stop` the fired stop's): journaled on the same
    /// record (its text) and tied on the arm's row (`OrderEmulationBook::tie`).
    pub(crate) fn arm_conditional_as(
        &mut self,
        c: ConditionalIntent,
        reduce_only: bool,
        named: Option<OrderIdKey>,
        now: i64,
        route: EngineRoute,
    ) -> Option<(OrderIdKey, OrderClientId)> {
        let ConditionalIntent {
            venue,
            symbol,
            side,
            qty,
            price,
            trail,
            trigger_by,
            kind_terms,
            account,
        } = c;
        // The arm's typed instrument: its price reads, its grid, its book's key, its routing and its journal record.
        let key = vike_model::InstrumentKey { venue, symbol };
        // An arm naming its ACCOUNT (a strategy's leg on another account, decision 0293) lives on that
        // account's engine, or is refused as an order naming an account this core runs no engine for is.
        let engine_index = match account.as_ref() {
            Some(label) => {
                let Some(index) =
                    self.engine_index_for_route_key(AccountRef { venue: key.venue, label: *label })
                else {
                    self.refuse_unheld_account("ArmConditional", key.venue, label);
                    self.pump_client();
                    return None;
                };
                index
            }
            None => {
                // §4.2 row 1. An ARM is the risk-INCREASING side of §4.5's law even though a
                // particular arm may be protective: what it stores is a promise to SUBMIT into one
                // book later, and it names that book NOW. Fanning it out would arm N conditionals
                // that each fire an order; picking one would be the misroute this stage closes. It
                // is refused before the `arm_id` is minted, beside the `trigger_by Index` refusal
                // directly below — same shape, same reason ("never armed inert").
                if let Some(candidates) = self.ambiguous_accounts(route, venue) {
                    self.refuse_ambiguous("ArmConditional", venue, &candidates);
                    self.pump_client();
                    return None;
                }
                self.route_of_venue(route, venue).unwrap_or(0)
            }
        };
        // An arm on a STOPPED account is refused, nothing armed (decision 0169, `OrderIntent::on_stopped_account`; the
        // owner's A8 of 2026-11-29): its fire would be refused by the submit tail, so it would rest as a promise of an
        // order that never goes. One `contains` on an empty list on every core that never stopped an account.
        if self.is_retired(engine_index) {
            let (_, refusal) = self.stopped_account_refusal(engine_index);
            self.say_conditional(NoteCoreConditional::AccountStopped { refusal });
            self.pump_client();
            return None;
        }
        // The mount whose strategy armed this, when a strategy did: the fire's order is THAT
        // strategy's own. An operator's arm (`Payload`) and a core-built one (`Engine`) have none, but
        // a strategy's lowered on an engine route (a leg on another account) is the mount the lowering
        // names as its owner (`CoreHot::order_client_id_owner`, set by `lower_strategy_intent`).
        let mount = match route {
            EngineRoute::Mount(i) => Some(i),
            EngineRoute::Payload | EngineRoute::Engine(_) => self.hot.order_client_id_owner,
        };
        // Trigger-source gate (w2 trigger_by): the core has NO index lane, so an Index
        // arm could never fire — REFUSED here (before minting an id, like the
        // no-mark trailing refusal below), surfaced to recent-events, never armed
        // inert and never silently evaluated off a different series.
        if trigger_by == Some(vike_model::TriggerBy::Index) {
            self.say_conditional(NoteCoreConditional::IndexTrigger);
            return None;
        }
        // The id is minted only once the arm is known good (a trailing arm can still refuse on a
        // missing mark, and terms its kind's law cannot judge arm nothing): a refused arm that
        // burned an id would leave gaps in the sequence, which is exactly what makes a gap
        // diagnostic — an id that exists but names no arm is indistinguishable from a lost
        // record. The RESOLVED terms are journaled BEFORE the book is mutated, the same
        // write-ahead discipline `submit_fired` uses for the FIRE: a crash between the two loses
        // an arm, never hides one.
        // The arm's order: today's trailing stop (`trail`) or stop (`price`) from the legacy fields,
        // any other kind from its `kind_terms` (whose legacy fields are `None`).
        let mut order = match (kind_terms, trail, price) {
            (Some(terms), ..) => terms.working_order(side, qty),
            (None, Some(trail), _) => {
                let mut o =
                    vike_model::OrderResting::new(vike_model::OrderKind::Trailing, side, qty);
                o.trail = Some(trail);
                Some(o)
            }
            (None, None, Some(px)) => {
                let mut o = vike_model::OrderResting::new(vike_model::OrderKind::Stop, side, qty);
                o.price = Some(px);
                Some(o)
            }
            (None, None, None) => {
                self.say_conditional(NoteCoreConditional::NoLevel);
                return None;
            }
        };
        // A trailing arm with no activation level trails from the price NOW; one with a level trails from
        // NOW when NOW is already past the level, else seeds its extreme from the price that reaches it
        // (`crate::emulator`'s module doc): `vike_fills::fill_model::trailing_seed`, the paper book's law too.
        // NOW is the arm's SIDE (owner, 2026-11-15): a sell trails from the bid, a buy from the ask, as the
        // board resolves them (`resolved_position_price` of the position the arm would close); the account
        // mark when it holds none. With no level and no price above 0 the arm is refused.
        if let Some(o) = order.as_mut()
            && (o.trail.is_some() || o.trail_percent.is_some())
            && o.extreme.is_none()
        {
            let engine = self.engine(engine_index);
            let mark = engine
                .resolved_position_price(key, -f64::from(side), &self.hot.config.price_config)
                .or_else(|| engine.account_mark(key));
            o.extreme = vike_fills::fill_model::trailing_seed(o.side, mark, o.activation);
            if o.extreme.is_none() && o.activation.is_none() {
                self.say_conditional(NoteCoreConditional::TrailingNoMark);
                return None;
            }
        }
        // The trigger rests where the gate would send it to a venue (the owner's G1): on this
        // engine's grid for the symbol, a stop away from the market, a stop-limit's and a
        // take-profit's as a limit. The journaled arm carries the level it fires at, so a restart
        // restores that level.
        if let Some(o) = order.as_mut() {
            let tick = self.engine(engine_index).gate.limits.grid_for(key.symbol).tick_size;
            vike_risk::working_trigger_on_grid(o, tick);
        }
        let Some(armed) = order.and_then(|o| crate::emulator::OrderEmulationArm::of(o, trigger_by))
        else {
            self.say_conditional(NoteCoreConditional::NoKindTerms);
            return None;
        };
        let mut record = vike_journal::OrderEmulationRecord::of_arm(
            key.venue,
            key.symbol,
            &armed.order,
            trigger_by,
            reduce_only,
        );
        record.order_client_id = named;
        // Never arm what the journal cannot state whole: a restart (and every `Snapshot`) re-arms from this
        // record, so one that drops a term (a percent trail, a stop's adjustment, a trailing take-profit's
        // kind) would come back as another order. Every arm before the attributes wave restates itself.
        if crate::emulator::OrderEmulationArm::from_record(&record).as_ref() != Some(&armed) {
            self.say_conditional(NoteCoreConditional::Unstatable);
            return None;
        }
        let (arm, arm_id) = self.mint_arm_id();
        self.journal_conditional_armed(now, arm, record);
        // A duplicate id cannot occur live (the counter is monotone and, on restart, resumed from
        // the Snapshot's stamped `arm_sequence`) — the book's structural uniqueness is the backstop, and a
        // refusal here would mean that resume contract was violated upstream. Surface it, never
        // panic in the fold.
        // a mount's placing verb is arming it: what it fires is filed under the id (`release_fired`)
        let id = self.hot.placing_id.filter(|_| mount.is_some());
        let sessions = self.hot.engine.registry.sessions();
        let filed = self.cold.emulated.with(&mut self.rare, |e| {
            if !e.order_emulation_arms.entry(key).or_default().add(arm, armed) {
                return false;
            }
            // WHICH ACCOUNT this arm protects, and WHICH MOUNT armed it, recorded at the one
            // moment both are known — see `OrderEmulationBook::cond_engine`. Only for an arm that
            // actually entered a book, so the map cannot outlive its arm.
            e.cond_engine.insert(
                arm,
                OrderEmulationArmRoute {
                    engine: engine_index,
                    mount,
                    reduce_only,
                    covered: false,
                    rearms: 0,
                    id,
                    named: None,
                },
            );
            if let Some(named) = named {
                e.tie(named, arm, now, sessions);
            }
            true
        });
        if filed {
            if reduce_only {
                self.rare |= RARE_TICK_CONDITIONALS;
            }
            return Some((arm, arm_id));
        }
        self.say_conditional(NoteCoreConditional::DuplicateArm { arm: arm_id });
        None
    }

    /// The [`OrderIntent::DisarmConditional`] arm of [`Self::apply_intent_routed`]: find the arm's
    /// book by probing for its id, journal the disarm, then remove it. Always returns an empty list.
    /// The ONE body of a disarm by id: the intent carries the arm's key (its door parsed the text once); the text is
    /// rendered here, out of the dispatcher (an `apply_intent_routed` that parsed it inline paid for it on every order,
    /// plan D's N4), for the journal record and the notes.
    pub(super) fn disarm_conditional(&mut self, arm: OrderIdKey, now: i64) -> Vec<OrderClientId> {
        let arm_id = self.name_of_key(arm);
        // The individual-cancel twin of the ARM (emulator PR-2). Route by PROBING the
        // books for the id — the intent deliberately carries only `arm_id` (the minted id
        // is globally unique per core: monotone counter, Snapshot-resumed across restarts, and
        // each book refuses duplicates structurally), so the caller does not need to
        // remember the (venue, symbol) it armed on. The probe walks the books map
        // (insertion order, deterministic); books are few (one per armed (venue, symbol))
        // and this is command cadence — never the per-message fold.
        let key = self
            .cold
            .emulated
            .order_emulation_arms
            .iter()
            .find(|(_, b)| b.contains(arm))
            .map(|(k, _)| *k);
        match key {
            Some(key) => {
                // WRITE-AHEAD, the PR-1 ordering discipline: the record goes down BEFORE
                // the book mutation — a crash between the two re-applies the disarm from
                // its own write-ahead `Command`/`StrategySubmit` on restore, so it can be
                // repeated, never lost. Journaled ONLY for an actual disarm (the refusal
                // below writes nothing).
                self.journal_conditional_disarmed(now, arm);
                let removed =
                    self.cold.emulated.book_mut(key).map(|b| b.disarm(arm)).unwrap_or(false);
                debug_assert!(removed, "probe found the arm; disarm must remove it");
                // The arm left its book, so its account entry (and the operator's id beside it) goes with it —
                // see `OrderEmulationBook::cond_engine` for the bound this keeps.
                self.cold.emulated.with(&mut self.rare, |e| e.forget_arm(arm));
                self.refresh_tick_conditionals();
                // Confirm on the same surface the ARM's refusals use (recent-events):
                // armed conditionals have no snapshot view yet, so a silent removal would
                // leave the operator unable to tell a disarm happened at all.
                self.say_conditional(NoteCoreConditional::Disarmed { arm: arm_id });
            }
            None => {
                // Unknown/stale id: a LOUD no-op — never a panic, never silent. Mirrors
                // the ARM's refusal surfacing (`recent`), same stale-click tolerance as
                // `ConditionalArms::disarm` itself. NOT journaled: no state changed.
                self.say_conditional(NoteCoreConditional::UnknownArm { arm: arm_id });
            }
        }
        Vec::new()
    }

    /// Recompute `RARE_TICK_CONDITIONALS`: the profile's `guards.conditionals_on_ticks`, or a
    /// core-held reduce-only stop still rests. Called wherever an arm leaves `cond_engine` (a raise
    /// is done inline at the arm); command cadence, a walk of the few armed rows.
    pub(crate) fn refresh_tick_conditionals(&mut self) {
        let on = self.hot.config.conditionals_on_ticks
            || self.cold.emulated.cond_engine.values().any(|a| a.reduce_only);
        set_rare_flag(&mut self.rare, RARE_TICK_CONDITIONALS, on);
    }

    /// **A reduce-only STOP on a venue with NO native reduce-only stop is held by the core
    /// instead of refused** (the owner rule of 2026-10-26: a stop-loss on every venue) — the operator's
    /// `--type stop --reduce-only` AND a mounted strategy's `LiveBrokerState::submit_stop_reduce`, which lower
    /// through the same arm and differ only in the route. Called by
    /// [`Self::lower_submit`] BEFORE it mints an order client id. `true` = the submit was taken here (armed, or its
    /// explicit id refused in words because an unanswered registry order carries it): nothing is minted and nothing
    /// reaches a venue. `false` = not this verb, or the arm was refused (its own note says why), and `lower_submit`
    /// goes on to its unchanged mint and capability refusal, so the operator still gets the terminal `OrderRejected`.
    ///
    /// Eligible: a `stop`, `reduce_only`, with a trigger price and quantity, no contingency links, and
    /// the ROUTED engine's capability row refuses exactly this order: the kind (`PreflightDeny::Trigger`,
    /// no `stop` in `supported_order_kinds`) or the kind AS a reduce-only one (`PreflightDeny::ReduceOnly`,
    /// `stop` is an entry kind but not in `reduce_only_kinds`: IG, decision 0199's amendment of 2026-10-27).
    /// So it is the capability map that decides, per venue: a venue whose row takes a reduce-only `stop`
    /// never gets here (it takes its native stop), and a venue that gains one retires this path with no
    /// other edit. A BRACKET's stop-loss never comes here (`lower_bracket` preflights its legs and refuses
    /// the whole bracket), so a bracket on such a venue stays refused whole.
    /// A stop that is NOT reduce-only (a breakout ENTRY) stays refused.
    ///
    /// **The same holds for the other four trigger kinds, reduce-only** (wave 3, decision 0199's shape): a
    /// `stop_limit`, a `take_profit` (if-touched, with or without its limit), a `trailing` stop and a
    /// `trailing_limit` (the trail in `OrderRequest::trail`, an activation level in `trigger_price`, the
    /// offset in `OrderRequest::limit_offset`) whose terms `vike_model::order_terms_refusal` admits. The fire
    /// of a stop-limit, a limit-if-touched and a trailing-limit is a reduce-only LIMIT, so such an arm is
    /// held only where the row takes that limit as reduce-only (IG's does not: it stays refused, at accept,
    /// decision 0219's shape). Entries of every kind keep their refusal.
    ///
    /// **And for the attributes wave's three forms, reduce-only** (decision 0267, owner's question 3): a
    /// `trailing_take_profit` (the if-touched mirror of a trailing stop; with a `limit_offset` its fire is a
    /// limit off its trigger), a trailing kind with a PERCENT trail (`OrderRequest::trail_percent`), and a
    /// `stop` or `stop_limit` with an ADJUSTMENT (`OrderRequest::adjust`), each held exactly where the row
    /// refuses its kind, its percent (the row's `percent_trail_kinds`) or `adjust`, and judged by
    /// `vike_model::stop_adjust_refusal` beside the terms rule. An adjustment whose target is a stop-limit fires a
    /// limit, so it is held only where the row takes a reduce-only limit. ⚠ `arm_conditional_as` arms
    /// nothing its journal record cannot restate whole, so a form `vike_model::ConditionalKindTerms` does not
    /// carry keeps the row's refusal instead of coming back from a restart as another order.
    ///
    /// **A MOUNTED strategy's reduce-only stop is armed the same way** (`EngineRoute::Mount`): the arm
    /// records the mount (`OrderEmulationArmRoute::mount`), so the fire's market is that strategy's own order (its fills,
    /// its `on_order_event`), and the arm is journaled under the mount's `StrategySubmit` exactly as a
    /// strategy's `ArmConditional` is, so a restart gives it back to the same mount
    /// (`vike_journal::fold::fold_order_client_id_origins`). The strategy is told nothing at the arm (there is no order client id to hang an
    /// event on): the note names the mount, and a refusal reaches it as the `OrderRejected` the unchanged
    /// mint and capability refusal produce.
    ///
    /// The decision reads nothing but the request and the capability table, never a setting: this is
    /// on the write-ahead replay path (the operator's `Command` is re-applied through here), and a branch on
    /// a config value the replay core does not carry would arm live and refuse in replay.
    ///
    /// The terms are the existing arm's (`arm_conditional_as`): journaled `OrderEmulationArmed`, the
    /// engine and the flag in [`OrderEmulationArmRoute`]; the fire is `submit_fired`'s, capped to the position.
    ///
    /// `#[inline]`: an order that is not a reduce-only trigger kind (the kinds `arm_reduce_only_stop` holds) asks two
    /// tests here and calls nothing.
    #[inline]
    pub(super) fn arm_core_held_stop(
        &mut self,
        req: &OrderRequest,
        now: i64,
        route: EngineRoute,
    ) -> bool {
        req.reduce_only && req.order_type.is_trigger() && self.arm_reduce_only_stop(req, now, route)
    }

    /// [`Self::arm_core_held_stop`] of a reduce-only order.
    #[inline(never)]
    fn arm_reduce_only_stop(&mut self, req: &OrderRequest, now: i64, route: EngineRoute) -> bool {
        use vike_model::{OrderKind, OrderType};
        let kind = match req.order_type {
            OrderType::Stop => OrderKind::Stop,
            OrderType::StopLimit => OrderKind::StopLimit,
            OrderType::TakeProfit => OrderKind::TakeProfit,
            OrderType::Trailing => OrderKind::Trailing,
            OrderType::TrailingLimit => OrderKind::TrailingLimit,
            OrderType::TrailingTakeProfit => OrderKind::TrailingTakeProfit,
            _ => return false,
        };
        // A stop is judged as it always was; the others by the one terms rule the door and the drain apply,
        // and a stop's adjustment by its own (`stop_adjust_refusal`: `None` when it has none).
        let terms_ok = if req.order_type == OrderType::Stop && req.trail_percent.is_none() {
            req.trigger_price.is_some_and(|t| t.is_finite() && t > 0.0)
        } else {
            vike_model::order_terms_refusal(
                &req.order_type,
                req.price,
                req.trigger_price,
                req.trail,
                req.limit_offset,
                req.peg.as_ref(),
                req.trail_percent,
            )
            .is_none()
        } && vike_model::stop_adjust_refusal(
            &req.order_type,
            req.side,
            req.trigger_price,
            req.adjust.as_ref(),
        )
        .is_none();
        if !terms_ok
            || !(req.qty.is_finite() && req.qty > 0.0)
            || req.parent_order_id.is_some()
            || !req.linked_order_ids.is_empty()
            || !req.combo_legs.is_empty()
        {
            return false;
        }
        let routed = self.route_of_venue(route, req.venue);
        // A STOPPED account (decision 0169) is refused `ACCOUNT_NOT_RUNNING` by the submit tail, whatever
        // the order is: do not arm onto it, let the caller's refusal say so.
        if self.is_retired(routed.unwrap_or(0)) {
            return false;
        }
        // The row refuses this reduce-only stop in one of TWO ways, and the core holds it in both: the row
        // has no `stop` at all (`Trigger`: polymarket), or it takes a stop as an ENTRY order but its adapter
        // places no reduce-only one (`ReduceOnly`: IG, whose close endpoint rests nothing,
        // `VenueCapabilities::reduce_only_kinds`). The fire below is a reduce-only MARKET, which every row lists
        // (`vike-venues`' `reduce_only_kinds_are_a_subset_of_the_kinds_and_keep_the_market_close`), so the
        // venue is never asked for what it refuses; a kind whose fire is a reduce-only LIMIT is asked about
        // that limit first. The engine's stated tier is passed as `lower_submit` passes it, so the two
        // judgements stay one: `ReduceOnly` is the tier-sensitive axis, and a `paper` engine is not refused
        // it (its stop reaches the simulator, which holds it: decision 0201), so it is not held by the core here.
        // The attributes wave's three forms are held the same way where the row refuses them: a trailing
        // take-profit's kind (`Trigger`), a percent trail (`Trigger`: the row's `percent_trail_kinds`, which
        // judge the reduce-only axis too) and a stop's adjustment (`Attribute`, the word `adjust`).
        let tier = self.engine(routed.unwrap_or(0)).stated_tier();
        let capabilities = self.capabilities_venue(routed, req.venue);
        let deny = capabilities.preflight(req, tier);
        if !matches!(
            deny,
            Err(vike_venues::PreflightDeny::Trigger { .. }
                | vike_venues::PreflightDeny::ReduceOnly { .. }
                | vike_venues::PreflightDeny::Attribute {
                    attribute: vike_venues::OrderAttribute::Adjust,
                    ..
                })
        ) {
            return false;
        }
        let limit = match req.order_type {
            OrderType::StopLimit | OrderType::TakeProfit => req.price,
            _ => None,
        };
        // Whose fire is a reduce-only LIMIT: a stated limit, a trailing-limit, a trailing take-profit with an
        // offset (IB `TRAIL LIT`), and a stop that an adjustment turns into a stop-limit.
        let fires_a_limit = limit.is_some()
            || req.order_type == OrderType::TrailingLimit
            || (req.order_type == OrderType::TrailingTakeProfit && req.limit_offset.is_some())
            || req
                .adjust
                .is_some_and(|a| matches!(a.to, vike_model::OrderStopAdjustTo::StopLimit { .. }));
        if fires_a_limit {
            let release = OrderRequest {
                order_type: OrderType::Limit,
                reduce_only: true,
                ..Default::default()
            };
            if capabilities.preflight(&release, tier).is_err() {
                return false;
            }
        }
        // The arm's order: a trailing kind's trail, activation (`trigger_price`) and offset, or the
        // trigger and limit of the others.
        let mut order = vike_model::OrderResting::new(kind, req.side, req.qty);
        if req.order_type.is_trailing() {
            order.trail = req.trail;
            order.trail_percent = req.trail_percent;
            order.activation = req.trigger_price;
            order.limit_offset = req.limit_offset;
        } else {
            order.price = req.trigger_price;
            order.limit = limit;
            order.adjust = req.adjust.map(Box::new);
        }
        let mut c = crate::emulator::OrderEmulationArm { order, trigger_by: req.trigger_by }
            .intent(req.venue, req.symbol);
        // …on the account the order named (a strategy's leg on another account, decision 0293), where it fires.
        c.account = req.account;
        // The operator's explicit id stays beside the arm id (option Б of decision 0207's amendment of 2026-11-26):
        // `lower_submit` asked it before this arm, so it is free, and from here a repeat of it is refused and
        // `cancel <it>` disarms the stop.
        let named_key = Some(req.order_client_id).filter(|id| !id.is_empty());
        let named = named_key.map(|id| self.name_of_key(id));
        // An UNANSWERED registry order passed `lower_submit`'s check as a submit's in-flight retry, but a stop the
        // core holds is never the retry of a registry order: armed, the id would name two orders. Refused in words.
        if let Some(key) = named_key
            && self.engine(routed.unwrap_or(0)).registry.holds(&key)
        {
            self.refuse_order_id_in_use(routed.unwrap_or(0), key);
            return true;
        }
        let Some((arm, arm_id)) = self.arm_conditional_as(c, true, named_key, now, route) else {
            return false;
        };
        let engine_index = self.cold.emulated.cond_engine.get(arm).map_or(0, |a| a.engine);
        let position = self.engine(engine_index).gate_position_size_of_key(req.symbol);
        // A stop armed over a position it reduces is COVERED: when that position later goes away the
        // sweep clears the stop (`core_held.rs`). One armed on a flat book waits for its position.
        if !vike_fills::fill_resolution::closed_or_turned(req.side, position)
            && let Some(a) = self.cold.emulated.route_mut(arm)
        {
            a.covered = true;
        }
        // Who asked: a mounted strategy cannot cancel the arm by id (it has no order client id to name), so say so and
        // what clears it instead.
        let mount = match route {
            EngineRoute::Mount(i) => Some(self.hot.mount_ids.get_name(i).unwrap_or("?")),
            EngineRoute::Payload | EngineRoute::Engine(_) => None,
        };
        // The words name the level the arm fires at: its trigger on the grid (`arm_conditional_as`).
        let tick = self.engine(engine_index).gate.limits.grid_for(req.symbol).tick_size;
        let trigger = req
            .trigger_price
            .map_or(0.0, |t| vike_risk::trigger_on_grid(&req.order_type, req.side, t, tick));
        let (when, sends) = core_held_terms(req, trigger, limit);
        // what the row lacks: the kind, or the kind with its percent or its adjustment
        let kind = req.order_type.clone();
        let what = match (req.adjust.is_some(), req.trail_percent.is_some()) {
            (true, _) => NoteCoreHeldStopTerm::LacksAdjustable { kind },
            (_, true) => NoteCoreHeldStopTerm::LacksPercent { kind },
            _ => NoteCoreHeldStopTerm::LacksKind { kind },
        };
        let cancel = match (named, mount) {
            (None, None) => NoteCoreHeldStopTerm::CancelById,
            (Some(named), None) => NoteCoreHeldStopTerm::CancelByIdOrNamed { named },
            (None, Some(mount)) => NoteCoreHeldStopTerm::CancelByIdMount { mount },
            (Some(named), Some(mount)) => {
                NoteCoreHeldStopTerm::CancelByIdOrNamedMount { named, mount }
            }
        };
        let (side, qty, venue, symbol) =
            (vike_model::side_word(req.side), req.qty, req.venue, req.symbol);
        let note = NoteCoreHeldStopArm::Armed {
            arm: arm_id.clone(),
            order: Box::new(NoteCoreHeldStopTerm::Order { side, qty, venue, symbol }),
            when: Box::new(when),
            position,
            venue,
            what: Box::new(what),
            sends: Box::new(sends),
            cancel: Box::new(cancel),
        };
        tracing::warn!(target: "vike_core::core", arm_id = %arm_id, venue = %req.venue, symbol = %req.symbol, "{note}");
        self.say_held_stop_arm(note);
        true
    }

    /// An operator's `Cancel` of a core-held stop: disarm the arm `arm` that `order_location` found by its arm id (the
    /// id the arm note named) or by the explicit id the operator armed it under (`OrderEmulationBook::arm_named_by`, a
    /// re-armed stop's too), exactly as a held bracket exit is cancelled by [`Self::cancel_held`], with no venue call.
    /// Only a core-held (`reduce_only`) row is found so: a strategy's arm has its own verb (`DisarmConditional`).
    pub(crate) fn cancel_armed(&mut self, arm: OrderIdKey, now: i64) {
        self.disarm_conditional(arm, now);
    }

    /// The key of the CORE-HELD arm (a `reduce_only` row of `cond_engine`) the key `key` names, by the arm's own id or by
    /// the operator's id it was armed under (`OrderEmulationBook::arm_named_by`). The caller asks it only while an arm
    /// rests.
    pub(crate) fn core_held_arm_named(&self, key: OrderIdKey) -> Option<OrderIdKey> {
        let arm = self.cold.emulated.arm_named_by(key).unwrap_or(key);
        self.cold.emulated.cond_engine.get(arm).is_some_and(|a| a.reduce_only).then_some(arm)
    }
}

/// What the white-box tests read where they read the arm maps by text: each id parsed or rendered under the core's table.
#[cfg(test)]
impl<C: ExecutionClient> CoreThread<C> {
    /// The ids of the armed conditionals (`OrderEmulationBook::cond_engine`'s rows), rendered, in the rows' order.
    pub(crate) fn armed_ids(&self) -> Vec<String> {
        self.cold
            .emulated
            .cond_engine
            .keys()
            .map(|k| self.name_of_key(k).as_str().to_string())
            .collect()
    }

    /// The route row of the arm whose id is `arm_id`.
    pub(crate) fn arm_route(&self, arm_id: &str) -> Option<&OrderEmulationArmRoute> {
        self.cold.emulated.cond_engine.get(self.key_of_name(arm_id))
    }

    /// The id of the live arm the operator armed under `order_client_id`, rendered.
    pub(crate) fn arm_id_named_by(&self, order_client_id: &str) -> Option<String> {
        let arm = self.cold.emulated.arm_named_by(self.key_of_name(order_client_id))?;
        Some(self.name_of_key(arm).as_str().to_string())
    }

    /// Whether `order_client_id` is spent (`OrderEmulationBook::spent_order_client_ids`).
    pub(crate) fn spent_named(&self, order_client_id: &str) -> bool {
        self.cold.emulated.spent_order_client_ids.contains_key(self.key_of_name(order_client_id))
    }

    /// Whether any live arm is tied to an operator's id.
    pub(crate) fn arms_tied(&self) -> bool {
        self.cold.emulated.cond_engine.values().any(|r| r.named.is_some())
    }

    /// The hold of the restored stop whose arm id is `arm_id` (`CoreCold::stop_holds`).
    pub(crate) fn stop_hold(&self, arm_id: &str) -> Option<OrderEmulationStopWait> {
        self.cold.stop_holds.get(self.key_of_name(arm_id)).cloned()
    }
}
