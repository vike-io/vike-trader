//! The publisher thread (poll the cell, frame once, broadcast) and how a subscriber joins, is framed now, and stops it.

#[cfg(doc)]
use super::ShapedWake;
use super::projection::{frame_snapshot, snapshot_wire_reading};
use super::*;

/// The publisher poll+fan-out loop. Reads the arc-swap cell; on a `seq` change, frames once and
/// broadcasts, while a subscriber listens; a change nobody hears is framed when the first one comes.
/// Exits when `stop` is set, closing every subscriber's mailbox so writer threads wake.
pub(super) fn run_publisher(shared: Arc<PublisherShared>) {
    // `None` until the first observed snapshot, so even a `seq: 0` placeholder is published once and a
    // brand-new subscriber gets a current frame.
    let mut last_sequence: Option<u64> = None;
    // A change was left unframed because nobody listened: the first subscriber to come is framed it.
    let mut unframed = false;
    let mut links = LinkMark::default();
    let mut links_read = Instant::now();
    while !shared.stop.load(Ordering::Acquire) {
        let snap = shared.cell.load_full();
        let mut reframe = shared.reframe.swap(false, Ordering::AcqRel);
        // A link moves no `seq`, and a dead datahub stops the very ticks that keep frames coming, so a subscriber
        // (the GUI, MCP's `node_snapshot`) would hear of it only at the core's next publish.
        if links_read.elapsed() >= LINK_CHECK_EVERY {
            links_read = Instant::now();
            reframe |= shared.facts.link_mark() != links;
        }
        if reframe || last_sequence != Some(snap.sequence) {
            last_sequence = Some(snap.sequence);
            unframed = true;
            // Nobody listens: project nothing (the whole snapshot, ~14 ms a second on the CI box for no one), and keep only
            // what a later frame reads off this publish: each order's first-seen instant and the mark of the links as
            // they stand.
            if !listened(&shared) {
                shared.facts.stamp_order_ages(None, &snap, Instant::now());
                links = shared.facts.link_mark();
            }
        }
        if unframed && listened(&shared) {
            unframed = false;
            // The mark of what THIS frame says, whatever asked for it: a frame for a fold can carry a loss no look
            // has seen, and if the link comes back before the next look, that look must still read a move.
            let reading = shared.facts.read_links();
            links = reading.mark();
            let wire = snapshot_wire_reading(
                &snap,
                shared.identity_now().as_deref(),
                &shared.not_running.load_full(),
                &shared.key_changed.load_full(),
                &shared.facts,
                reading,
            );
            shared
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .note(wire.recent_notes.as_deref().unwrap_or_default());
            let sessions = vike_order_sessions::OrderSessions::of_face(&snap.order_sessions);
            broadcast(&shared, Arc::new(PublishedFrame::new(wire, sessions)));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    // Teardown: close + clear every subscriber so their writer threads exit promptly.
    let mut g = shared.reg.lock().expect("registry poisoned");
    for s in &g.subs {
        s.mailbox.close();
    }
    g.subs.clear();
    g.last_frame = None;
}

/// Record `frame` as the latest, prune any closed subscribers, and wake every remaining subscriber's writer, which
/// builds its own frame from the newest. Runs on the publisher thread only.
fn broadcast(shared: &PublisherShared, frame: Arc<PublishedFrame>) {
    let mut g = shared.reg.lock().expect("registry poisoned");
    g.subs.retain(|s| !s.mailbox.is_closed());
    for s in &g.subs {
        s.mailbox.push();
    }
    g.last_frame = Some(frame);
}

impl PublisherHandle {
    /// Register a new subscriber's writer (`crate::server::observer_push`), which builds every frame from
    /// [`Self::latest_frame`], and return its [`PublisherSubscription`]. A current frame wakes it at once, so a fresh
    /// observer renders live state without waiting for the next change. A change made while nobody listened left no
    /// frame: the publisher's next poll frames the current snapshot for it. If the publisher has already stopped, the
    /// returned subscription is pre-closed (its first wait answers [`ShapedWake::Closed`]).
    pub(crate) fn subscribe_shaped(&self) -> PublisherSubscription {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let mailbox = PublisherMailbox::new(MAILBOX_CAP);
        if self.shared.stop.load(Ordering::Acquire) {
            mailbox.close();
            return PublisherSubscription { shared: Arc::clone(&self.shared), id, mailbox };
        }
        let mut g = self.shared.reg.lock().expect("registry poisoned");
        if g.last_frame.is_some() {
            mailbox.push();
        }
        g.subs.push(Subscriber { id, mailbox: Arc::clone(&mailbox) });
        drop(g);
        PublisherSubscription { shared: Arc::clone(&self.shared), id, mailbox }
    }

    /// **Hand the publisher the observer stream's settings rows** ([`ObserverStream`]), read once by the daemon's root.
    /// Called once, before the handle is cloned into the server; a second call keeps the first. A publisher never handed
    /// them runs both off.
    pub fn with_observer_stream(self, stream: ObserverStream) -> Self {
        let _ = self.shared.observer_stream.set(stream);
        self
    }

    /// The observer stream's settings rows ([`Self::with_observer_stream`]); both off when never handed.
    pub fn observer_stream(&self) -> ObserverStream {
        self.shared.observer_stream.get().copied().unwrap_or_default()
    }

    /// The newest frame the publisher thread framed, `None` before its first.
    pub(crate) fn latest_frame(&self) -> Option<Arc<PublishedFrame>> {
        self.shared.reg.lock().expect("registry poisoned").last_frame.clone()
    }

    /// What a capped subscriber was not sent that the publisher still holds: the recent-event twins numbered `twins`
    /// ([`EventLog::twins_between`]).
    pub(crate) fn missed(&self, twins: std::ops::Range<u64>) -> Vec<RecentNoteWire> {
        let log = self.shared.events.lock().unwrap_or_else(PoisonError::into_inner);
        log.twins_between(twins.start, twins.end)
    }

    /// A point-in-time framed snapshot of the CURRENT cell, in the asker's `codec` — the answer to a
    /// `Request::Snapshot`, in numbers and self-contained (`Response::SnapshotFrame`'s codec). Projects+frames on demand
    /// off the arc-swap cell (a read, never the fold).
    pub fn snapshot_frame_now(&self, codec: BodyCodec) -> Arc<Vec<u8>> {
        frame_snapshot(
            &self.shared.cell.load_full(),
            self.shared.identity_now().as_deref(),
            &self.shared.not_running.load_full(),
            &self.shared.key_changed.load_full(),
            &self.shared.facts,
            codec,
        )
    }

    /// The number of currently-registered subscribers (test/diagnostics).
    pub fn subscriber_count(&self) -> usize {
        self.shared.reg.lock().expect("registry poisoned").subs.len()
    }

    /// Stop the publisher thread and release every subscriber. Idempotent: only the first call joins
    /// the thread; later calls (or calls on another clone) are no-ops.
    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.lock().expect("join lock poisoned").take() {
            // A `join` Err is a publisher panic its hook already reported; nothing to recover.
            let _ = join.join();
        }
    }
}
