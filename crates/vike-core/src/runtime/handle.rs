//! `CoreHandle` + `CommandSink` — the operator/GUI-facing side of the core — split out of the runtime fold module (behavior byte-identical; the
//! block moved verbatim). `use super::*` re-exports the parent runtime module's full
//! import set + items, so nothing about resolution changes.

use super::*;

/// Owner handle: command entry, event/market senders, the snapshot cell, join.
pub struct CoreHandle {
    /// The ingest lane. Public ONLY so `vike_tradehub_core`'s reconcile manager can take its `downgrade()` (a WEAK
    /// sender that never keeps the core alive); every other
    /// path in goes through the methods here, which count a refusal in `rejected`.
    pub ingest: mpsc::Sender<Ingest>,
    pub(crate) market: Arc<MarketConflation>,
    pub(crate) snapshot: Arc<ArcSwap<CoreSnapshot>>,
    pub(crate) rejected: Arc<AtomicU64>,
    pub(crate) join: std::thread::JoinHandle<()>,
    /// The core journal's durable watch, taken at spawn from the journal `assemble_core` opened; `None` without one.
    pub(crate) journal_durable_watch: Option<vike_journal::JournalDurableWatch>,
    /// The journal's write thread, woken by a sender of an order command ([`wake_for_order`]); `None` without one.
    pub(crate) journal_writer: Option<vike_journal::WriteFence>,
    /// The order client id session the core mints its own orders under, fixed at spawn: the tradehub's door reads
    /// it to refuse an id of the core's own space before the `Ack` (decision 0207's amendment of 2026-11-28).
    pub(crate) order_client_id_session: Arc<str>,
    /// The core's one session table (decision 0317 as amended 2026-12-02), shared with every engine's registry, by
    /// its RENDER face (the fence's P9): a host opens it to parse a gateway event's id under it
    /// ([`Self::event_sender`], [`Self::order_sessions`]).
    pub(crate) order_sessions: Arc<dyn vike_model::orders::client_id::OrderSessionsRender>,
    /// The core's bar-lane registry (`vike_execution::SeriesLanes`), shared by every [`Self::bar_sender`].
    pub(crate) bar_lanes: Arc<vike_execution::SeriesLanes>,
    /// The core's tick-lane registry (`vike_execution::TickLanes`), shared by every [`Self::tick_sender`] and the core,
    /// which files its tick rows at its numbers.
    pub(crate) tick_lanes: Arc<vike_execution::TickLanes>,
}

/// An ORDER command is about to reach the core: wake the journal's write thread now, so its wake-up runs while the
/// core wakes and decides, and the order's fence finds it awake (decision 0279's amendment of 2026-11-27). On the
/// SENDER's thread, never the fold; one futex wake when the thread is parked. Changes nothing the fence waits for.
fn wake_for_order(writer: Option<&vike_journal::WriteFence>, cmd: &Command) {
    if let (Some(writer), Command::Order(_)) = (writer, cmd) {
        writer.wake_ahead();
    }
}

impl CoreHandle {
    /// The session the core mints its own order client ids under, fixed at spawn (decision 0270's session).
    pub fn order_client_id_session(&self) -> &str {
        &self.order_client_id_session
    }

    /// **The core's one session table, by its RENDER face** (decision 0317 as amended 2026-12-02 and 2026-12-29, the
    /// fence's P9): a writer of the core's keys renders them through it, and a sender that lowers a text id into a
    /// request OPENS it on its own thread (`vike_order_sessions::OrderSessions::of_face`, a type no crate of the
    /// core's closure can name) and parses under the table it gets. The core holds no read face, so a parse in its
    /// own code has no receiver:
    ///
    /// ```compile_fail,E0599
    /// fn parse_in_core(h: &vike_core::CoreHandle) -> vike_model::orders::client_id::OrderIdKey {
    ///     h.order_sessions().parse("c1")
    /// }
    /// ```
    ///
    /// while a render through the same face compiles:
    ///
    /// ```
    /// fn render_in_core(
    ///     h: &vike_core::CoreHandle,
    ///     key: vike_model::orders::client_id::OrderIdKey,
    /// ) -> vike_model::OrderClientId {
    ///     h.order_sessions().render(key)
    /// }
    /// ```
    pub fn order_sessions(&self) -> &Arc<dyn vike_model::orders::client_id::OrderSessionsRender> {
        &self.order_sessions
    }

    /// GUI command path: `try_send`, NEVER blocks. Failure is returned AND counted.
    pub fn try_command(&self, cmd: Command) -> Result<(), CommandRejected> {
        wake_for_order(self.journal_writer.as_ref(), &cmd);
        try_push_command(&self.ingest, &self.rejected, cmd)
    }

    /// The core's venue-event lane, carrying the core's session table (`vike_execution::EventSender::sessions`): a
    /// producer keys an event's order in it on its own thread, never on the core's.
    pub fn event_sender(&self) -> EventSender {
        EventSender {
            ingest: self.ingest.clone(),
            route_key: None,
            sessions: Some(Arc::clone(&self.order_sessions)),
            lost_unread: Arc::default(),
        }
    }

    /// A narrow, cloneable [`CommandSink`] over this core's ingest lane — the command-only
    /// capability an OUT-OF-PROCESS control surface (the `vike-tradehub` control server) holds to
    /// lower a remote peer's order command into the SAME single-writer ingest lane
    /// [`Self::try_command`] feeds, WITHOUT the snapshot cell / market slot / join handle a full
    /// `CoreHandle` owns (so it can neither read state nor shut the core down).
    pub fn command_sink(&self) -> CommandSink {
        CommandSink {
            ingest: self.ingest.clone(),
            rejected: Arc::clone(&self.rejected),
            journal_writer: self.journal_writer.clone(),
            order_sessions: Arc::clone(&self.order_sessions),
        }
    }

    /// Lossless command path: `blocking_send` a [`Command`] into the same ingest lane the
    /// event/bar/tick senders feed (unlike [`Self::try_command`], which never blocks and is the
    /// GUI's path). Every command queued ahead of it still folds first; a closed lane (core
    /// already exited) is ignored, matching [`Self::shutdown_and_join`]. Used by session control
    /// and tests that need a command to be delivered losslessly.
    pub fn send_command(&self, c: Command) {
        wake_for_order(self.journal_writer.as_ref(), &c);
        // Class (b): a typed ORDER command silently lost is an order that never existed for the
        // operator. Cold path (a producer thread, never the fold), so a closed lane is announced.
        if self.ingest.blocking_send(Ingest::Command(c)).is_err() {
            tracing::warn!(
                target: "vike_core::handle",
                "send_command: core has exited, command not delivered"
            );
        }
    }

    pub fn market_sender(&self) -> MarketSender {
        MarketSender { inner: Arc::clone(&self.market), ingest: self.ingest.clone() }
    }

    /// The lossless bar lane, numbering its series in the core's one registry (`BarSender::series_no`), so every
    /// sender handed out here stamps a series with the same number.
    pub fn bar_sender(&self) -> BarSender {
        BarSender { ingest: self.ingest.clone(), lanes: Arc::clone(&self.bar_lanes) }
    }

    /// Lossless L2/tick lane for HFT feeds (quotes, trades, book updates), numbering its pairs in the core's one registry
    /// (`TickSender::pair_no`), so every sender handed out here stamps a pair with the number the core files its row at.
    pub fn tick_sender(&self) -> TickSender {
        TickSender { ingest: self.ingest.clone(), lanes: Arc::clone(&self.tick_lanes) }
    }

    /// Latest published snapshot (the GUI's per-repaint read).
    pub fn snapshot(&self) -> Arc<CoreSnapshot> {
        self.snapshot.load_full()
    }

    /// The cell itself — hand to the GUI so it needs no reference back to the handle.
    pub fn snapshot_cell(&self) -> Arc<ArcSwap<CoreSnapshot>> {
        Arc::clone(&self.snapshot)
    }

    /// How far this core's journal is durable, for a reader of its FILES on another thread (the tradehub's
    /// execution stream reads `vike_journal::read_durable_since` against it). `None` when the core runs without a
    /// journal. Read it once, off the fold: the watch reads only the sync thread's atomics and never names the core.
    pub fn journal_durable_watch(&self) -> Option<vike_journal::JournalDurableWatch> {
        self.journal_durable_watch.clone()
    }

    /// Supervisor probe: false once the core thread has exited.
    pub fn is_alive(&self) -> bool {
        !self.join.is_finished()
    }

    /// Lossless shutdown: deliver `Command::Shutdown` (blocking — must not be dropped),
    /// then join the core thread. Every queued message ahead of it is still folded.
    pub fn shutdown_and_join(self) {
        // Core already exited = already shut down; a `join` Err is a core panic its hook reported.
        let _ = self.ingest.blocking_send(Ingest::Command(Command::Shutdown));
        let _ = self.join.join();
    }
}

/// A narrow, cloneable command entry into the core: ONLY the ingest lane + the shared rejected
/// counter, handed out by [`CoreHandle::command_sink`]. It exposes exactly [`Self::try_command`] —
/// the non-blocking GUI path — and NOTHING else, so an out-of-process control surface (the
/// `vike-tradehub` control server) can submit order commands without holding — or being able to
/// misuse — the snapshot cell, the market conflation slot, or the core's join handle. `Clone` so the
/// accept loop can hand one per connection, exactly as it clones the publisher/keys.
#[derive(Clone)]
pub struct CommandSink {
    ingest: mpsc::Sender<Ingest>,
    rejected: Arc<AtomicU64>,
    /// [`CoreHandle`]'s, so an order command wakes the journal's write thread as it is sent ([`wake_for_order`]).
    journal_writer: Option<vike_journal::WriteFence>,
    /// [`CoreHandle::order_sessions`]: the table a command's text id is parsed under before it is sent, by its render
    /// face.
    order_sessions: Arc<dyn vike_model::orders::client_id::OrderSessionsRender>,
}

impl CommandSink {
    /// [`CoreHandle::order_sessions`]: the core's one session table by its render face, which a host opens to parse a
    /// command's text id under on the sender's thread.
    pub fn order_sessions(&self) -> &Arc<dyn vike_model::orders::client_id::OrderSessionsRender> {
        &self.order_sessions
    }

    /// Non-blocking command path — the SAME push as [`CoreHandle::try_command`]: `try_send` into
    /// the ingest lane, a full queue counted in the SAME `rejected` counter the snapshot surfaces
    /// (`CommandRejected::Busy`), a closed lane (core exited) `CommandRejected::Gone`. Never blocks
    /// and never panics — a per-connection server thread is never back-pressured by the core.
    pub fn try_command(&self, cmd: Command) -> Result<(), CommandRejected> {
        wake_for_order(self.journal_writer.as_ref(), &cmd);
        try_push_command(&self.ingest, &self.rejected, cmd)
    }

    /// LOSSLESS command path — the EXACT body of [`CoreHandle::send_command`]: `blocking_send` into
    /// the same ingest lane, so every command queued ahead still folds first and a full lane waits
    /// rather than dropping. A closed lane (core already exited) is `Err(CoreGone)`: the command was NOT
    /// delivered, and the caller owns telling its operator (`vike-tradehub`'s stdio loop replies with an
    /// error instead of an ack).
    ///
    /// For an OPERATOR control channel that must not lose a typed order to a momentarily full lane —
    /// `vike-tradehub`'s stdio loop, which used `CoreHandle::send_command` verbatim until the
    /// graceful-stop change moved it onto its own thread and it needed an owned, `'static` sender.
    /// ⚠ The REMOTE server path deliberately keeps [`Self::try_command`]: a network peer must never
    /// be able to back-pressure a per-connection thread, which is a different question from whether
    /// a human at a terminal may wait for their own command.
    ///
    /// Plain std threads only (no tokio runtime on the caller's thread): `blocking_send` panics
    /// inside one.
    pub fn send_blocking(&self, cmd: Command) -> Result<(), vike_execution::CoreGone> {
        wake_for_order(self.journal_writer.as_ref(), &cmd);
        self.ingest.blocking_send(Ingest::Command(cmd)).map_err(|_| vike_execution::CoreGone)
    }

    /// Supervisor probe, [`CoreHandle::is_alive`] for a holder of no handle: false once the core thread has
    /// exited (its ingest lane is closed), cleanly or by an unwind. The tradehub's dead-core watch reads it.
    pub fn is_alive(&self) -> bool {
        !self.ingest.is_closed()
    }
}

/// The one non-blocking command push behind [`CoreHandle::try_command`] and
/// [`CommandSink::try_command`]: `try_send` into `ingest`; a full lane counts one in `rejected`
/// and is `CommandRejected::Busy`, a closed lane (core exited) is `CommandRejected::Gone`.
fn try_push_command(
    ingest: &mpsc::Sender<Ingest>,
    rejected: &AtomicU64,
    cmd: Command,
) -> Result<(), CommandRejected> {
    ingest.try_send(Ingest::Command(cmd)).map_err(|e| match e {
        mpsc::error::TrySendError::Full(_) => {
            rejected.fetch_add(1, Ordering::Relaxed);
            CommandRejected::Busy
        }
        mpsc::error::TrySendError::Closed(_) => CommandRejected::Gone,
    })
}
