//! COLD: the core thread's drain loop (`CoreThread::run`), which only a live core enters (the publish cadence,
//! `last_pub`, a wall-clock read, stays in it), and the rare code of the role whose backtest path is
//! `crates/vike-core/src/runtime/hot/run_loop.rs`: `run`'s start (`arm_start_timers`) and its end (`teardown`), methods
//! of their own so the history stepper (`crate::history`) runs the same two; the guard of the boundary's work
//! (`run_guarded`) and a guard's panic arm (`fold_panicked`, `panic_words`); the boundary's block for the orders the
//! core works (`drive_worked_orders`); and the loop's idle waits (`settle_snapshot_while_idle`, `wait_for_due` and its
//! answer `DueWait`).

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// How often: called once per live core, and its loop turns once per drained batch of messages (per message on a
    /// sporadic feed); never on a history core.
    pub(crate) fn run(mut self, mut rx: mpsc::Receiver<Ingest>) {
        self.arm_start_timers();
        // No tell before the first message (decision 0305): a mount's first one runs inside the first dispatch, before
        // its first hook or order event (`tell_status_if_due`), or at the first boundary, each after the core has read
        // its clock, so an order sent from it is stamped now and never at 0, and no extra clock read is taken (a
        // replay core's reads are records' stamps).
        let mut last_pub = Instant::now()
            .checked_sub(self.hot.config.snapshot_interval)
            .unwrap_or_else(Instant::now); // publish ASAP
        // The idle wait's waker while a publish is due later (`wait_for_due`): made on its first use.
        let mut due_waker: Option<std::task::Waker> = None;
        // How long after `last_pub` a published figure flips on the clock alone (`clock_flags_due_in`).
        let mut flags_in: Option<Duration> = None;
        'outer: loop {
            // Never block with dirty state unpublished — this also covers the batch-max
            // boundary case (a burst of exactly batch_max messages then silence would
            // otherwise strand the final state until the next message).
            let first =
                match rx.try_recv() {
                    Ok(msg) => msg,
                    Err(mpsc::error::TryRecvError::Empty) => {
                        // leftover on_fill / on_order_event deliveries beyond the per-message round cap
                        // must not strand on a quiet feed — drain (guarded, like handle()) before parking
                        if !self.hot.engine.applied_fills.is_empty()
                            || !self.hot.engine.order_events.is_empty()
                            || self.hot.extra_engines.iter().any(|(_, e)| {
                                !e.applied_fills.is_empty() || !e.order_events.is_empty()
                            })
                        {
                            if let Err(payload) =
                                catch_unwind(AssertUnwindSafe(|| self.dispatch_applied_fills()))
                            {
                                self.fold_panicked(payload);
                            }
                            self.drain_delivered();
                        }
                        // A fence the journal could not answer within its bound (`journal_send_fence`): HALT before
                        // the publish, so the state it shows is the halt. One relaxed load, never per message.
                        if self.hot.journal_refused.load(Ordering::Relaxed) {
                            self.run_guarded(Self::halt_for_unwritable_journal);
                        }
                        // Anything but a price publishes at once; prices alone on the cadence (owner «do», 2026-12-16); a
                        // figure that flips on the clock alone once the clock, read anew, has reached it.
                        let flags_due = flags_in.is_some_and(|after| last_pub.elapsed() >= after)
                            && self.clock_flag_flipped(&mut flags_in, last_pub);
                        if self.hot.dirty
                            || flags_due
                            || (self.hot.prices_moved
                                && last_pub.elapsed() >= self.hot.config.snapshot_interval)
                        {
                            self.publish_guarded();
                            last_pub = Instant::now();
                            flags_in = self.clock_flags_due_in();
                        }
                        // A cadence `Snapshot` the journal's write thread encodes
                        // (`vike_journal::Journal::append_snap_deferred`) is framed before the core parks, so a quiet core
                        // leaves none unwritten. The core waits for the encode here only while NO message waits: the
                        // first one to arrive is handled at once and the `Snapshot` left for its append to settle. One
                        // bool read when none is pending, never per message.
                        let arrived = self.settle_snapshot_while_idle(&mut rx);
                        // A publish due later (prices on their cadence, a clock flag) waits for the next message or for
                        // it, whichever comes first; with none due the core parks until a message.
                        let price_in =
                            self.hot.prices_moved.then_some(self.hot.config.snapshot_interval);
                        let due_in = match (price_in, flags_in) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        };
                        match (arrived, due_in) {
                            (Some(msg), _) => msg,
                            (None, Some(after)) => {
                                match wait_for_due(&mut due_waker, &mut rx, last_pub, after) {
                                    DueWait::Message(msg) => msg,
                                    DueWait::Closed => break,
                                    // it has run since the last publish: the idle check above publishes
                                    DueWait::Due => continue,
                                }
                            }
                            (None, None) => match rx.blocking_recv() {
                                Some(msg) => msg,
                                None => break, // every sender dropped -> clean exit
                            },
                        }
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => break,
                };
            if self.handle(first).is_break() {
                break 'outer;
            }
            // opportunistic bounded drain (keeps per-wakeup latency bounded)
            for _ in 1..self.hot.config.batch_max {
                match rx.try_recv() {
                    Ok(msg) => {
                        if self.handle(msg).is_break() {
                            break 'outer;
                        }
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => break 'outer,
                }
            }
            self.boundary();
            // interval-coalesced publish while busy (idle publish happens above)
            if (self.hot.dirty || self.hot.prices_moved)
                && last_pub.elapsed() >= self.hot.config.snapshot_interval
            {
                self.publish_guarded();
                last_pub = Instant::now();
                flags_in = self.clock_flags_due_in();
            }
        }
        self.teardown();
    }

    /// Arm the boundary timer wheel BEFORE the first message, off the hot path: [`Self::run`]'s start and the history
    /// stepper's (`crate::history::CoreStepper::new`).
    ///
    /// How often: once per core, before its first message.
    pub(crate) fn arm_start_timers(&mut self) {
        // Gated on a timer source being configured, so that with none (the default) NO clock read happens here: the
        // wheel stays empty, the boundary advance is skipped by one test of the word (`RARE_TIMERS`), and the fold path
        // (and, critically, the per-message clock-read COUNT that replay/harness clocks depend on for deterministic
        // `now_ms`) is that of a core with no wheel.
        if self.hot.config.submit_ack_timeout.is_some()
            || self.hot.config.deadman.is_some()
            || self.hot.config.link_deadman.is_some()
            || self.hot.config.price_only.is_some()
            || self.hot.config.gtd_sweep.is_some()
            || self.hot.config.portfolio_snapshot_interval.is_some()
            || self.hot.config.inflight_confirm.is_some()
            || self.any_exposure_partner()
        {
            self.arm_boundary_timers(self.hot.config.clock.now_ms());
        }
    }

    /// The end of a core's life: the last fold, the client detach, the exit `Snapshot` and the final publish.
    /// [`Self::run`]'s end and the history stepper's (`crate::history::CoreStepper::finish`).
    ///
    /// How often: once per core, at its end.
    pub(crate) fn teardown(&mut self) {
        // Symmetric teardown + final snapshot so the GUI sees terminal state. Guarded:
        // a panicking client detach must still leave a published fault, not a dead cell.
        if catch_unwind(AssertUnwindSafe(|| {
            self.drain_market(); // fold any tick stranded behind Shutdown in the queue
            // a moment still waiting goes now, said as a timeout: its bars came, nothing is gained by dropping them
            if self.rare & RARE_OPEN_MOMENTS != 0 {
                self.release_open_moments_at_shutdown();
            }
            self.dispatch_applied_fills(); // pending on_fill deliveries while the client is attached
            // OPT-IN SHUTDOWN POLICY, and it must run HERE — this is the last instant at which the
            // core still owns live engines AND the client is still attached, so it is the only
            // point a cancel can still reach the venue. Everything after this guard is teardown:
            // phase one below raises every client's stop flag and phase two `shutdown()`s them,
            // and the same sweep fired into a client whose flag is already up would go nowhere.
            // OFF by default: one bool read.
            if self.hot.config.cancel_orders_on_shutdown {
                self.cancel_resting_on_shutdown();
            }
            // TWO PHASES, and the split is the whole cost model — the exec-plane twin of
            // `crates/vike-recorder/src/runtime.rs`'s `stop_all`, whose doc argues the same finding
            // one plane over.
            //
            // `Engine::shutdown` detaches the venue client, and a venue's detach JOINS its
            // user-data pump — a thread that learns it should stop on its next stop-flag poll
            // (`crates/vike-bridge-core/src/websocket_session/user.rs`'s `USER_DATA_POLL` is 1s, and the recv loop
            // in `vike_bridge_core::websocket_session::user::run_user` re-checks the flag only on that
            // cadence). A one-loop teardown (detach and join, one engine at a time) therefore costs ONE wind-down PER
            // ENGINE, serially: a twelve-venue mount pays about twelve of them while a service-managed stop is already
            // counting against its unit's `TimeoutStopSec=`.
            //
            // PHASE 1 — raise every flag, join nothing. This must complete for EVERY engine before
            // the first `shutdown()` below, or the parallelism it exists for is given back one
            // venue at a time. `begin_shutdown` forwards to `ExecutionClient::begin_detach`, a default no-op, so this
            // loop is free on a client that does not override it.
            self.hot.engine.begin_shutdown();
            for (_, e) in self.hot.extra_engines.iter_mut() {
                e.begin_shutdown();
            }
            // PHASE 2: the detaches, now joining threads that have all been winding down since phase one, which touched
            // no engine state.
            //
            // ⚠ It does NOT race the venue events phase one stops sooner. The fold loop has already
            // broken by the time we get here, and nothing in this teardown drains the venue ingest
            // lane — `drain_market` above drains MARKET data and `pump_client` below polls
            // IN-PROCESS clients only.
            self.hot.engine.shutdown();
            for (_, e) in self.hot.extra_engines.iter_mut() {
                e.shutdown();
            }
            self.pump_client();
            self.dispatch_applied_fills(); // fills the final pump surfaced
            self.drain_delivered();
        }))
        .is_err()
        {
            self.teardown_panicked();
        }
        // The strategies' repeated gate denials counted and not said yet, whatever their window (`denial_streaks.rs`).
        self.say_denial_logs();
        // Final Snapshot on exit — Shutdown, senders-dropped, and disconnect all funnel here. This
        // always-present tail Snapshot is what a clean restart restores from (replay is latest-Snapshot-
        // wins). `engine.shutdown()` above only detaches the client (OMS state is unchanged), so
        // this captures the fully-folded terminal state.
        if self.cold.journal.is_some() {
            // The closed-trade archive's thread finishes first (joined, as the core's drop would), so the exit
            // Snapshot carries only the rows a failed write lost (`closed_trades.rs`'s "A restart").
            if let Some(archive) = self.cold.closed_archive.get_mut() {
                archive.close();
            }
            let now = self.hot.config.clock.now_ms();
            // The one `Snapshot` nothing replays after: it states a journal fence halt's priors (`write_exit_snap`).
            self.write_exit_snap(now);
        }
        // Best-effort save of each live mount's durable-state sidecar on a clean shutdown: the SAME per-mount loop the
        // periodic `TimerKind::StateSave` fire uses (`save_all_strategy_state`, whose doc has the guard: `catch_unwind`
        // per mount, indexed so a panicked mount cannot shift the `mount_ids` alignment, write failures logged and
        // swallowed). `None` `state_dir` (the default) skips it.
        if self.hot.config.state_dir.is_some() {
            self.save_all_strategy_state();
        }
        self.publish_final();
    }

    /// **The teardown panicked** (a client's detach, a last pump): the primary is `Halted` and the fault published, and
    /// a journal fence halt's exit `Snapshot` states that halt too (`JournalFenceHalt`), so a clean restart keeps it.
    ///
    /// How often: only when the teardown panicked: at most once per core.
    #[cold]
    pub(crate) fn teardown_panicked(&mut self) {
        self.hot.engine.trading_state = TradingState::Halted;
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            fence.raise_engine(0, TradingState::Halted);
        }
        if self.cold.fault.is_none() {
            self.cold.fault.with(&mut self.rare, |f| {
                *f = Some(super::core_thread::Fault::of(FaultCore::TeardownPanic))
            });
        }
        self.drain_poisoned();
        self.refresh_status();
    }

    /// [`Self::boundary_with`]'s block for the orders the core works while `RARE_WORKS_ORDERS` says it works
    /// one: on a history core the orders held for their release first (`held_release.rs`'s `release_due`, where a live
    /// core's release timer runs it, earlier in the same boundary), what the flatten closes that ended took
    /// (`cold/closes.rs`'s `settle_takes`, so what it puts back is worked this pass), the emulated orders' laws, then
    /// the rebalances', each under the panic policy on its own, the clock read once and only while a book holds one
    /// (never on a replay core); then whether any still does. Cold: a pass while one is worked, and the one pass after
    /// the last ended.
    ///
    /// How often: once per boundary pass while `RARE_WORKS_ORDERS` is set; never on a core that works no order.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn drive_worked_orders(&mut self) {
        let closes = !self.cold.takes.is_empty();
        let rebalances = !self.cold.rebalances.is_empty();
        let releases = self.history_holds_releases();
        if (closes || self.rare & RARE_EMULATED_WORKING != 0 || rebalances || releases)
            && !self.hot.config.replay_core
        {
            let now = self.hot.config.clock.now_ms();
            if releases {
                self.run_guarded(|core| core.release_due(now));
            }
            if closes {
                self.run_guarded(|core| core.settle_takes(now));
            }
            if self.rare & RARE_EMULATED_WORKING != 0 {
                self.run_guarded(|core| core.drive_emulated(now));
            }
            if rebalances {
                self.run_guarded(|core| core.drive_rebalances(None, now));
            }
        }
        let works = !(self.rare & RARE_EMULATED_WORKING == 0
            && self.cold.rebalances.is_empty()
            && self.cold.takes.is_empty()
            && !self.history_holds_releases());
        set_rare_flag(&mut self.rare, RARE_WORKS_ORDERS, works);
    }

    /// Whether this is a HISTORY core holding an order for its release, which it works at every boundary of its run
    /// (`held_release.rs`'s `arm_release_timer` arms no timer there).
    ///
    /// How often: twice per [`Self::drive_worked_orders`] pass.
    fn history_holds_releases(&self) -> bool {
        self.rare & RARE_HELD_RELEASES != 0 && self.cold.history_rejections.is_some()
    }

    /// Run `work` under [`Self::handle`]'s panic policy: a panic enters the safe state (`enter_safe_state`, which
    /// pulls the book once per core life) and the bus keeps nothing it was folding. Every block of [`Self::run`]'s
    /// drain-loop boundary runs under it, each on its own so one that panics at every pass does not starve the
    /// others, and so does each timer arm of `drive_due_timers`: unguarded, an unwind there ended the `th-core`
    /// thread with nothing halted or cancelled and a snapshot still reading healthy.
    ///
    /// How often: once per boundary block that has work and per timer arm that fires (and a waiting rebalance's turn
    /// after a strategy's reply); never per message otherwise.
    pub(crate) fn run_guarded(&mut self, work: impl FnOnce(&mut Self)) {
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| work(self))) {
            self.fold_panicked(payload);
        }
    }

    /// A guard's panic arm ([`Self::fold_guarded`], [`Self::run_guarded`], [`Self::run`]'s idle drain): the safe
    /// state entered with the panic's words (`enter_safe_state`), then what the bus was folding salvaged
    /// (`drain_poisoned`). A hook's panic leaves its slot empty: its share is then parked (`shares_parked_recompute`).
    /// Out of the line of every guard: the arm is a landing pad copied into each `inline(always)` copy of
    /// `fold_guarded`. How often: only when a fold or a boundary block panics.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fold_panicked(&mut self, payload: Box<dyn std::any::Any + Send>) {
        self.enter_safe_state(panic_words(payload));
        self.drain_poisoned();
        self.shares_parked_recompute();
    }

    /// The idle point's half of a cadence `Snapshot` the journal's write thread encodes (decision 0279's amendment
    /// of 2026-11-19): frame it once it is encoded, waiting for the encode only while no message waits. Returns the
    /// message that arrived first, if one did (the `Snapshot` is then left pending: that message's append settles
    /// it). Past [`IDLE_SNAPSHOT_WAIT`] with the job still untaken it encodes it here and returns. A failure loses
    /// that one `Snapshot` (the restore reads the one before it), said once, a fault transition.
    ///
    /// How often: once per idle point of a live core (each time its channel is found empty), returning at its first
    /// tests while no journal or no `Snapshot` is pending; never on a history core.
    fn settle_snapshot_while_idle(&mut self, rx: &mut mpsc::Receiver<Ingest>) -> Option<Ingest> {
        let journal = self.cold.journal.get_mut()?;
        let mut spins: u32 = 0;
        let mut waiting_since: Option<Instant> = None;
        let mut waited_out = false;
        while journal.snapshot_pending() {
            let settled = if waited_out {
                journal.settle_snapshot_unless_encoding()
            } else {
                journal.settle_pending_snapshot()
            };
            if let Err(e) = settled {
                tracing::error!(target: "vike_core::core", error = %e, "journal: a cadence Snapshot was not written");
                return None;
            }
            if !journal.snapshot_pending() {
                break;
            }
            match rx.try_recv() {
                Ok(msg) => return Some(msg),
                Err(mpsc::error::TryRecvError::Disconnected) => return None,
                Err(mpsc::error::TryRecvError::Empty) => {}
            }
            std::hint::spin_loop();
            spins = spins.wrapping_add(1);
            // The write thread may share this CPU: it must get it.
            if spins.is_multiple_of(4096) {
                std::thread::yield_now();
                // Past the wait the core encodes it itself rather than park: a write thread retrying a failed
                // hand-off (a full disk) never takes it up, and parking would leave it unframed on a quiet core and
                // hand its encode to the next message; here it is the old cost, paid while idle, at its sequence.
                waited_out =
                    waiting_since.get_or_insert_with(Instant::now).elapsed() >= IDLE_SNAPSHOT_WAIT;
            }
        }
        None
    }
}

/// What the idle core's wait for a publish due later answered ([`wait_for_due`]).
enum DueWait {
    /// A message came first: the core folds it, the publish still due.
    Message(Ingest),
    /// It is due: the idle check publishes.
    Due,
    /// Every sender dropped: the clean exit.
    Closed,
}

/// **The idle core's wait while a publish is due later** (prices on their cadence, `CoreHot::prices_moved`; a
/// figure that flips on the clock alone, `CoreThread::clock_flags_due_in`): the next message or `after` since
/// `last_pub`, the last publish, whichever comes first, so the last price of a burst and a clock flag are published at
/// most one cadence after they come due. No runtime and no thread: the channel is polled with a waker that unparks this
/// thread (`waker`, made on the first wait), and the thread parks until the deadline in between, so a message wakes it
/// as `blocking_recv` would. `Due` only once `last_pub.elapsed() >= after`.
///
/// How often: once per idle wait of a live core while a publish is due later; never while none is due (the core
/// parks in `blocking_recv`) and never on a history core.
fn wait_for_due(
    waker: &mut Option<std::task::Waker>,
    rx: &mut mpsc::Receiver<Ingest>,
    last_pub: Instant,
    after: Duration,
) -> DueWait {
    let waker = waker
        .get_or_insert_with(|| std::task::Waker::from(Arc::new(Unpark(std::thread::current()))));
    let mut cx = std::task::Context::from_waker(waker);
    loop {
        match rx.poll_recv(&mut cx) {
            std::task::Poll::Ready(Some(msg)) => return DueWait::Message(msg),
            std::task::Poll::Ready(None) => return DueWait::Closed,
            std::task::Poll::Pending => {}
        }
        // a send between the poll and the park unparks first: the park returns at once
        match after.checked_sub(last_pub.elapsed()) {
            Some(left) if !left.is_zero() => std::thread::park_timeout(left),
            _ => return DueWait::Due,
        }
    }
}

/// [`wait_for_due`]'s waker: a message on the channel unparks the core's thread.
struct Unpark(std::thread::Thread);

impl std::task::Wake for Unpark {
    /// How often: when the channel wakes `wait_for_due`'s waker: a message sent after an idle wait registered it.
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    /// How often: as `wake`.
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// How long the idle core waits for the journal's write thread to take a cadence `Snapshot`'s encode up before it
/// encodes it itself ([`CoreThread::settle_snapshot_while_idle`]): one write tick, the write thread's retry period.
const IDLE_SNAPSHOT_WAIT: Duration = Duration::from_millis(1);

/// A caught panic's words, owned, for `CoreThread::enter_safe_state`, the payload dropped here: out of the line of
/// every guard that catches one (`CoreThread::fold_guarded` folds each message and quote), whose copy of the words,
/// inlined there, moved how the fold's registers fell with how other crates' edits partitioned the code: +2 instr
/// a quote and +1 a bar on the message runs, 2 fewer than main's out of line (F0 2026-12-10).
///
/// How often: only when a fold or a boundary block panicked (`CoreThread::fold_panicked`).
#[cold]
#[inline(never)]
fn panic_words(payload: Box<dyn std::any::Any + Send>) -> String {
    payload_text(&*payload).to_owned()
}
