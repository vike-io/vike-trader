//! What the composition root hands the publisher once (sources, paths, counters, the node's lists), read back here.

use super::*;
use vike_model::orders::client_id::OrderSessionsRead;

impl PublisherHandle {
    /// **The accounts this node does NOT run, each with why** (decision 0156) — the list every frame
    /// carries. The control edge reads it so a command addressed to one of them is refused WITH its
    /// reason (`crate::server::refusal::account_refusal`, `crate::server::refusal::venue_refusal`).
    /// A snapshot of the list as it stands: command cadence, never per-publish work.
    pub fn not_running(&self) -> Arc<Vec<ArmingNotRunningView>> {
        self.shared.not_running.load_full()
    }

    /// **Replace the list of accounts this node does not run** (decision 0169): an account started in the
    /// running node leaves it. Takes effect on the next frame (the core publishes right after it adds
    /// the engine) and on the next control command.
    pub fn set_not_running(&self, not_running: Vec<ArmingNotRunningView>) {
        self.shared.not_running.store(Arc::new(not_running));
        self.shared.reframe.store(true, Ordering::Release);
    }

    /// **Replace the list of RUNNING accounts whose key in the database differs from the one their session
    /// started with** (route keys): takes effect on the next frame. A warning on an account that keeps
    /// running, never a stop: the key is replaced by the account's next restart.
    pub fn set_key_changed(&self, key_changed: Vec<AccountRef>) {
        self.shared.key_changed.store(Arc::new(key_changed));
        self.shared.reframe.store(true, Ordering::Release);
    }

    /// Attach the sources the control edge resolves a new symbol's facts from and reads a venue through, and the
    /// ones the frame's readings come from. Call it on the handle BEFORE it is cloned into the server: a clone made
    /// earlier keeps the sources it had.
    #[must_use]
    pub fn with_symbol_sources(
        mut self,
        sources: crate::server::symbol_admission::SymbolSources,
    ) -> Self {
        // The publisher's own thread reads the readings' sources for the frame's `balance_withheld` and links (the
        // handle's fields are not visible to it); the first source wins, like the HALT sentinel's path.
        let crate::server::symbol_admission::SymbolSources {
            admitter,
            readiness,
            link_health,
            venue_reads,
        } = sources;
        let mut reframe = false;
        if let Some(source) = readiness {
            let _ = self.shared.facts.readiness.set(source);
            reframe = true;
        }
        if let Some(source) = link_health {
            let _ = self.shared.facts.link_health.set(source);
            reframe = true;
        }
        if reframe {
            self.shared.reframe.store(true, Ordering::Release);
        }
        self.admitter = admitter;
        self.venue_reads = venue_reads;
        self
    }

    /// **Tell the publisher where the HALT sentinel is**, so every frame reports whether the file exists
    /// ([`CoreSnapshotWire::halt_sentinel`]). The path is the process's ONE resolved sentinel, which the
    /// daemon's composition root passes in (`crate::hub_server::start_observe_server`): the publisher
    /// resolves nothing itself, because `vike_boot::halt::halt_path_from_env` memoizes on its first
    /// call and a publisher spawned before the root declared its project (every test) would fix the
    /// kill switch's path for the process, and probe the directory, as a side effect of publishing.
    /// A publisher never handed a path reports `None`, which a reader must not take for "clear".
    /// The first path wins (one process has one sentinel); the next frame carries the answer.
    #[must_use]
    pub fn with_halt_sentinel_path(self, path: PathBuf) -> Self {
        // `set` refuses only a second path; keeping the first is the contract above.
        let _ = self.shared.facts.halt_path.set(path);
        self.shared.reframe.store(true, Ordering::Release);
        self
    }

    /// **Put the alert mount's failed deliveries on every frame** ([`CoreSnapshotWire::alert_deliveries_failed`]): the
    /// count `crate::alerts::AlertMount::deliveries_failed` shares, read at each stamp. The first count wins (one process
    /// has one mount); a publisher never handed one says `0`. Takes `&self`: the mount is built after the server.
    pub fn count_alert_deliveries(&self, failed: Arc<AtomicU64>) {
        let _ = self.shared.facts.alert_deliveries_failed.set(failed);
        self.shared.reframe.store(true, Ordering::Release);
    }

    /// **Put the journal watch's last measure on every frame** ([`CoreSnapshotWire::journal`]): the cell
    /// `crate::journal_watch::JournalWatch::reading` shares, read at each stamp. The first cell wins (one process has
    /// one journal); a publisher never handed one says nothing. Takes `&self`, like [`Self::count_alert_deliveries`].
    pub fn show_journal(&self, reading: Arc<Mutex<Option<JournalWire>>>) {
        let _ = self.shared.facts.journal.set(reading);
        self.shared.reframe.store(true, Ordering::Release);
    }

    /// The source of a new symbol's facts, when this node has one
    /// (`crate::server::symbol_admission::SymbolAdmitter`).
    pub fn symbol_admitter(&self) -> Option<&dyn crate::server::symbol_admission::SymbolAdmitter> {
        self.admitter.as_deref()
    }

    /// Where an operator's venue read is asked, when this node has a lease registry
    /// (`crate::server::symbol_admission::VenueReads`).
    pub fn venue_reads(&self) -> Option<&dyn crate::server::symbol_admission::VenueReads> {
        self.venue_reads.as_deref()
    }

    /// Attach the node's late-retry memory (decision 0270, D7), built once at boot. Call it on the handle BEFORE it is
    /// cloned into the server, like [`Self::with_symbol_sources`]: a clone made earlier keeps the memory it had.
    #[must_use]
    pub fn with_boot_order_client_ids(
        mut self,
        ids: Arc<std::collections::HashSet<String>>,
    ) -> Self {
        self.boot_order_client_ids = ids;
        self
    }

    /// **Tell the publisher what each `.rs` mount waiting for its build says** (`crate::config::MountBuilds`): its
    /// boot row is kept while the core does not hold it, marked not running with the reason as its params, and
    /// takes the params line its file reported once it runs; so does the identity block's params line
    /// (`PublisherShared::identity_now`). Set once: a second call is ignored.
    #[must_use]
    pub fn with_mount_builds(self, builds: crate::config::MountBuilds) -> Self {
        let _ = self.shared.mount_builds.set(builds);
        self
    }

    /// The late-retry memory every control surface of this node is handed ([`Self::with_boot_order_client_ids`]).
    pub fn boot_order_client_ids(&self) -> &Arc<std::collections::HashSet<String>> {
        &self.boot_order_client_ids
    }

    /// Attach the session the core mints its own order client ids under, read off its handle at boot. Call it before
    /// the handle is cloned into the server, like [`Self::with_boot_order_client_ids`].
    #[must_use]
    pub fn with_order_client_id_session(mut self, session: &str) -> Self {
        self.order_client_id_session = Arc::from(session);
        self
    }

    /// The core's id session every control surface of this node is handed ([`Self::with_order_client_id_session`]).
    pub fn order_client_id_session(&self) -> &Arc<str> {
        &self.order_client_id_session
    }

    /// Attach the core's order-session table, read off its handle at boot, so a Preview judges an unknown id as the
    /// send does. Call it before the handle is cloned into the server, like [`Self::with_order_client_id_session`].
    #[must_use]
    pub fn with_order_sessions(mut self, sessions: Arc<dyn OrderSessionsRead>) -> Self {
        self.order_sessions = Some(sessions);
        self
    }

    /// The core's order-session table ([`Self::with_order_sessions`]); `None` before it is attached.
    pub fn order_sessions(&self) -> Option<&dyn OrderSessionsRead> {
        self.order_sessions.as_deref()
    }

    /// The table the published rows' keys are said in, shared: what a control surface's limits are handed
    /// (`ControlLimits::with_order_sessions`), so every door gate looks a command's id up where the rows' keys are.
    /// [`Self::order_sessions`] when one was attached (`hub_server.rs` attaches the core's), else the published
    /// snapshot's own (`vike_execution::CoreSnapshot::order_sessions`, the core's table by its contract): a node built
    /// without the attach (`crate::test_support::spawn_paper_node`) still judges the rows its core publishes, while the
    /// Preview's unknown-id step keeps reading [`Self::order_sessions`] alone, as it did.
    pub(crate) fn order_sessions_arc(&self) -> Option<Arc<dyn OrderSessionsRead>> {
        self.order_sessions.clone().or_else(|| {
            let published: Arc<dyn OrderSessionsRead> = vike_order_sessions::OrderSessions::of_face(
                &self.shared.cell.load().order_sessions,
            );
            Some(published)
        })
    }
}
