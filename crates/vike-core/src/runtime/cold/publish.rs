//! COLD: the snapshot publish, the journal's `Snapshot` and the recent-events drains (`publish`, `write_snap`,
//! `drain_delivered`), none on a history run's bar path: a history core publishes once, at its end, journals nothing,
//! and drops each event where it folded (`vike_execution::EventBus::drop_folded_events`), so its fold finds the
//! delivery log empty but after a rejected cancel; a LIVE core publishes and drains per event on a sporadic feed
//! (`runtime_latency` judges that path, so nothing here is `#[cold]` for being here).
//! The snapshot publish (coalesced while busy, AND on every idle transition, so per event on a sporadic feed; a
//! change of prices alone on the `snapshot_interval` cadence, «do» of 2026-12-16: `CoreHot::prices_moved`), with the
//! core's health counters on every snapshot, and the recent-events drains. `use super::*` is the runtime module's
//! import set and items, through `cold.rs`'s own.
//!
//! The core's health counters are `vike_execution::CoreCounters` (one name each, the same on the engine's fields, in
//! `crates/vike-execution/src/read_model.rs`'s `COUNTER_NAMES` and on the node's frame), filled at EVERY publish by
//! `collect_counters` below: two atomic loads and four adds per engine, so a new counter is a few adds on the gated
//! hop, never an allocation. A new counter is a field there, a name in `COUNTER_NAMES`, a line in `collect_counters`,
//! the wire twin (`vike_tradehub_client::wire::CoreCountersWire`, its projection and its decode); the three
//! order-restore counters are core-level (`CoreCold::restore_counters`, a `RestoreCounters`), not engine folds.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Fold the bus delivery log into the bounded recent-events ring (journal feed).
    ///
    /// INSIDE THE GATED HOP (`p99 core-hop < 10us`): [`Self::fold_guarded`] calls this after a fold that delivered. It
    /// captures each event's typed twin (`vike_execution::RecentLine::of`) and RENDERS the line from it right here, on
    /// the fold ([`Self::note_event`], whose doc says why not at publish: perf audit 2026-07-28, finding #2).
    ///
    /// With the ring off (`recent_events_cap == 0`, a history core), nothing reads the log: it is dropped where it lies
    /// and its buffer kept for the next message, with no capture (a twin copies the order client id) and no
    /// buffer handed out to be grown again.
    ///
    /// Out of line: [`Self::fold_guarded`] is in line at every call site and tests the log's length before the
    /// call, so in line here each copy of the guard carried this body on its tail (F0 2026-12-25: +2 instructions a
    /// quote on the message rows, gone with this mark). How often: once per fold that delivered an event; a fold that
    /// delivered nothing (most bars of a backtest) never calls it.
    #[inline(never)]
    pub(crate) fn drain_delivered(&mut self) {
        if self.hot.config.recent_events_cap == 0 {
            self.hot.bus.delivered.clear();
            return;
        }
        self.note_delivered();
    }

    /// [`Self::drain_delivered`]'s work with the ring on: the delivery log taken and each event written to the
    /// recent-events ring ([`Self::note_event`]). Out of line so a history core's drain (ring off) is one test and a
    /// clear. No `#[cold]`: a live core is inside the gated hop here. How often: once per fold that delivered, on a
    /// core with the ring on (live); never on a history core.
    #[inline(never)]
    pub(in crate::runtime) fn note_delivered(&mut self) {
        for event in self.hot.bus.take_delivered() {
            self.note_event(&event);
        }
    }

    /// Salvage any event the bus was folding when a handler panicked: surface the lost
    /// terminal in the recent-events ring (+ the fault snapshot) so the loss is visible, and close every own-book
    /// bracket the panic left open (`close_own_book_folds`), and forget a moment it cut short: no later moment's close
    /// fills the close orders it held (`CoreCold::closes_held`), no later step reads its shared equity
    /// (`CoreHot::moment_equity_on`), so no fold pays a reset. Called from every fold-guarding `catch_unwind` Err arm
    /// (the shared-close release and the risk clock's stages included), never on the happy path.
    ///
    /// How often: only when a fold, a boundary block, a risk-clock stage or the teardown panicked.
    pub(crate) fn drain_poisoned(&mut self) {
        for event in self.hot.bus.take_poisoned() {
            self.note_lost(&event);
        }
        // a typed fill's wrap a pump left unfolded, and a typed answer a fold panicked on, said as their events
        if let Some(wrap) = self.hot.pumped_wrap.take() {
            self.note_lost(&wrap.0);
        }
        for (index, answer) in std::mem::take(&mut self.cold.lost_book_answers) {
            if index <= self.hot.extra_engines.len()
                && let Some((event, wrap)) = self.engine(index).book_event_as_events(&answer)
            {
                self.note_lost(&event);
                if let Some(wrap) = wrap {
                    self.note_lost(&wrap);
                }
            }
        }
        self.close_own_book_folds();
        self.cold.closes_held.clear();
        self.rare &= !RARE_MOMENT_TAIL;
        self.hot.moment_equity_on = false;
        // a moment's fills at the open cut short: the next price written must find no fill scope open
        self.hot.engine.close_fill_scope();
    }

    /// Guarded publish: neither the snapshot build nor the GUI's repaint hook may kill
    /// the core thread. On a build/hook panic a minimal fault snapshot is stored so the
    /// GUI still sees terminal state (never a stale Active/no-fault cell).
    ///
    /// How often: once per publish of a live core's run loop (its idle point with something to show, its busy
    /// cadence), so per event on a sporadic feed; never on a history core.
    pub(crate) fn publish_guarded(&mut self) {
        self.publish_guarded_as(false);
    }

    /// [`Self::publish_guarded`] at the core's end (`teardown`): the last snapshot lists the account marks too
    /// (`CoreSnapshot::marks`), the end state of a run or of a shutdown.
    ///
    /// How often: once per core, at its end, a history run's included.
    pub(crate) fn publish_final(&mut self) {
        self.publish_guarded_as(true);
    }

    /// How often: once per publish ([`Self::publish_guarded`], [`Self::publish_final`]); its fault arm only when the
    /// snapshot build or the repaint hook panicked.
    fn publish_guarded_as(&mut self, marks: bool) {
        if catch_unwind(AssertUnwindSafe(|| self.publish(marks))).is_err() {
            // nothing says the priced pairs were derived: every tick publishes until the next publish derives them
            self.price_every_pair();
            self.hot.engine.trading_state = TradingState::Halted;
            self.cold.node_floor = TradingState::Halted; // see `enter_safe_state`
            let engine = &self.hot.engine;
            let mut snap = CoreSnapshot::empty(
                engine.venue.word(),
                &engine.symbol,
                engine.registry.sessions().clone(),
            );
            self.cold.sequence += 1;
            snap.sequence = self.cold.sequence;
            snap.trading_state = TradingState::Halted;
            snap.counters = self.collect_counters();
            self.cold.fault.with(&mut self.rare, |f| {
                f.get_or_insert_with(|| super::core_thread::Fault::of(FaultCore::PublishPanic));
            });
            let fault = self.cold.fault.as_ref().expect("the fault set just above");
            // the words a person reads, rendered at the publish (the snapshot's `fault`)
            snap.fault = Some(fault.to_string());
            snap.error = fault.error();
            // The primary's cached status reads `Fault`. The fault snapshot above carries no status, and `dirty` is
            // cleared below (a publish that panicked is not retried at once), so a later publish carries it only once
            // something else dirties the core; the other engines keep their own states (only the primary is halted).
            self.refresh_status();
            self.cold.snapshot.store(Arc::new(snap));
            self.hot.dirty = false;
            self.hot.prices_moved = false;
            self.journal_panic_halt();
        }
    }

    /// How often: once per publish: a live core's idle point with something to show and its busy cadence, so per event
    /// on a sporadic feed; a history core once, at its end.
    fn publish(&mut self, marks: bool) {
        // First, before anything that can unwind: the pairs whose tick marks the core's prices moved, as this publish
        // leaves the core clean (`tick_rows.rs`' `PricedPairs`).
        self.refresh_priced();
        self.cold.sequence += 1;
        let mount_rows = self.published_mount_rows();
        let recon = self.reconcile_block();
        // Live-runtime OTO/OCO: the bracket exits held off the venue (they are NOT in the registry), so a screen shows
        // a resting bracket's protective legs. Insertion order; empty on every run with no bracket.
        let mut held_exits: Vec<vike_execution::OrderHeldView> = self
            .cold
            .held_orders
            .iter()
            .map(|(id, r)| vike_execution::OrderHeldView {
                // `Copy`s of the request's typed names: nothing rendered (the snapshot carries the table).
                order_client_id: r.order_client_id,
                venue: vike_model::Named::Known(r.venue),
                symbol: r.symbol,
                side: r.side,
                qty: r.qty,
                order_type: r.order_type.clone(),
                price: r.price,
                trigger_price: r.trigger_price,
                parent_order_id: r.parent_order_id,
                // The account of the engine the exit is held on (its facts' engine), as a held release names its own.
                account: self
                    .hot
                    .orders
                    .get(id)
                    .and_then(|f| f.engine)
                    .and_then(|i| label_on_venue(self.account_key(i), r.venue))
                    .filter(|l| !l.is_default()),
                release: None,
                waiting_says: None,
                // The exit's terms off its request: `Copy`s of an `Option` each, no allocation.
                attributes: r.attributes,
                trail_percent: r.trail_percent,
                adjust: r.adjust,
                display_quantity: r.display_quantity,
                reduce_only: r.reduce_only,
                mount: self.order_live_mount(id),
            })
            .collect();
        // …and the orders held for their release (`held_release.rs`), after them, each with its
        // release and account: one `is_empty` while nothing is held.
        if !self.cold.held_releases.is_empty() {
            held_exits.extend(self.held_release_views());
        }
        // …and each cancel-first modify's body not placed yet (door spec §9 item 1): one test of two bits while none is open.
        if self.modifies_open() {
            held_exits.extend(self.modify_body_views());
        }
        // The ONE maintenance-rate source for the GUI liq badge: the operator's watchdog config
        // when armed, else the same default the watchdog would run with. (A per-symbol
        // venue-reported rate would take precedence here once an adapter carries one — none
        // does today; see `vike_risk::liquidation::pool_breached`'s precedence note.)
        let mm_rate = self
            .hot
            .config
            .margin_call
            .as_ref()
            .map(|c| c.maintenance_margin_requirement)
            .unwrap_or_else(|| {
                vike_model::MarginCallConfig::default().maintenance_margin_requirement
            });
        self.sync_published_bars();
        let recent = self.published_recent_events();
        let accounts_epoch = self.cold.accounts_epoch.of(&self.hot.engine, &self.hot.extra_engines);
        // The live mount that minted an engine's order (`OrderView::mount`): its slot off the order's facts, by its
        // number, else its key on that engine. Asked only for a row the window rebuilds, and never where no owner is named
        // (no epoch handed on).
        let owners = self.names_owners();
        let (orders, live, ids) = (&self.hot.orders, &self.hot.mounts, &self.hot.mount_ids);
        let mount_of = |engine: usize,
                        number: Option<vike_execution::OrderCoreId>,
                        key: vike_model::orders::client_id::OrderIdKey| {
            let id = number.or_else(|| orders.id_on_key(engine, key))?;
            ids.live_id(orders.mount(id)?, live)
        };
        let mut snap = crate::snapshot::build_published(
            self.cold.sequence,
            &self.hot.engine,
            self.hot.engine.registry.sessions().clone(),
            &self.hot.extra_engines,
            self.hot.config.seed_cash,
            self.hot.config.price_config,
            mm_rate,
            // The ring already holds RENDERED lines (see `CoreThread::note_event`), copied out once per line that
            // landed: no mutation, no formatting at publish.
            recent,
            &self.cold.published_bars,
            // The mount list is the cached one when no row moved (a refcount bump), else freshly
            // built (`CoreThread::published_mount_rows`); the held exits are moved in, not copied
            // (see `snapshot::build`).
            mount_rows,
            &self.cold.fault.as_ref().map(ToString::to_string),
            recon,
            held_exits,
            &mut self.hot.order_windows,
            // shortcut: a slot a strategy's panic left taken does not move the epoch, so its rows keep naming the mount
            // until the next mount or unmount; upgrade when a panicked slot is treated as unmounted.
            &mount_of,
            owners.then_some(self.cold.mount_epoch),
            accounts_epoch,
            marks,
        );
        // Each live mount's share of the positions it holds (`PositionView::shares`): one test where no owner is named.
        if owners {
            self.overlay_mount_shares(&mut snap);
        }
        // Overlay the reconcile-path per-position coin deltas (side map, not derived from
        // the engine) so the greeks tool can fold a Deribit perp/future leg. Cheap clone on the
        // publish path (per event on a sporadic feed); empty (a no-op clone) until a venue reports
        // a coin delta.
        snap.reconcile_coin_deltas = self.cold.reconcile_coin_deltas.clone();
        // Each engine's folded trading status (`trading_status.rs`), by routing index as `build` lays the blocks:
        // one `Copy` per engine, no allocation. A status that has stood since the assembly is stamped first, once.
        if self.hot.status.assembled {
            self.stamp_assembled_status();
        }
        for (block, engine) in snap.portfolio.venues.iter_mut().zip(&self.hot.status.engines) {
            block.trading_status = Some(engine.status);
        }
        snap.counters = self.collect_counters();
        self.cold.drops_published = snap.counters.market_updates_dropped_conflated;
        // The orders the core denied (`note_denied`): one refcount, nothing while it denied none.
        snap.denied_orders = self.cold.denied_orders.clone();
        // The notes about a linked group (`note_group`): one refcount, nothing while there is none.
        snap.group_notes = self.cold.group_notes.clone();
        // The typed twins of the ring's order lines (`note_twin`): copied out only when one landed since the last
        // copy, else the same list again (two refcounts); nothing while there is none.
        let newest = self.cold.recent_notes.back().map(|n| n.sequence);
        let published = self.cold.recent_notes_published.as_ref();
        if newest != published.and_then(|p| p.notes.last()).map(|n| n.sequence) {
            self.copy_out_recent_notes();
        }
        snap.recent_notes = self.cold.recent_notes_published.clone();
        // The fault's cause by its catalog id (`FaultCore`) when it renders back to the fault's words (`Fault::error`),
        // built only while the core holds a fault: `build` leaves it `None`, so a core with none pays one `is_some`
        // test, and no store or drop.
        if let Some(fault) = self.cold.fault.as_ref() {
            snap.error = fault.error();
        }
        // The journal fence halted the node (`halt_for_unwritable_journal`): what the alert mount tells, by type.
        snap.journal_fence_halt = self.cold.journal_fence_halt.is_some();
        // ...and the newest time a stall's halt lifted itself (`journal_stall.rs`): one refcount, nothing before it.
        snap.journal_fence_lifted = self.cold.journal_stall_lifted.clone();
        // ...and the strategies whose step waits past the moment's timeout for a bar of their set
        // (`runtime/cold/moment.rs`'s `HeldStep`): one `is_empty` test while none is held.
        if !self.cold.held_steps.is_empty() {
            snap.strategies_waiting = self.strategies_waiting();
        }
        // ...and how many strategy orders an account rule cut (`broker_drain.rs`'s `tell_orders_resized`): one copy.
        snap.orders_reduced = self.cold.orders_reduced;
        // The operator's armed CORE-HELD reduce-only stops (`core_held.rs`): an empty `Vec` (no
        // allocation) while the node holds no conditional at all, one `HashMap::is_empty` test.
        snap.core_held_stops = self.core_held_stop_views();
        // EVERY emulated order, in one list (`emulated.rs`, decision 0275): one test of the entity's two bits while
        // it holds none.
        if self.rare & (RARE_EMULATED_ARMS | RARE_EMULATED_WORKING) != 0 {
            snap.emulated_orders = self.emulated_views();
        }
        // A node with engines in several currency groups (decision 0183, item 13): the first LIVE engine's
        // group is the primary one, and the other groups' drawdown curves ride the snapshot. A node of one
        // currency publishes its one row only once the latch has swept, for the alert to read the latch's
        // peak; with no `max_drawdown` this is two `bool` tests, nothing allocated.
        if self.cold.ledger_mixed || self.cold.latch.publishes {
            self.state_groups(&mut snap.portfolio);
        }
        self.cold.snapshot.store(Arc::new(snap));
        self.hot.dirty = false;
        self.hot.prices_moved = false;
        if let Some(repaint) = &self.hot.config.repaint {
            repaint();
        }
    }

    /// **The live mount that minted the order the core numbered `id`** (`OrderView::mount` and the held and emulated views'
    /// twin, the per-owner closing law's owner): its facts' slot while that slot holds a live mount, `None` for an
    /// order no mount minted (the operator's) and for one whose mount ended.
    ///
    /// How often: once per held or emulated view built, at a publish that lists one.
    pub(crate) fn order_live_mount(
        &self,
        id: vike_execution::OrderCoreId,
    ) -> Option<vike_model::MountId> {
        if !self.names_owners() {
            return None;
        }
        self.hot.mount_ids.live_id(self.hot.orders.mount(id)?, &self.hot.mounts)
    }

    /// **Whether a publish names the owners** (the per-owner closing law's readings: each order's and held, emulated or
    /// body view's live minting mount and each position's `shares`): a live core with a mount slot. A history core's one
    /// snapshot, at its end, has no operator to warn (and its rows would cost the run's end a lookup each), so it names
    /// none; a node with no mount has none to name.
    ///
    /// How often: once per publish and per held, emulated or body view built.
    pub(crate) fn names_owners(&self) -> bool {
        !self.hot.mounts.is_empty() && self.cold.history_rejections.is_none()
    }

    /// **Each live mount's share of the positions it holds a ledger row on** (`PositionView::shares`, the per-owner
    /// closing law's `share` the preview's warning reads, door spec §2): every open row of each live mount's ledger
    /// ([`Self::mount_open_rows`]), signed, onto the published leg it sits on in the block of the engine its route
    /// resolves ([`Self::mount_row_engine`]): the one-way leg, else the leg of its sign, found by the block's own
    /// position order (`build`'s `position_views` is parallel to `Account::positions`: typed keys, no text compared).
    /// The top-level mirror of the primary's block takes the primary's rows again when one moved. A row no live mount
    /// holds keeps its empty list, so a node with no mount publishes what it did before.
    ///
    /// How often: once per publish of a core that has a mount slot; its work per open row of a live mount.
    #[cold]
    #[inline(never)]
    fn overlay_mount_shares(&self, snap: &mut CoreSnapshot) {
        use vike_model::events::PositionSide;
        let mut primary_moved = false;
        for i in 0..self.hot.mounts.len() {
            let Some(mount) = self.hot.mount_ids.live_id(i, &self.hot.mounts) else { continue };
            for (key, account, size) in self.mount_open_rows(i) {
                let engine_index = self.mount_row_engine(i, key.venue, account.as_ref());
                let positions = &self.engine(engine_index).account.positions;
                let side = if size > 0.0 { PositionSide::Long } else { PositionSide::Short };
                let at = positions
                    .get_index_of(&(key, PositionSide::Both))
                    .or_else(|| positions.get_index_of(&(key, side)));
                let row = at.and_then(|at| {
                    snap.portfolio.venues.get_mut(engine_index)?.positions.get_mut(at)
                });
                if let Some(row) = row {
                    row.shares.push((mount, size));
                    primary_moved |= engine_index == 0;
                }
            }
        }
        if primary_moved {
            snap.positions.clone_from(&snap.portfolio.venues[0].positions);
        }
    }

    /// **How long after the clock the last publish judged its figures on, one of them flips on the clock alone**: an
    /// ended order's hour runs out (`crate::snapshot::OrderWindows::sweep_due`), a conversion rate goes stale or comes
    /// inside the skew (`Account::quote_rate_flips_after`), a pending modify price expires
    /// (`Engine::pending_modify_expires_after`); `None` while none will, or before the first message. The run loop
    /// publishes then with the clock read anew (`cold/run_loop.rs`, [`Self::clock_flag_flipped`]), so a core that
    /// hears nothing else still shows the flip within one `snapshot_interval` of it. (No price ages on the clock: the
    /// publish's `PriceBoardConfig` reads none unless a caller sets freshness windows, which no host does.) Keeps the
    /// core-clock instant it falls due at (`CoreCold::flags_due_at`). O(engines).
    ///
    /// How often: once per publish of a live core's run loop; never on a history core.
    pub(crate) fn clock_flags_due_in(&mut self) -> Option<Duration> {
        // (the instant on the core clock, how long after the reading it was judged on)
        let due = self.hot.order_windows.now_ms().and_then(|core_now| {
            let windows =
                self.hot.order_windows.sweep_due().map(|at| (at, at.saturating_sub(core_now)));
            let engines = std::iter::once(&self.hot.engine)
                .chain(self.hot.extra_engines.iter().map(|(_, e)| e))
                .filter_map(|e| {
                    let rate = e.account.quote_rate_flips_after(e.now_ms);
                    let modify = e.pending_modify_expires_after(e.now_ms);
                    rate.into_iter().chain(modify).min().map(|at| (at, at.saturating_sub(e.now_ms)))
                });
            windows.into_iter().chain(engines).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
        });
        self.cold.flags_due_at = due.map(|(at, _)| at);
        due.map(|(_, left)| Duration::from_millis(u64::try_from(left).unwrap_or(0).max(1)))
    }

    /// **The clock flags' deadline ran out** (`cold/run_loop.rs`): the clock read anew, and whether it has reached the
    /// flag [`Self::clock_flags_due_in`] said was due (`CoreCold::flags_due_at`), so the idle core publishes it. A
    /// clock short of it publishes nothing (a publish then would show nothing new, and a reader waiting for the publish
    /// of its own message could take it for that one): the deadline is set again, `flags_in` after `last_pub`, for what
    /// is left, or dropped when the clock did not move since the last message (a test's stepped clock moves only
    /// between messages; the next publish sets it again), so a standing clock never wakes the core per millisecond.
    ///
    /// How often: once per idle pass of a live core whose clock flags' deadline has run out; never on a history core.
    #[cold]
    #[inline(never)]
    pub(crate) fn clock_flag_flipped(
        &mut self,
        flags_in: &mut Option<Duration>,
        last_pub: Instant,
    ) -> bool {
        let Some(due) = self.cold.flags_due_at else {
            *flags_in = None;
            return false;
        };
        let was = self.hot.order_windows.now_ms();
        let now = self.stamp_clock();
        if now >= due {
            return true;
        }
        *flags_in = (was != Some(now)).then(|| {
            last_pub.elapsed() + Duration::from_millis(u64::try_from(due - now).unwrap_or(1))
        });
        false
    }

    /// The recent-events ring as `CoreSnapshot::recent_events` carries it: the list the last publish carried while no
    /// line landed since (one refcount), else the ring copied out once. Every line is pushed as a new `Arc`
    /// (`journaling.rs`' `push_ring_line`) and the kept list holds every line it copied, so a ring of the same length
    /// whose newest line is the kept list's newest is the ring that list was copied from.
    ///
    /// How often: once per publish.
    fn published_recent_events(&mut self) -> Arc<[Arc<str>]> {
        let kept = &self.cold.recent_published;
        let unmoved = kept.len() == self.hot.recent.len()
            && match (kept.last(), self.hot.recent.back()) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            };
        if !unmoved {
            self.cold.recent_published = self.hot.recent.iter().cloned().collect();
        }
        Arc::clone(&self.cold.recent_published)
    }

    /// Build the GUI-facing `ReconcileBlock` from the held-alert store: one `ReconcileAlertView` per
    /// currently-held alert (insertion order, oldest first) plus the last-pass timestamp. Inside the gated core hop
    /// (publish runs per event on a sporadic feed): O(held alerts), empty on a box with none held.
    ///
    /// How often: once per publish.
    fn reconcile_block(&self) -> vike_execution::ReconcileBlock {
        vike_execution::ReconcileBlock {
            alerts: self
                .cold
                .reconcile_alerts
                .iter()
                .map(|(&id, a)| {
                    // A row's fills name one instrument; their net is what the confirm would book.
                    let fills = a.proposed_events.iter().filter_map(|e| match e {
                        vike_model::events::Event::Fill(f) => Some(f),
                        _ => None,
                    });
                    vike_execution::ReconcileAlertView {
                        id,
                        kind: a.kind,
                        detail: a.detail.clone(),
                        detail_says: Some(Arc::clone(&a.detail_says)),
                        proposed_event_count: a.proposed_events.len(),
                        // The raising pass's own routing key — the venue itself for a venue with one
                        // account, so this reads as the exchange id on every box with no `[accounts]`
                        // table and names the book on one that has them.
                        account: a.route_key,
                        fill_symbol: fills.clone().next().map(|f| f.symbol.into()),
                        fill_qty: fills.map(|f| f64::from(f.side) * f.last_qty).sum(),
                    }
                })
                .collect(),
            last_pass_timestamp: self.cold.reconcile_last_pass_timestamp,
        }
    }

    /// The core's health counters for the published snapshot (`vike_execution::CoreCounters`), SUMMED across the
    /// primary engine + every extra engine so a cross-venue core reports totals. The first two are the runtime-wide
    /// atomics; the next four are per-engine folds, each added up over every engine; the restore three are the core's
    /// own. Reads only.
    ///
    /// How often: once per publish, a publish that panicked included (its fault snapshot).
    fn collect_counters(&self) -> vike_execution::CoreCounters {
        let mut c = vike_execution::CoreCounters {
            market_updates_dropped_conflated: self.hot.market.drops.load(Ordering::Relaxed),
            commands_rejected_queue_full: self.cold.rejected.load(Ordering::Relaxed),
            ..Default::default()
        };
        for e in
            std::iter::once(&self.hot.engine).chain(self.hot.extra_engines.iter().map(|(_, e)| e))
        {
            c.events_dropped_order_already_closed += e.events_dropped_order_already_closed;
            c.closing_events_dropped_order_still_live += e.closing_events_dropped_order_still_live;
            c.events_dropped_order_unknown += e.events_dropped_order_unknown;
            c.events_dropped_number_not_finite += e.events_dropped_number_not_finite;
        }
        // Core-level order-restore counts: not an engine fold, so not summed above.
        c.restored_orders_adopted = self.cold.restore_counters.restored_orders_adopted;
        c.restored_orders_gone = self.cold.restore_counters.restored_orders_gone;
        c.restored_orders_filled_while_down =
            self.cold.restore_counters.restored_orders_filled_while_down;
        c
    }

    /// Write a full-state `Snapshot` record (spec §A "snapshot-as-command"): every engine (primary + extras) via
    /// [`Engine::journal_snapshot_unsorted`], the order client id `(session, seq)` for restart continuity, and
    /// `state_hash` as the determinism fence the replay checks against. Asks the journal's syncer thread to carry the
    /// checkpoint to disk (a Snapshot is the durability checkpoint the next replay resumes from) and resets the cadence
    /// counter. No-op when journaling is off, so callers may invoke it unconditionally.
    ///
    /// # ⚠ This runs on the FOLD THREAD — the one the `p99 < 10µs` gate protects
    ///
    /// Both cadence call sites (`dispatch`'s tail and `pump_client`'s [`Self::maybe_cadence_snap`]) fire from inside
    /// the single-writer fold, once per `snapshot_every` journaled records (8192 at the production default). So
    /// **nothing in here may block**. It once ended with `Journal::flush()`, the blocking whole-mapping `msync` whose
    /// own doc says it is "not safe to call from the vike-core fold", and no gate saw it: `runtime_latency` pinned
    /// `snapshot_every = u64::MAX`, so no snapshot ever fired inside a measured hop.
    ///
    /// MEASURED on the latency box (cores 28-31, `SCHED_FIFO 50`, 100 000 hops, 64 MiB segment, ~287 B/record
    /// ⇒ ~287 KB dirty per snap), production config vs the same run with `snapshot_every = u64::MAX`:
    ///
    /// ```text
    ///   variant       p99      p99.9     max        hops>100µs
    ///   journal       5.2 µs   38.6 µs    77.7 µs      0        (no snap fires)
    ///   journal-snap  6.1 µs  153.9 µs    14.1 ms    102        (97 snaps + jitter)
    /// ```
    ///
    /// One hop over 100 µs per snapshot, near-exactly (`snaps_expected=97`), and a worst hop of
    /// 10.7–16.7 ms across four reps — ~1 400x the budget. One rep also breached the plan gate
    /// itself (`p99 = 10 059 ns`). `tests/runtime_latency.rs`'s `journal-snap` variant is that
    /// measurement, kept as a gate so the call cannot come back unnoticed.
    ///
    /// The cure: post the watermark to the journal's syncer thread and return (`queue_sync`). The snapshot BUILD below
    /// stays here (pure CPU, O(engines + arms + legs + mounts), at snapshot cadence, not per message); its ENCODE does
    /// not (decision 0279's amendment of 2026-11-19): the hash, the msgpack and the frame check run on the journal's
    /// write thread, and this thread frames the payload at its next append or idle point.
    ///
    /// How often: once per `snapshot_every` journaled records, and at each rare write that calls it by name (the boot,
    /// the exit, a trading-state change, an account change among them); with no journal (a history core writes none)
    /// it returns at its first test.
    pub(crate) fn write_snap(&mut self, now_ms: i64) {
        if self.cold.journal.is_none() {
            return;
        }
        // the counted denials not journaled yet go before the checkpoint (`denial_streaks.rs`)
        if !self.cold.denial_streaks.is_empty() {
            self.write_denial_streaks(now_ms);
        }
        // and the log's counts whose window ended, on a core the risk clock does not sweep too (`denial_streaks.rs`)
        self.flush_denial_logs(now_ms);
        // The step's time on this thread, for the latency harness (`vike_journal::measure`): one `Instant` pair per
        // `Snapshot`, read by nothing this core decides.
        let _step = vike_journal::measure::snapshot_step();
        let mut engines: Vec<vike_execution::EngineSnapshot> =
            Vec::with_capacity(1 + self.hot.extra_engines.len());
        // The `Snapshot` is bounded by what is LIVE (`Engine::journal_snapshot`): an ended order the
        // engine leaves out still owes the late-retry memory its id, so it rides `recent_order_client_ids` instead.
        // Its trade-id lists go over in no order: the journal's write thread sorts them (`append_snap_deferred`).
        let mut left_out: Vec<(OrderIdKey, i64)> = Vec::new();
        // Each engine's ended chain records its boot read (`CoreCold::restored_chain_ends`), handed to its keep rule: they
        // ride the `Snapshot` as its registry would carry them, ahead of its rows. Empty but after a boot.
        let table = if self.rare & RARE_RESTORED_CHAIN_ENDS == 0 {
            &[][..]
        } else {
            self.cold.restored_chain_ends.as_slice()
        };
        let ends = |at: usize| {
            (table.iter()).find(|(e, _)| *e == at).map_or(&[][..], |(_, ends)| ends.as_slice())
        };
        let ended = ends(0);
        let mut primary = self.hot.engine.journal_snapshot_unsorted(ended);
        // The keys of the rows the engines' snapshots keep, in their order (`Engine::journal_kept_keys`): what the
        // ownership rows below are asked by.
        let mut kept: Vec<OrderIdKey> = Vec::new();
        if self.hot.orders.len() != 0 {
            kept.extend(self.hot.engine.journal_kept_keys(ended));
        }
        // Not the journal fence's halt: the state before it (`journaled_trading_state`), so a restart does not restore it.
        primary.trading_state = self.journaled_trading_state(0);
        Self::note_left_out(&self.hot.engine, ended, now_ms, &mut left_out);
        // A STOPPED engine (decision 0169) whose account started again must not share its route key with the
        // engine that replaced it in the journal: the boot restore keys engines by route key and would find two
        // carriers and apply neither, so the account would come back without its positions, PnL and fill dedup
        // (and a lost fill dedup lets a reconcile redelivery be booked twice). An extra is simply left out. The
        // PRIMARY cannot be (the replay takes the first snapshot as the primary), so its tombstone is journaled
        // under a key no engine carries and the restore notes it as skipped. (Default-account snapshots carry
        // `route_key: None`, so "apply the newest carrier" cannot tell this from a pre-v17 journal's two
        // accounts of one venue.) Either way the stopped engine's own realized PnL and commissions do not carry over
        // to the next boot: the account starts again, and the new engine's books are the account's. A carrier is
        // an account's engine, never a stand-in (a placeholder carries its account's key and is no book). The
        // tombstone is the account's key and the stand-in flag (journal format 40; `state_hash` hashes it as the word
        // `key#stopped` a build before it wrote); the no-account placeholder is a stand-in already, and its snapshot
        // says so.
        if self.is_retired(0)
            && self
                .hot
                .extra_engines
                .iter()
                .any(|(_, later)| later.route_key == self.hot.engine.route_key && !later.stand_in)
        {
            (primary.route_key, primary.stand_in) = (Some(self.hot.engine.route_key), true);
        }
        // Each engine's fill ledger takes the floor its `Snapshot` states, so this process refuses what a restart
        // from this `Snapshot` would (`Account::adopt_fill_floor`): a fill with no stamp the window cannot vouch for.
        self.hot.engine.account.adopt_fill_floor(primary.fill_floor_ms);
        engines.push(primary);
        let mut floors: Vec<(usize, Option<i64>)> = Vec::new();
        for (i, (_, e)) in self.hot.extra_engines.iter().enumerate() {
            // ...and a PLACEHOLDER (`spawn.rs`'s `not_running_placeholder`) is never journaled: its empty book is no
            // account's state, and the account's own waits in `awaiting_engines` (decision 0305, ruling 3).
            if self.is_retired(i + 1)
                && (is_placeholder_engine(i + 1, e)
                    || self.hot.extra_engines[i + 1..]
                        .iter()
                        .any(|(_, later)| later.route_key == e.route_key && !later.stand_in))
            {
                continue;
            }
            let ended = ends(i + 1);
            let mut snap = e.journal_snapshot_unsorted(ended);
            if self.hot.orders.len() != 0 {
                kept.extend(e.journal_kept_keys(ended));
            }
            snap.trading_state = self.journaled_trading_state(i + 1);
            floors.push((i, snap.fill_floor_ms));
            engines.push(snap);
            Self::note_left_out(e, ended, now_ms, &mut left_out);
        }
        for (i, floor) in floors {
            self.hot.extra_engines[i].1.account.adopt_fill_floor(floor);
        }
        let (order_client_id_session, order_client_id_sequence) =
            self.hot.order_client_id_gen.state();
        // `arm_sequence` rides the Snapshot next to `order_client_id_sequence`, mirroring it exactly: both are the id
        // counters a restart must resume, and the Snapshot is the ONE restore base — a value derived
        // from the surviving record set instead (the pre-v7 shape) is prune-UNSAFE, because
        // `prune_before_latest_snap` moves whole early segments out from under the count.
        let arm_sequence = self.cold.arm_sequence;
        // The resting conditional BOOKS ride the Snapshot too, the only durable home
        // for a trailing arm's CURRENT ratcheted extreme (it moves on non-journaled market data,
        // so neither the write-ahead ARM `Command` nor the `OrderEmulationArmed` seed record can carry
        // it). Captured in fire order (books map insertion order, then each book's). O(arms) at
        // snapshot cadence, zero cost on the per-message fold. Deliberately NOT folded into
        // `hash` (which stays `state_hash(&engines)`): book contents move fenced state only
        // through a FIRE, and every fire has its own write-ahead record — see `crate::replay`.
        let mut conditionals: Vec<vike_journal::JournalSnapshotOrderEmulationArm> = Vec::new();
        for (key, book) in &self.cold.emulated.order_emulation_arms {
            for (arm_id, o) in book.iter() {
                let route = self.cold.emulated.cond_engine.get(arm_id);
                // A plain stop or trailing stop keeps its bytes; any other arm goes under
                // `kind_terms`, which an older build skips instead of arming a plain stop.
                let mut terms = vike_journal::OrderEmulationRecord::of_arm(
                    key.venue,
                    key.symbol,
                    &o.order,
                    o.trigger_by,
                    // An operator's core-held reduce-only stop: the flag lives on the arm's
                    // side record (`OrderEmulationArmRoute`), not in the gated book, so a restart gets it back.
                    route.is_some_and(|a| a.reduce_only),
                );
                // …and the explicit id the operator armed it under, so a restart keeps the tie (`None`: no key).
                terms.order_client_id = route.and_then(|a| a.named);
                conditionals.push(vike_journal::JournalSnapshotOrderEmulationArm {
                    // the arm by its key: the journal writes it as its text's bytes
                    arm_id,
                    terms,
                    // WHICH ACCOUNT the arm fires onto (journal v17), so a restart re-routes a
                    // restored stop to its own book. Only where it is ambiguous — two engines of
                    // one exchange — so a single-account core's Snapshot bytes do not move; per arm,
                    // at snapshot cadence.
                    route_key: if self.rare & RARE_MULTI_ACCOUNT != 0 {
                        route.map(|a| self.account_key(a.engine))
                    } else {
                        None
                    },
                    // WHO armed it (decision 0304): a boot that reads from this `Snapshot` on books
                    // its fire into that mount. `None` for an operator's arm, so its bytes do not move.
                    mount_id: route.and_then(|a| a.mount).and_then(|m| self.hot.mount_ids.get(m)),
                });
            }
        }
        // …and the arms held for an account that waits for its venue, as the journal gave them (`late_join.rs`): the
        // next boot holds them again, or re-arms them when the account runs. Empty on a core whose accounts all run.
        conditionals.extend(self.cold.awaiting.arms.iter().cloned());
        // Live-runtime OTO/OCO: the resting contingency book rides the Snapshot too — the ONLY durable
        // home for a HELD exit (a leg the runtime is keeping off the venue until its parent fills;
        // an ACTIVE leg is already in `engines` via the registry). Captured in the book's own
        // insertion order (arm/cancel iteration order); each held leg carries its resolved request
        // so a restart can re-submit it. O(legs) at snapshot cadence, nothing on the per-message
        // fold. NOT folded into `hash` (same fence argument as the conditionals above): the book
        // moves fenced state only through a fill that releases/cancels, and that fill is itself a
        // journaled `Command` event replay re-folds through the re-seeded book — see `crate::replay`.
        let legs = self.cold.contingency.snapshot();
        // each leg's KEY, beside its row: the ownership rows below ask by it, as they ask the engines' rows. Not by its
        // number: a row names no engine, so an id two engines hold gets none (the boot would give it to the first
        // engine that numbers it, which may not be this leg's).
        kept.extend(legs.iter().map(|l| self.key_of_leg(l.order_client_id)));
        let contingencies: Vec<vike_journal::JournalSnapshotContingency> = legs
            .into_iter()
            // each leg by its order client id's key, filed beside its number (the writer writes a key as its text)
            .map(|l| vike_journal::JournalSnapshotContingency {
                held_request: self.cold.held_orders.get(l.order_client_id).cloned(),
                order_client_id: self.key_of_leg(l.order_client_id),
                parent: l.parent.map(|p| self.key_of_leg(p)),
                linked: l.linked.iter().map(|&s| self.key_of_leg(s)).collect(),
                active: l.active,
                contingency_type: l.kind,
            })
            .collect();
        // Multi-mount durability: the per-mount ATTRIBUTION ledgers ride the Snapshot too, the
        // only durable home they have. Attribution is deliberately not part of `Account`
        // (which is parity-gated and wire-pinned), so nothing in `engines` carries it, and without
        // this a restart resumed every mount ledger at zero while `Account.realized_pnl` kept the
        // same PnL — mount sums silently stopped equalling the account total. One row per mount slot,
        // keyed by `mount_id` so a re-ordered mount list restores onto the right mounts. O(mounts) at
        // snapshot cadence, nothing on the per-message fold; NOT folded into `hash` (the ledger is a
        // read-only view, exactly like the two books above).
        // LIVE slots only: a runtime-UNMOUNTED slot is a tombstone whose id may
        // be re-mounted onto a fresh slot later in the same session — capturing both would write
        // two rows under one `mount_id`, and the restore's first-match fold would seed the NEW
        // mount with the DEAD strategy's ledger. A tombstone that holds a position is a stopped
        // strategy's PARKED share, carried under its id by `carried_mount_rows` (decision 0113's
        // verdict 5), never as a live slot's row.
        let files = &self.hot.config.mount_strategy_files;
        let mut mount_attribute: Vec<vike_journal::JournalSnapshotMountAttribution> = self
            .hot
            .mount_ids
            .slots()
            .iter()
            .zip(self.hot.mount_attribution.iter())
            .zip(self.hot.mounts.iter())
            .zip(self.hot.mount_latched.iter())
            .zip(self.cold.mount_loss_base.iter())
            .zip(self.hot.mount_policy.iter())
            .filter(|((((_, slot), _), _), _)| slot.is_some())
            .flat_map(|(((((&mount_id, a), slot), &latched), &loss_base), policy)| {
                // The mount's strategy code rides its own row (additive, `None` writes no key), so the journal
                // alone names the strategy its ids carry.
                let order_client_id_code = slot.as_ref().and_then(|m| m.order_client_id_code);
                // A leg's row carries its key (additive, a mount's own row writes none). Written BEFORE the own
                // row: a build from before the key reads each row as the whole ledger, last one wins.
                let legs =
                    a.legs.iter().map(move |leg| vike_journal::JournalSnapshotMountAttribution {
                        mount_id,
                        size: leg.attr.size,
                        average_price: leg.attr.average_price,
                        realized_pnl: leg.attr.realized_pnl,
                        commissions_paid: leg.attr.commissions_paid,
                        // the key itself, written as its words: the bytes they always were
                        venue: Some(leg.key.venue),
                        symbol: Some(leg.key.symbol),
                        account: leg.account,
                        ..Default::default()
                    });
                legs.chain(std::iter::once(vike_journal::JournalSnapshotMountAttribution {
                    mount_id,
                    size: a.size,
                    average_price: a.average_price,
                    realized_pnl: a.realized_pnl,
                    commissions_paid: a.commissions_paid,
                    // The per-mount budget latch rides the Snapshot (additive, `false` writes no key), so a restart
                    // puts a spent latch back (`assemble_core`); one bool per live mount at snapshot cadence.
                    latched,
                    // …and so does the loss budget's base after an operator's un-latch (additive, zero writes no
                    // key, decision 0239): without it the restart judges the whole history again.
                    loss_base,
                    // …and so does a stop by the not-active policy (additive, `false` writes no key, decision 0305):
                    // only an operator's resume runs the mount again, a deploy does not.
                    stopped: policy.stopped,
                    venue: None,
                    symbol: None,
                    account: None,
                    order_client_id_code,
                    // …and the strategy file it runs (additive, `None` writes no key), so a `Snapshot` still says
                    // which file traded after the prune took its `StrategyFileMounted` record.
                    strategy_file: files.get(&mount_id).cloned(),
                    // …and the operator's stop (additive, `false` writes no key): a closing mount's, or a profile
                    // mount's the boot mounted stopped for it, until his resume (`ParkedMount::unmounted`).
                    unmounted: self.cold.parked_mounts.get(mount_id).is_some_and(|p| p.unmounted),
                    // a live slot's own row is no park (`carried_mount_rows` writes a parked share's)
                    parked: false,
                }))
            })
            .collect();
        // …and the stops and latches of the mounts that are not live, carried until they return (`mount_policy.rs`).
        mount_attribute.extend(self.carried_mount_rows());
        // Journal v18: each gateway ring's resume point rides the Snapshot too — an account quiet since
        // the last Snapshot has no `GatewayEvent` left in the tail the prune keeps, so this is the only
        // place its cursor survives. O(gateway accounts) at snapshot cadence, and EMPTY (so no key
        // on the wire and no allocation worth the name) on a box with no gateway.
        let gateway_cursors = self.cold.gateway_cursors.clone();
        // The orders held for their release ride the Snapshot too: they are in no registry and at no venue,
        // so this is their only durable home (`held_release.rs`). Empty, so no key, while none is held.
        let held_releases: Vec<vike_journal::OrderHeldRelease> =
            self.cold.held_releases.values().cloned().collect();
        // The working emulated orders ride the Snapshot too (`emulated.rs`): their only durable home. Empty,
        // so no key, while none is worked.
        let emulated = self.emulated_snap();
        // Every mount's closed-trade ledger rides the Snapshot too (`closed_trades.rs`'s "A restart"): how far the
        // archive holds its rows on disk, the rows after that and its lots; a restart reads the archive, adds
        // these and books the tail's fills on them. Empty, so no key, on a mount-less core. O(lots + unsynced
        // rows) at snapshot cadence, never on the per-message fold.
        let closed_trades = self.closed_trades_for_snap();
        // …and every explicit id a core-held stop was armed under (`OrderEmulationBook::spent_order_client_ids`, which
        // no registry holds): a replay core from this `Snapshot` refuses them as this process does, whether their stop
        // still rests or not. All of them, whatever their age: the process never forgets one either.
        left_out.extend(self.cold.emulated.spent_order_client_ids.iter().map(|(id, &at)| (id, at)));
        // The late-retry memory this boot was handed, and the ids of the ended orders the engines left out (empty, so
        // no key, on a core given none that left none out).
        let recent_order_client_ids = if left_out.is_empty() {
            self.cold.recent_order_client_ids.carried().to_vec()
        } else {
            self.cold.recent_order_client_ids.carried_with(left_out)
        };
        // WHO OWNS each order this `Snapshot` holds (decision 0304): a boot reads from it on, so a mount's order minted
        // below it is its mount's by this row, not by the `MintedSubmit` the boot no longer reads. O(registry) at
        // snapshot cadence; empty, so no key, on a mount-less core.
        // Each row asked by the key its order was kept under (`kept`: the engines' rows, then the book's legs, in the
        // rows' order), and written by it.
        let order_client_id_mounts: Vec<(OrderIdKey, MountId)> = if self.hot.orders.len() == 0 {
            Vec::new()
        } else {
            kept.iter()
                .filter_map(|&key| {
                    let slot = self.mount_of_key_on(None, key)?;
                    Some((key, self.hot.mount_ids.get(slot)?))
                })
                .collect()
        };
        let books = vike_journal::JournalSnapshotBooks {
            order_emulation_arms: conditionals,
            contingencies,
            mount_attribution: mount_attribute,
            gateway_cursors,
            held_releases,
            recent_order_client_ids,
            emulated,
            closed_trades,
            // The books of the accounts that wait for their venue (`late_join.rs`): empty, so no key, on a core
            // whose accounts all run.
            awaiting_engines: self.cold.awaiting.engines.clone(),
            order_client_id_mounts,
            // The sessions a late fill may still name (decision 0304): the boot's replay cores hold them. Empty, so no
            // key, on a core with no past session.
            order_client_id_past_sessions: self.hot.config.order_client_id_past_sessions.clone(),
            // The rebalances in flight, each with its law's saved state (`rebalance.rs`): between two `Snapshot`s their
            // journaled steps move them, and this is their home past a prune. Empty, so no key, while none is worked.
            rebalances: self.rebalance_snap(),
            // Each mount's profit-and-loss peak of the account rules' drawdown cut (`broker_drain.rs`'s
            // `note_mount_pnl_peak`): a restart restores it, so it never relaxes the cut. Empty, so no key, on a core with
            // no such rule. A slot a dead mount left is not carried (its id names no live slot).
            mount_pnl_peaks: self.mount_pnl_peaks_for_snap(),
            // What each flatten's close still out took (`cold/closes.rs`): a restart keeps it until the close
            // ends. Empty, so no key, while none is out.
            takes: self.takes_for_snap(),
            // The cancel-first modifies whose cancel is out and whose replacement is not placed (`apply/modify.rs`):
            // in no registry and at no venue, so this is the replacement's only home past a restart. Empty, so no key,
            // while none waits.
            modifies: self.modify_snap(),
        };
        let j = self.cold.journal.get_mut().expect("early return above when journal is None");
        // ⚠ HANDED OVER, not written (decision 0279, amended 2026-11-19): the parts move to the journal's write
        // thread, which computes `state_hash(&engines)` (the determinism fence), the msgpack and the frame check;
        // this thread frames the payload at its next append or before it parks
        // (`vike_journal::Journal::append_snap_deferred`), at this record's sequence and place, and that framing asks
        // the sync thread for the checkpoint (NOT `j.flush()` — see this function's doc: the `msync` happens on the
        // syncer, which this thread never joins). Durability is unchanged in every case that matters: a process
        // crash before the framing loses this `Snapshot` (decision 0279's accepted window for a non-order record; the
        // restore reads the one before it and a longer tail), and a CLEAN stop still forces it: `CoreThread::run`
        // drops `self` — journal included — inside the th-core thread, and `Journal::drop` frames it and then JOINS
        // the syncer after its final whole-segment `msync`, so `CoreHandle::shutdown_and_join` still returns only
        // once the checkpoint is on disk.
        j.append_snap_deferred(
            now_ms,
            engines,
            order_client_id_session,
            (order_client_id_sequence, arm_sequence),
            books,
        )
        .expect("journal snap");
        self.cold.journaled_since_snap = 0;
    }

    /// [`Self::write_snap`] at the END of a message's fold, once the fills and order events it buffered reached their
    /// mounts (`dispatch_applied_fills`, the drain `handle` runs right after `dispatch`). A delivery is in no `Snapshot`
    /// and its cause is journaled before it, so a `Snapshot` written while one waits restores the account WITH the fill
    /// and the mount's ledger, closed trades and emulated parent WITHOUT it, for good. `dispatch`'s cadence,
    /// `reconcile_reports`, `confirm_reconcile`, `drop_pending_modifies_of` and the boundary's mount snapshot
    /// (`boundary_with`, `RARE_MOUNT_SNAP_DUE`) call it. Not a client pump ([`Self::maybe_cadence_snap`]: a drain there
    /// can run inside a delivery and reorder `on_fill`), the boot (no mount has run) or the exit (it drained).
    ///
    /// How often: at `dispatch`'s snapshot cadence (once per `snapshot_every` journaled records) and at the rare
    /// writes that call it by name; never per message otherwise.
    pub(crate) fn write_snap_after_delivery(&mut self, now_ms: i64) {
        if self.cold.journal.is_none() {
            return;
        }
        self.dispatch_applied_fills();
        self.write_snap(now_ms);
    }

    /// Push `(order client id, created_ms)` of each ENDED order `e`'s `Snapshot` leaves out (`journal_left_out`,
    /// `ended` its boot's chain records) and was created within the late-retry window of `now_ms`
    /// (`RECENT_ORDER_CLIENT_ID_WINDOW_MS`, the span the boot keeps of the memory): the id a retry must still be
    /// refused under after a restart, which the engine registry carried before the `Snapshot` was bounded. An order
    /// with no `created_ms` (rebuilt from a venue report) counts at `now_ms`, as the boot counts it.
    ///
    /// How often: once per engine a `Snapshot` carries ([`Self::write_snap`]).
    fn note_left_out(
        e: &Engine<C>,
        ended: &[(OrderIdKey, vike_model::OrderRecord)],
        now_ms: i64,
        left_out: &mut Vec<(OrderIdKey, i64)>,
    ) {
        let floor = now_ms.saturating_sub(
            crate::runtime::recent_order_client_ids::RECENT_ORDER_CLIENT_ID_WINDOW_MS,
        );
        left_out.extend(
            e.journal_left_out(ended)
                .map(|(order_client_id, o)| (order_client_id, o.created_ms.unwrap_or(now_ms)))
                .filter(|&(_, at)| at >= floor),
        );
    }
}
