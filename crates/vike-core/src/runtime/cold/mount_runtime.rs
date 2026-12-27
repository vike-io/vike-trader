//! COLD: once per mount command or parcel of mounts, never per bar, order or fill.
//! Runtime strategy mount / unmount (`Command::MountStrategy` / `UnmountStrategy`) and the mount-gate recompute.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// RUNTIME strategy MOUNT: the [`Command::MountStrategy`] arm's body. Adds
    /// one mount to the live slot vector WITHOUT a restart, resolving the spec through the
    /// composition root's injected [`CoreConfig::strategy_factory`].
    ///
    /// Nothing on the per-event fold changes: the fold keeps reading the same `RARE_MOUNT_*` bits,
    /// which [`Self::recompute_mount_gates`] re-derives HERE, off the event path.
    ///
    /// Every failure is a REFUSAL note in recent-events, never a panic — the runtime twin of
    /// [`assemble_core`]'s duplicate-id PANIC, which deliberately stays: at spawn a duplicate is a
    /// configuration fault caught before a single order exists, while a live core must keep
    /// trading through a bad mount request.
    ///
    /// Cold and out of line: its one caller is `dispatch`'s `Command::MountStrategy` arm, and inlined there its
    /// restore bind would grow `dispatch`, the fold's hottest function (the precedent: `account_change.rs`'s
    /// `add_engine_hot`).
    ///
    /// How often: once per `Command::MountStrategy` (an operator's verb, or the topology sidecar's replay at a
    /// start); never per bar.
    #[cold]
    #[inline(never)]
    pub(crate) fn mount_strategy_runtime(&mut self, spec: vike_execution::MountSpec) {
        let mid = vike_model::mount_id_with(
            spec.controller_id.as_deref(),
            spec.venue.word(),
            &spec.symbol,
            spec.interval.word().as_str(),
        );
        // (1) Duplicate check over LIVE slots only: a tombstoned (unmounted) slot keeps its id as
        // the label of its residual attribution ledger, but is no longer an identity holder — a
        // re-mount of the same id is legitimate and lands on a FRESH slot.
        if self.hot.mount_ids.live_slot_of(&mid, &self.hot.mounts).is_some() {
            self.say_mount(NoteCoreMount::RefusedDuplicate { mount: MountId::new(&mid) });
            return;
        }
        // (2) The venue — AND THE ACCOUNT — must name an engine this core already runs: a mount
        // cannot conjure one, and orders from an engine-less venue would fall through
        // `engine_index_for_route_key`'s primary fallback and be booked against the wrong venue's
        // account.
        //
        // ⚠ THE SAME FUNCTION `resolve_mount_engines` calls at spawn, so the RULE and the WORDING
        // cannot differ by door (hand-written twins had drifted: the spawn door fell through to
        // engine zero on a VENUE miss, this one refused it). The SHAPE is the same too: a live
        // daemon stays up through a bad mount, a note and no slot (spawn: a tombstoned slot, an
        // `error!` and the same note).
        let mounted = mounted_route_keys(&self.hot.engine, &self.hot.extra_engines);
        let engine_index =
            match mount_engine_resolution(&mounted, spec.venue.word(), spec.account.as_ref()) {
                Ok(i) => i,
                Err(reason) => {
                    self.say_mount(NoteCoreMount::Refused { mount: mid, reason });
                    return;
                }
            };
        // (2b) A symbol that engine would deny every order of is refused here, before the factory makes the strategy.
        if let Some(reason) = self.mount_symbol_refusal(engine_index, &spec.symbol) {
            self.say_mount(NoteCoreMount::Refused { mount: mid, reason });
            return;
        }
        // (3) Resolve through the injected factory: composition-root/user code (a strategy file's
        // resolve, a Rhai compile), guarded like every other strategy-code call site in this file.
        let Some(factory) = self.hot.config.strategy_factory.as_mut() else {
            self.say_mount(NoteCoreMount::Refused {
                mount: mid,
                reason: RefusalCoreMount::NoFactory,
            });
            return;
        };
        let (strategy, strategy_file) = match catch_unwind(AssertUnwindSafe(|| factory(&spec))) {
            Ok(Ok(s)) => s,
            Ok(Err(why)) => {
                let reason = RefusalCoreMount::Factory { why };
                self.say_mount(NoteCoreMount::Refused { mount: mid, reason });
                return;
            }
            Err(payload) => {
                let reason = RefusalCoreMount::FactoryPanicked {
                    panic: payload_text(&*payload).to_string(),
                };
                self.say_mount(NoteCoreMount::Refused { mount: mid, reason });
                return;
            }
        };
        let mount = Mount {
            // The code the composition root stamped on the spec (decision 0270); `None` mints `0000`.
            order_client_id_code: spec.order_client_id_code,
            account: spec.account,
            venue: spec.venue,
            symbol: spec.symbol.clone(),
            interval: spec.interval.to_string(),
            strategy: strategy.into(),
            symbols: Vec::new(),
            underlying_symbol: None,
            controller_id: spec.controller_id.clone(),
        };
        if !self.install_mount(&mid, engine_index, mount) {
            return;
        }
        // (6c) The strategy FILE it opened on: journaled once, now, and kept for its `Snapshot` rows; and its `fill`
        // word, which a paper engine fills its bar orders by (`CoreConfig::mount_fills_at_close`), exactly as a boot
        // mount's. A spec no file names drops whatever an earlier mount of this id ran.
        let index = self.hot.mounts.len() - 1;
        let number = self.hot.mount_ids.slot(index);
        let fill_at_close = strategy_file.as_ref().is_some_and(|f| f.fill_at_close);
        match strategy_file {
            Some(f) => self.hot.config.mount_strategy_files.insert(number, f.file),
            None => self.hot.config.mount_strategy_files.remove(&number),
        };
        if fill_at_close {
            self.hot.config.mount_fills_at_close.insert(number);
        } else {
            self.hot.config.mount_fills_at_close.remove(&number);
        }
        // the word just moved, after the install resolved the slots' (`closes_on_paper` reads them by slot)
        self.rebuild_mount_numbers();
        self.journal_strategy_file(index);
        // (7) Record the mount in the TOPOLOGY sidecar: daemon-level STATE, deliberately NOT a
        // journal write (the `journaled` match in `dispatch` excludes this command; why, and the
        // startup replay through this very command path: `crate::mount_topology`'s module doc).
        // SUCCESS-ONLY and best-effort: a refusal above records nothing, and a write failure warns
        // without unwinding the mount that already landed.
        if let Some(dir) = self.hot.config.state_dir.as_ref()
            && let Err(e) = crate::mount_topology::upsert(
                dir,
                crate::mount_topology::MountRecord::stamped(
                    spec.clone(),
                    self.hot.config.clock.now_ms(),
                ),
            )
        {
            tracing::warn!(
                target: "vike_core::mount_topology",
                mount_id = %mid,
                error = %e,
                "failed to record runtime mount in the topology sidecar (best-effort) — the \
                 mount is live but will NOT resurrect on restart"
            );
        }
        self.say_mount(NoteCoreMount::Mounted {
            mount: MountId::new(&mid),
            venue: spec.venue,
            symbol: vike_marketdata::Symbol::new(&spec.symbol),
            interval: spec.interval.to_string(),
        });
    }

    /// **Mount the strategies the boot DEACTIVATED** ([`vike_execution::AccountChange::AddMounts`]): their strategy
    /// file was still building ([`CoreConfig::mounts_awaiting_strategy`]), and its strategy has arrived. (A mount on an
    /// account that did not start is not deactivated: it is mounted at the boot on the account's placeholder,
    /// `spawn.rs`'s `not_running_placeholder`, decision 0305's ruling 3, and one that arrives here binds to it the same
    /// way, `mount_engine_resolution`.) Each goes through the runtime mount's own checks and steps (the duplicate id, the engine
    /// its account names, its symbol, its inputs, its legs, its state), and none is written to the topology sidecar: it is the
    /// profile's mount, which the next boot builds again. Its strategy FILE is the one the boot named for its id
    /// ([`CoreConfig::mount_strategy_files`]), journaled now as a boot mount's is at assembly. A refusal is a note, as
    /// a runtime mount's is.
    ///
    /// A mount of an id the assembly PARKED takes only its strategy from the parcel: the parked mount's own fields
    /// (its account among them) are the ones the boot built. One whose account is listed NOT RUNNING with no
    /// placeholder waits for that account (`CoreCold::awaiting_account`) and mounts when its engine joins, never
    /// refused for it. The parcel's strategy carries its mint gate inside it (`StrategyMounted`): the gate is born with
    /// the strategy's proxy, never with the parked placeholder.
    ///
    /// How often: once per `AccountChange::AddMounts` parcel (a strategy file that finished building) and once
    /// per late-joined account whose mounts waited for it; never per bar.
    pub(crate) fn add_mounts_hot(&mut self, parcel: Box<dyn std::any::Any + Send>) {
        let Ok(mounts) = parcel.downcast::<Vec<Mount>>() else {
            self.say_mount(NoteCoreMount::RefusedParcel);
            return;
        };
        for mount in *mounts {
            let mid = vike_model::mount_id_with(
                mount.controller_id.as_deref(),
                mount.venue.word(),
                &mount.symbol,
                &mount.interval,
            );
            let number = MountId::new(&mid);
            let mount = match self.cold.awaiting_strategy.iter().position(|(id, _)| *id == number) {
                Some(at) => {
                    Mount { strategy: mount.strategy, ..self.cold.awaiting_strategy.remove(at).1 }
                }
                None => mount,
            };
            if self.hot.mount_ids.live_slot(number, &self.hot.mounts).is_some() {
                self.say_mount(NoteCoreMount::RefusedDuplicate { mount: MountId::new(&mid) });
                continue;
            }
            let mounted = mounted_route_keys(&self.hot.engine, &self.hot.extra_engines);
            let engine_index =
                match mount_engine_resolution(&mounted, mount.venue.word(), mount.account.as_ref())
                {
                    Ok(i) => i,
                    Err(reason) => {
                        let key = mount_account(mount.venue, mount.account);
                        if self
                            .hot
                            .config
                            .not_running
                            .iter()
                            .any(|nr| nr.account_key() == Some(key))
                        {
                            let note = NoteCoreMount::WaitsForAccount { mount: mid, account: key };
                            self.say_mount(note);
                            self.cold.awaiting_account.push(mount);
                        } else {
                            self.say_mount(NoteCoreMount::Refused { mount: mid, reason });
                        }
                        continue;
                    }
                };
            if let Some(reason) = self.mount_symbol_refusal(engine_index, &mount.symbol) {
                self.say_mount(NoteCoreMount::Refused { mount: mid, reason });
                continue;
            }
            let (venue, interval) = (mount.venue, mount.interval.clone());
            let symbol = vike_marketdata::Symbol::new(&mount.symbol);
            if self.install_mount(&mid, engine_index, mount) {
                self.journal_strategy_file(self.hot.mounts.len() - 1);
                let note = NoteCoreMount::MountedDeactivated {
                    mount: MountId::new(&mid),
                    venue,
                    symbol,
                    interval,
                };
                self.say_mount(note);
            }
        }
    }

    /// **A mount on a symbol its engine would deny every order of** (decision 0173): the refusal
    /// `vike_execution::Engine::symbol_denial` gives an order, asked once of the mount's own `symbol` on the engine
    /// `engine_index` the mount resolved, so a strategy whose orders would all be denied `symbol-not-admitted` is
    /// refused in words before it is made or started, never mounted to have each order refused. `None` where that law
    /// passes: an engine that does not fail closed (`RiskLimits::deny_unadmitted_symbols` off: a paper book, a
    /// placeholder of an account that did not start) and a symbol the engine trades (its own, or one admitted).
    ///
    /// Not asked at the boot door (`assemble.rs`'s `resolve_mount_engines`): it runs before the journal puts back the
    /// symbols an earlier run admitted (`apply_restored_engines`), and a boot engine is started on its mount's symbol.
    ///
    /// How often: once per mount added at run time ([`Self::mount_strategy_runtime`], [`Self::add_mounts_hot`]);
    /// never on the fold.
    #[cold]
    #[inline(never)]
    fn mount_symbol_refusal(&self, engine_index: usize, symbol: &str) -> Option<RefusalCoreMount> {
        let engine = self.engine(engine_index);
        let symbol = vike_marketdata::Symbol::new(symbol);
        engine.symbol_denial(symbol)?;
        Some(RefusalCoreMount::SymbolNotAdmitted { symbol, account: engine.route_key })
    }

    /// Steps (3b) to (6b) of a runtime mount, over a `mount` whose strategy exists and whose engine `engine_index`
    /// is resolved: [`Self::mount_strategy_runtime`]'s and [`Self::add_mounts_hot`]'s one body. `false` when it
    /// was refused (a note says why) and nothing was installed.
    ///
    /// How often: once per mount installed at run time ([`Self::mount_strategy_runtime`],
    /// [`Self::add_mounts_hot`]).
    fn install_mount(&mut self, mid: &str, engine_index: usize, mut mount: Mount) -> bool {
        // (3b) Its LEGS: what the strategy trades beside its own symbol, declared by the rule a profile
        // mount declares through (`MountLeg::declare_strategy_legs`), so an order naming one is routed
        // there rather than refused as undeclared. Only a leg this mount's engine TRADES is declared: one
        // it does not (a paper core built without a book for it, a live engine that never admitted it)
        // would be booked on another symbol's single-symbol book, so it stays undeclared, its orders
        // refused by name, and the note says so. A declaration that panics declares nothing, as the
        // daemon's resolve treats one. A leg the control door writes another way refuses the mount by
        // name, as it stops the daemon's resolve (the strategy's orders would miss the leg's book).
        let mut legs: Vec<MountLeg> = Vec::new();
        match catch_unwind(AssertUnwindSafe(|| mount.strategy.symbols())) {
            Ok(symbols) => {
                if let Err(reason) =
                    MountLeg::declare_strategy_legs(&mut legs, mount.venue, &mount.symbol, symbols)
                {
                    self.say_mount(NoteCoreMount::Refused { mount: mid.to_string(), reason });
                    return false;
                }
            }
            Err(payload) => self.say_mount(NoteCoreMount::LegsPanicked {
                mount: MountId::new(mid),
                panic: payload_text(&*payload).to_string(),
            }),
        }
        // A leg named by its account books on THAT account's engine (decision 0293), judged by the rule a
        // boot mount's legs are; every other leg on this mount's engine.
        let mounted = mounted_route_keys(&self.hot.engine, &self.hot.extra_engines);
        let own =
            (mount.venue.word(), mount.symbol.as_str(), mount.interval.as_str(), engine_index);
        let leg_engines = match mount_legs_resolution(&mounted, own, &legs) {
            Ok(engines) => engines,
            Err(reason) => {
                self.say_mount(NoteCoreMount::Refused { mount: mid.to_string(), reason });
                return false;
            }
        };
        let (mut traded, mut untraded) = (Vec::new(), Vec::new());
        let mut leg_books: Vec<usize> = Vec::new();
        for (leg, engine) in legs.into_iter().zip(leg_engines) {
            let book = engine.unwrap_or(engine_index);
            if self.engine(book).accepts_symbol_key(leg.symbol_key) {
                traded.push(leg);
                leg_books.push(book);
            } else {
                untraded.push(leg);
            }
        }
        let legs = traded;
        if !untraded.is_empty() {
            self.say_mount(NoteCoreMount::LegsUntraded {
                mount: MountId::new(mid),
                legs: vike_errors::List::texts(untraded.iter().map(|leg| leg.symbol.as_str())),
                venue: mount.venue,
            });
        }
        mount.symbols = legs.clone();
        // (3b') Another id's PARKED share on what it would trade (decision 0113's verdict 5) refuses it by that id's
        // name: the share is the stopped strategy's until it is closed or a mount of that id takes it back.
        let own = (vike_model::InstrumentKey::new(mount.venue, &mount.symbol), engine_index);
        let leg_keys: Vec<(vike_model::InstrumentKey, usize)> = (legs.iter().zip(&leg_books))
            .map(|(l, &book)| {
                (
                    vike_model::InstrumentKey {
                        venue: l.venue.unwrap_or(mount.venue),
                        symbol: l.symbol_key,
                    },
                    book,
                )
            })
            .collect();
        if let Some((parked, symbol)) = self.share_parked_on(MountId::new(mid), own, &leg_keys) {
            let reason = RefusalCoreMount::ShareParked { parked, symbol };
            self.say_mount(NoteCoreMount::Refused { mount: mid.to_string(), reason });
            return false;
        }
        // (3c) Its INPUTS, read through the host's opener (decision 0271), the spawn door's rule
        // (`open_mount_inputs`): one it cannot read refuses the mount by name. After the legs, whose own perp
        // metrics the short form `perp_metrics` reads too.
        let opener = self.hot.config.input_opener.as_mut();
        let opened = self.cold.inputs.with(&mut self.rare, |book| {
            open_mount_inputs(
                opener,
                &*mount.strategy,
                (mount.venue.word(), &mount.symbol, &mount.interval),
                &mount.symbols,
                &mut book.keys,
            )
        });
        // an input bar can close with a live bar from now on: live bars assemble moments (`moment.rs`), and a moment's
        // intake files them (`moment_intake_work`)
        if !self.cold.inputs.keys.is_empty() {
            self.rare |= RARE_ASSEMBLE_MOMENTS | RARE_INTAKE_WORK;
        }
        let inputs = match opened {
            Ok(inputs) => inputs,
            Err(reason) => {
                self.say_mount(NoteCoreMount::Refused { mount: mid.to_string(), reason });
                return false;
            }
        };
        // (4) Durable-state load — the same sidecar read + panic guard `assemble_core` applies at
        // spawn, so a strategy unmounted earlier (or in a prior session) resumes its state.
        if let Some(dir) = self.hot.config.state_dir.as_ref()
            && let Some(v) = vike_journal::strategy_state::read_state(dir, mid)
        {
            match catch_unwind(AssertUnwindSafe(|| mount.strategy.load_state(&v))) {
                Ok(Ok(())) => {}
                Ok(Err(refusal)) => vike_journal::strategy_state::warn_state_refused(mid, &refusal),
                Err(payload) => tracing::warn!(
                    target: "vike_core::strategy_state",
                    mount_id = %mid,
                    reason = %payload_text(&*payload),
                    "strategy load_state panicked — starting fresh"
                ),
            }
        }
        // (5) Arm applied-fill capture the way spawn would have: the primary engine collects
        // whenever ANY mount exists (`prepare_engines`'s rule), an extra engine when a mount
        // trades its venue (`assemble_core`'s rule), or books a leg the strategy names by its account
        // on another venue (decision 0293, `leg_books`). NEVER disarmed on unmount — a sibling mount
        // may depend on it, and an in-flight order's fill must still be capturable.
        self.hot.engine.collect_applied_fills = true;
        for (i, (_, e)) in self.hot.extra_engines.iter_mut().enumerate() {
            if e.venue == mount.venue || leg_books.contains(&(i + 1)) {
                e.collect_applied_fills = true;
            }
        }
        // (6) Grow EVERY parallel per-mount vector together (same indices — `assemble_core`'s
        // layout law). APPEND-ONLY: an existing slot's index is an attribution key (`OrderFacts::mount`,
        // the id index's slot), so nothing may ever shift.
        let state =
            if self.hot.config.readiness_gate { MountState::Pending } else { MountState::Ready };
        // its id interned here, at its door: every table below keys it by its number
        let number = self.hot.mount_ids.push(mid);
        self.hot.mount_states.push(state);
        // …its own keyed budget, else the node-wide default: a runtime mount must not slip under
        // the ceiling a boot mount is held to (decision 0249).
        let budget = self
            .hot
            .config
            .mount_budgets
            .get(&number)
            .copied()
            .or(self.hot.config.mount_budget_default);
        self.cold.mount_budget.with(&mut self.rare, |b| b.0.push(budget));
        self.cold.mount_vs.push(vike_model::InstrumentKey::new(mount.venue, &mount.symbol));
        // The label its stream already reported, if any (decision 0140): a mount that arrives after
        // the feed labelled the stream must not read "no label".
        let delay = self.delay_of(vike_model::InstrumentKey::new(mount.venue, &mount.symbol));
        self.cold.mount_delays.push(delay);
        self.cold.inputs.with(&mut self.rare, |book| book.slots.push(inputs));
        // Its closed-trade ledger, once its own ledger is restored below (6b).
        self.hot.mount_closed.push(None);
        self.cold.mount_closed_clock.push(None);
        self.cold.mount_archive.push(Default::default());
        // …and the ENGINE this mount trades on, which the caller's step (2) resolved through the SAME
        // function the spawn door uses (`mount_engine_resolution`), so a runtime mount and a spawn
        // mount cannot disagree about which book they are on.
        self.hot.mount_engine.push(engine_index);
        self.hot.mount_latched.push(false);
        self.cold.mount_loss_base.push(0.0);
        let policy = self.mount_policy_of(number);
        self.hot.mount_policy.push(policy);
        // not started: its first moment starts it at that moment's open (`start_moment_hearers`), its inputs (if any)
        // filed by the same intake work
        self.cold.mounts_unstarted = true;
        self.rare |= RARE_INTAKE_WORK;
        self.hot.mount_attribution.push(MountAttribution::default());
        self.hot.mount_symbols.push(legs);
        // its strategy code, once
        self.hot.mount_order_client_id_codes.push(super::submit_facts::strategy_code_of(&mount));
        // its id counter (decision 0313): above every id an earlier slot of the same mount id handed out (a remount,
        // whose strategy may restore a state naming them), and below raised to the file's floor for it at the bind
        let mut ids = vike_model::OrderStrategyIds::default();
        for (slot, &id) in self.hot.mount_ids.slots().iter().enumerate() {
            if id == number
                && let Some(last) = self.hot.mount_order_ids.get(slot).and_then(|c| c.last())
            {
                ids.resume_above(last);
            }
        }
        self.hot
            .mount_order_ids
            .resize(self.hot.mounts.len(), vike_model::OrderStrategyIds::default());
        self.hot.mount_order_ids.push(ids);
        self.hot.mounts.push(Some(Box::new(mount)));
        // …and the stop and the latch it kept while it was not live (`mount_policy.rs`'s `ParkedMount`): a profile
        // mount brought back as a runtime one, or one a hook's panic left empty, comes back as it was left.
        let kept = self.take_carried_flags(number);
        let last = self.hot.mounts.len() - 1;
        self.hot.mount_policy[last].stopped = kept.stopped;
        self.hot.mount_latched[last] = kept.latched;
        self.cold.mount_loss_base[last] = kept.loss_base;
        // …and the share a stop of its id parked (decision 0113's verdict 5): its rows, its closed trades and its
        // orders still working, from the slot it left.
        let took_back = self.share_take_back(number, last);
        // (6b) Ownership the order-ownership file restored for THIS mount id and no slot claimed at
        // assemble (decision 0113): a resurrected runtime mount, or a profile mount brought back as
        // a runtime one, takes back its resting orders and its ledger on the NEW slot index.
        let index = self.hot.mounts.len() - 1;
        // The arms its account re-armed at a late join, bound to it as the boot binds a mounted slot's (`late_join.rs`).
        self.bind_awaiting_arm_owners(number, index);
        // …and none of the ledger of a book its account's late join refused for its tier (the boot's rule).
        self.forget_tier_refused_join_ledger(number, index, engine_index);
        // its counter above every id its restored rebalance names, an id the ownership file never named included, and
        // no other slot's: another mount's event may be in flight (`resume_ids_above_rebalances`)
        self.resume_ids_above_rebalances(Some(index));
        let pending = self.cold.pending_owners.with(&mut self.rare, |t| t.remove(number));
        // a park taken back is running again: the file's own row says so, unmarked
        let unpark = took_back || pending.as_ref().is_some_and(|p| p.parked);
        if let Some(p) = pending {
            // its orders not judged yet, taken out in the store's order: each goes back at the end, as a mounted
            // slot's always was (`restored_in_order`)
            let mut taken = Vec::new();
            self.cold.restored_orders.with(&mut self.rare, |store| {
                store.retain(|key, (o, stage)| {
                    let mine = o.mount_id == number && stage.matched() == RARE_RESTORED_ORDERS;
                    if mine {
                        taken.push((key, o.clone(), *stage));
                    }
                    !mine
                })
            });
            let held = taken.len();
            // ...and above the file's floor for it, before a restored order with no id takes one
            if let Some(floor) = p.ids_floor {
                self.hot.mount_order_ids[index].resume_above(floor);
                self.order_ids_moved();
            }
            for (key, order, stage) in taken {
                // filed under no engine yet: `restore_owned_order` files it under the engine its line names
                self.set_mount_of_key(key, index);
                self.restore_owned_order(index, key, order);
                // an unproven one keeps its count of quiet passes
                if let OrderStageRestore::Unproven { .. } = stage {
                    self.cold.restored_orders.with(&mut self.rare, |store| {
                        if let Some((_, s)) = store.get_mut(key) {
                            *s = stage;
                        }
                    });
                }
            }
            if let Some(ledger) = p.ledger {
                self.hot.mount_attribution[index] = ledger;
            }
            self.say_mount(NoteCoreMount::OwnersBound { mount: MountId::new(mid), held });
            // …and on a PAPER book, which no pass ever judges, every one of its orders settled now as the boot settles a
            // mounted slot's, whatever the boot made of it (`AwaitsMount { adopted }` is a hint: the boot finds no book
            // for an account-less line on a venue that runs no default account, whose mount now trades a labelled
            // account): confirmed to it while the book rests
            // it, told its end if it ended first, gone if the book never held it (`boot_restore.rs`'s
            // `restored_paper_orders_gone_at_boot`). A VENUE book's entry waits for its next pass, the one judge of a
            // venue's restored order; a paper engine has no pass, so the paper law settles it here.
            self.restored_paper_orders_gone_at_boot(|_, mount, _| mount == number);
        }
        if unpark && self.rare & RARE_ORDER_OWNERS != 0 {
            let row = &self.hot.mount_attribution[index];
            let now = self.hot.config.clock.now_ms();
            let rec = crate::order_owners::OrderOwnerRecord::ledger_row(mid, row, None, None, now);
            self.record_owner(rec);
        }
        if unpark {
            self.shares_parked_recompute();
        }
        // …and the moves of its orders a restart cut, waiting for it (`cold/modify.rs`'s `restore_modifies`).
        self.resume_pending_modifies();
        // …resuming the journal's closed-trade ledger for this id, or holding the position that restored ledger
        // holds (`closed_trades.rs`'s "A restart").
        self.restore_closed_trades(index, self.hot.engine.now_ms);
        self.recompute_mount_gates();
        true
    }

    /// RUNTIME strategy UNMOUNT: the [`Command::UnmountStrategy`] arm's body.
    ///
    /// ⚠ **THE RESTING-ORDER DECISION**: unmount
    /// CANCELS the mount's live orders BEFORE removal — the safe default. After removal nothing
    /// routes `on_fill`/`on_order_event` to this strategy any more, so an order left resting would
    /// be an UNMANAGED book: a maker's stale quote sitting at the venue until an operator notices,
    /// which is exactly the silent-vanish class the emitter-split contract exists to prevent.
    /// Scope: EXACTLY the mount's attributed order client ids (`OrderFacts::mount`, the same attribution
    /// [`Self::latch_mount`] cancels by), so a sibling mount on the same symbol is untouched;
    /// terminal/unknown order client ids are no-ops in the engine's cancel path. It CANCELS; it does NOT
    /// flatten — the standing stop-policy law ([`CoreConfig::cancel_orders_on_shutdown`]'s doc):
    /// the mount's attributed position stays open, visible in the residual attribution row, and is
    /// PARKED under the mount id (decision 0113's verdict 5, `mount_policy.rs`'s stop-keep law): the
    /// operator's to close by hand while parked, never more than his share holds, and taken back by a
    /// mount of the id. Closing it is an operator decision (`Flatten`), never a side effect of unmounting. The
    /// cancels are replay-neutral exactly like `latch_mount`'s (the venue's authoritative
    /// `OrderCanceled` journals as its own `Ingest::Event`).
    ///
    /// How often: once per `Command::UnmountStrategy` (an operator's verb); never per bar.
    pub(crate) fn unmount_strategy_runtime(&mut self, controller_id: &str) {
        // The identity law verbatim: ids are STORED sanitized (`mount_id_with`), so the requested
        // id is sanitized the same way — `maker-a` finds the mount keyed `maker_a`. An
        // empty/whitespace id can name nothing.
        if controller_id.trim().is_empty() {
            self.say_mount(NoteCoreMount::UnmountRefusedEmpty);
            return;
        }
        let want = vike_model::mount_id_with(Some(controller_id), "", "", "");
        let Some(i) = self.hot.mount_ids.live_slot_of(&want, &self.hot.mounts) else {
            self.say_mount(NoteCoreMount::UnmountRefusedNoMount { mount: want });
            return;
        };
        let now = self.hot.engine.now_ms;
        // (0) Its REBALANCE ends (`rebalance.rs`): the cancel below reaches its children, nothing more is sent.
        if self.rare & RARE_WORKS_ORDERS != 0 && !self.cold.rebalances.is_empty() {
            self.end_rebalance_of_unmount(i);
        }
        // (1) Cancel this mount's attributed live orders (the decision documented above).
        // In their texts' order (`keys_where`): one order for the batch, a live core's and its replay's alike.
        let keys: Vec<OrderIdKey> = self.hot.orders.keys_where(|f| f.mount == Some(i));
        let canceled = keys.len();
        if !keys.is_empty() {
            // Unclassified on purpose (never `Routine`): once the mount is removed nothing re-runs
            // this, so a cancel a venue held back would leave the UNMANAGED book this decision
            // exists to prevent. Not labeled `RiskOff` either — an unmount is not an emergency; it
            // takes the flatten-safe default, which is what "must not be shed" already means.
            self.apply_intent(OrderIntent::CancelBatch(keys), now);
        }
        // (2) Durable-state save — the single-slot body of [`Self::save_all_strategy_state`]
        // (same panic guard, same atomic write), so the strategy's state survives to a later
        // re-mount or restart.
        if let Some(dir) = self.hot.config.state_dir.as_ref()
            && let Some(mount) = self.hot.mounts[i].as_ref()
        {
            match catch_unwind(AssertUnwindSafe(|| mount.strategy.save_state())) {
                Ok(Some(v)) => {
                    let sidecar = vike_journal::strategy_state::state_path(dir, &want);
                    if let Err(e) = vike_journal::strategy_state::write_state_atomic(&sidecar, &v) {
                        tracing::warn!(
                            target: "vike_core::strategy_state",
                            mount_id = %want,
                            error = %e,
                            "failed to save strategy state sidecar on unmount (best-effort)"
                        );
                    }
                }
                Ok(None) => {}
                Err(payload) => {
                    tracing::warn!(
                        target: "vike_core::strategy_state",
                        mount_id = %want,
                        reason = %payload_text(&*payload),
                        "strategy save_state panicked on unmount (best-effort)"
                    );
                }
            }
        }
        // (3) Take the slot's orders out of the id index (a strategy's ids, keyed by the slot): the
        // orders they name were just canceled, and no strategy names them any more.
        for unfiled in self.hot.orders.retain_ids(i) {
            self.release_order(unfiled);
        }
        // (4) Tombstone: the slot goes `None` PERMANENTLY and its index is never reused —
        // `OrderFacts::mount` values and the journal's `StrategySubmit` provenance already point at this
        // index/id, and reusing it would hand a FUTURE mount the dead strategy's in-flight fills.
        // Every runtime iterator already skips a `None` slot (the take/replace-dance defensive
        // filters); `mount_ids[i]`/`mount_attribution[i]` deliberately STAY, so a straggler fill of a
        // just-canceled order still folds into the dead mount's ledger (the published view's
        // residual row absorbs it — `mount_views` skips the tombstone). Per-slot FEATURE state is
        // cleared so [`Self::recompute_mount_gates`] sees exactly what `assemble_core`'s formulas
        // would; `Ready` keeps `maintain_mount_readiness`'s Pending short-circuit true.
        self.hot.mounts[i] = None;
        self.hot.mount_states[i] = MountState::Ready;
        self.cold.mount_budget.with(&mut self.rare, |b| b.0[i] = None);
        self.hot.mount_symbols[i].clear();
        // Its inputs go; their keys stay in `CoreCold::inputs`, whose bars the host still sends.
        self.cold.inputs.with(&mut self.rare, |book| book.slots[i] = None);
        // …and its share is PARKED (decision 0113's verdict 5, `mount_policy.rs`'s stop-keep law): its rows stay on
        // the slot, its closed trades, latch and loss base wait under its id, and its own row's line goes to the
        // ownership file marked parked.
        let parked_rows = self.share_park(i);
        // An open moment takes its hearers as it goes (`moment.rs`), so this one steps in none, and with its inputs
        // gone none waits for them.
        self.hot.mount_latched[i] = false;
        self.cold.mount_loss_base[i] = 0.0;
        // an unmount is the operator's word: the mount's stop goes with it (`mount_policy.rs`)
        self.hot.mount_policy[i].stopped = false;
        self.recompute_mount_gates();
        // (4b) …and in the ORDER-OWNERSHIP file (decision 0113's verdict 5): the mount's id is forgotten once nothing
        // of it is left (`unmount`: every row flat, no order of it working), so a later boot binds nothing of it to a
        // new mount of the same id; until then its park is the id's. The in-memory entries stay, like
        // `mount_attribution[i]`, for the stragglers.
        let number = self.hot.mount_ids.slot(i);
        self.cold.pending_owners.with(&mut self.rare, |t| t.remove(number));
        // its restored orders not judged yet end with no verdict (one filled while down stays for its fills)
        self.cold.restored_orders.with(&mut self.rare, |r| {
            r.retain(|_, (o, stage)| {
                o.mount_id != number || stage.matched() != RARE_RESTORED_ORDERS
            })
        });
        self.share_forget_when_done(number);
        self.shares_parked_recompute();
        // (5) Forget the mount in the TOPOLOGY sidecar: the atomic-rewrite
        // twin of the mount arm's step (7), and the ONE place a runtime mount is forgotten: a
        // clean shutdown keeps records deliberately (a runtime mount survives a restart the way
        // it survives a crash — "stop the daemon" is not "unmount"), so only this explicit verb
        // removes one. Removing an id that was never recorded (a spawn-time profile mount, or a
        // mount from before `state_dir` was armed) is a quiet no-op inside `remove`. Same
        // not-a-journal-write seam as the mount arm: [`crate::mount_topology`]'s module doc.
        if let Some(dir) = self.hot.config.state_dir.as_ref()
            && let Err(e) = crate::mount_topology::remove(dir, &want)
        {
            tracing::warn!(
                target: "vike_core::mount_topology",
                mount_id = %want,
                error = %e,
                "failed to remove the unmounted strategy from the topology sidecar \
                 (best-effort) — a restart may resurrect a mount the operator removed"
            );
        }
        // (6) …and the moves of its orders a restart cut that still wait for its account (`apply/modify.rs`), in words,
        // LAST: a drop journals a `Snapshot`, which must hold the unmount whole.
        self.drop_pending_modifies_of(number);
        self.say_mount(NoteCoreMount::Unmounted { mount: MountId::new(&want), canceled });
        if parked_rows > 0 {
            self.say_mount(NoteCoreMount::SharesParked { mount: number, rows: parked_rows });
        }
    }

    /// Re-derive the inert-when-empty mount gates (`RARE_MOUNT_BUDGET`, `RARE_MOUNT_MULTI`,
    /// `RARE_MOUNT_REF`) after a runtime mount/unmount:
    /// the SAME formulas [`assemble_core`] evaluates at spawn, kept verbatim so the two sites can
    /// never disagree about when a feature is armed. Then, AFTER the flags, the tick lane's table
    /// ([`Self::rebuild_tick_audience`]): it is built from the audience rule, which reads `mounts`,
    /// `mount_symbols` and `RARE_MOUNT_MULTI`. The per-event fold keeps reading one bit per gate.
    ///
    /// ⚠ The ONE place a runtime change to `mounts` or `mount_symbols` reaches the tick table: a
    /// new writer of either must end here, or the tick lane disagrees with the rule about the slots
    /// it changed (a new mount silently deaf to its ticks).
    ///
    /// ⚠ It also bumps [`CoreCold::mount_epoch`], first, which is what tells the published
    /// mount-row cache that the LIST changed (a row added, removed or renamed — nothing in a row's
    /// numbers shows that). A new writer of `mounts` has to end here for that reason too.
    ///
    /// How often: once per mount installed at run time and once per unmount.
    fn recompute_mount_gates(&mut self) {
        self.cold.mount_epoch = self.cold.mount_epoch.wrapping_add(1);
        let budget = self.cold.mount_budget.iter().flatten().any(vike_risk::budget::is_active);
        set_rare_flag(&mut self.rare, RARE_MOUNT_BUDGET, budget);
        let multi = self.hot.mount_symbols.iter().any(|v| !v.is_empty());
        set_rare_flag(&mut self.rare, RARE_MOUNT_MULTI, multi);
        // Parallel to `mounts`, so a slot added or removed re-indexes it.
        self.rebuild_leg_values();
        let reference = self.hot.mounts.iter().enumerate().any(|(i, m)| {
            m.as_ref().is_some_and(|m| {
                self.hot.mount_symbols[i].iter().any(|l| l.venue.is_some_and(|v| v != m.venue))
            })
        });
        set_rare_flag(&mut self.rare, RARE_MOUNT_REF, reference);
        // After `RARE_MOUNT_MULTI`, which the rule the table is built from reads.
        self.rebuild_tick_audience();
        self.rebuild_mount_numbers();
        // a slot added on a book that asked for the in-bar facts: its strategy notes its fills' prices
        self.note_fills_where_asked();
        // A slot added, or one whose latch an unmount cleared: the mounts' statuses (`trading_status.rs`).
        self.refresh_status();
    }
}
