//! The WIRE SINK: a `vike_data::DataClientSink` whose every verb becomes one frame of ONE stream session's
//! bounded queue (`crate::queue`), and the writer-side API the session's writer thread drains.
//!
//! This is the object that makes "a venue pump never blocks" true. A feed thread calling `quote` takes
//! the session's lock, finds the symbol's key (one probe by its interned handle; the queue then finds that key's
//! books by number), assigns the frame its `seq`, queues it (or evicts, or
//! supersedes, per the queue's policy) and returns; nothing on that path serializes a frame, touches a
//! socket or waits for the consumer. The writer thread owns all of that, so a consumer parked in the
//! middle of a frame costs the pump nothing but a growing disclosed `Gap`.
//!
//! # Keys
//!
//! Frames carry a session-assigned key id `k` instead of the venue and symbol (a polymarket token id is
//! 78 digits). One `k` per SYMBOL per session; every frame of every subscription on the symbol shares it,
//! and the `Gap` names the lane. The reader thread binds a key when it starts a subscription
//! ([`DataClientSinkStream::open_sub`]) and announces it in the `SubscribeOk`; a feed that emits a symbol it was not asked
//! for gets a key too, announced by a `Key` frame ahead of the first frame that needs it (at most
//! [`StreamSinkLimits::max_unsolicited`] of them; the rest are dropped and COUNTED). Keys are never reused
//! within a session, and a released key's numbers are freed once its queued frames have drained.
//!
//! # `SubscribeOk` before any frame carrying `k`
//!
//! A venue client may emit a seed from INSIDE `subscribe_*`, before the call returns and the `SubscribeOk` is
//! queued. A key a `Subscribe` is still starting is therefore HELD ([`DataClientSinkStream::open_sub`] holds it): its
//! frames are queued and counted like any other, but the writer does not deliver them until it has
//! dequeued that key's `SubscribeOk`. If the subscription is refused instead ([`DataClientSinkStream::sub_failed`]) the
//! held frames are purged, because the client never learned the key.
//!
//! # The class of a subscription
//!
//! A subscriber may raise the delivery class of a key's lane ([`DataClientSinkStream::set_delivery`]); the policy
//! that makes a raised lane lossless, and why, is `crate::queue`'s module doc. The sink only routes the
//! change in: it applies the floor to the queue under the same lock a push takes and queues the
//! announcement ([`StreamDown::Delivery`]) in the control lane's emission order.
//!
//! # What the sink is not
//!
//! It is not a broker: it makes no decision about WHO wants a frame. The datahub's `DataClientSinkRouting` fans
//! frames to its holders after the hop; this sink carries everything the venue client emits for the
//! symbols the session holds.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use vike_data::DataClientSink;
use vike_data::delivery::DataClientSinkDelivery;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, Symbol, TickQuote, TickTrade, WordHash,
};
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord};

use crate::queue::{
    StreamQueue, StreamQueueControl, StreamQueueKey, StreamQueueLimits, StreamQueuePayload,
    StreamQueueStatistics, StreamQueueTake, StreamQueueUndo, StreamQueueVerb,
};
use crate::wire::{
    StreamBudgetScope, StreamByeReason, StreamDown, StreamSubscriptionErrorKind, StreamWordWire,
};

/// The caps of one sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSinkLimits {
    /// The queue's bounds.
    pub queue: StreamQueueLimits,
    /// The most symbols the session binds at once (subscriptions plus unsolicited keys count against
    /// the first; see `max_unsolicited` for the second).
    pub max_keys: usize,
    /// The most symbols bound WITHOUT a subscription.
    pub max_unsolicited: usize,
}

/// How a key came to be bound for a `Subscribe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamSinkOpenKind {
    /// A new key, held until its `SubscribeOk` is dequeued.
    Fresh,
    /// The symbol was already bound by a live subscription.
    Existing,
    /// The symbol was bound by a `Key` frame (a feed emitted it unasked); the subscription adopts it.
    Adopted,
}

/// A key bound for one `Subscribe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSinkOpen {
    /// The key.
    pub k: u32,
    /// How it came to be.
    pub kind: StreamSinkOpenKind,
}

/// What the writer thread gets.
#[derive(Debug)]
pub enum StreamSinkNext {
    /// A frame to write, with the `Gap`s that precede it. Moved, never boxed: a box was an allocation per frame.
    Frame(StreamQueueTake),
    /// `Gap`s for holes no queued frame will carry.
    Gaps(Vec<StreamDown>),
    /// Write a `Heartbeat` now (a client `Ping`).
    Heartbeat,
    /// The session is over: write the `Bye` (if any) and stop.
    End(Option<StreamByeReason>),
    /// The wait elapsed with nothing to write.
    Idle,
}

/// What a session did, for its closing log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSinkSummary {
    /// The queue's own counters.
    pub queue: StreamQueueStatistics,
    /// Frames for a symbol the session could not bind (past the unsolicited cap), dropped.
    pub unbound_dropped: u64,
}

struct KeyEntry {
    /// Its wire id and its row in the queue.
    key: StreamQueueKey,
    /// Bound by a subscription (as opposed to a `Key` frame for an unasked symbol).
    solicited: bool,
    /// Live subscriptions on the symbol.
    subs: usize,
}

struct State {
    queue: StreamQueue,
    /// Each bound symbol's key, by its interned name: a tick verb's key (`DataClientSink::quote` and the others)
    /// is found by the name's stored hash and its handle, so no frame hashes or compares a name's text.
    keys: HashMap<Symbol, KeyEntry, BuildHasherDefault<WordHash>>,
    next_k: u32,
    unsolicited: usize,
    ended: Option<Option<StreamByeReason>>,
    heartbeat_requested: bool,
    writer_waiting: bool,
    unbound_dropped: u64,
}

impl State {
    fn end(&mut self, reason: Option<StreamByeReason>) {
        if self.ended.is_none() {
            self.ended = Some(reason);
        }
    }

    fn alloc_k(&mut self) -> Option<u32> {
        let k = self.next_k;
        self.next_k = self.next_k.checked_add(1)?;
        Some(k)
    }

    /// Queue a control frame, ending the session if the reserved lane is full.
    fn push_control(&mut self, control: StreamQueueControl) {
        if !self.queue.push_control(control) {
            self.end(Some(StreamByeReason::ControlLaneOverflow));
        }
    }
}

struct Shared {
    venue: String,
    limits: StreamSinkLimits,
    state: Mutex<State>,
    cv: Condvar,
    status_tap: OnceLock<StreamSinkStatusTap>,
    /// The subscriber asked for funding frames ([`DataClientSinkStream::carry_funding`]); until then `funding` is
    /// dropped here, so a subscriber that cannot decode the frame is never sent one.
    funding: AtomicBool,
    /// The subscriber asked for fill frames ([`DataClientSinkStream::carry_bar_fill`]); until then a fill goes out as
    /// its bars' plain closes, the frames a subscriber that cannot decode a fill reads.
    bar_fill: AtomicBool,
    /// `venue`'s stable wire code (`vike_model::Venue::code`), typed once here: what every keyed tick of the session
    /// carries. `None` for a word that is no venue of this build, whose ticks go in the codec form.
    venue_code: Option<u8>,
    /// The subscriber reads the refusal classes ([`DataClientSinkStream::carry_refusal_kinds`]); until then a
    /// not-now or a cap goes out as the `Subscribe` an older subscriber classes by its words (`crate::legacy`).
    refusal_kinds: AtomicBool,
}

/// What [`DataClientSinkStream::tap_status`] takes: the symbol, and the lane and status it was told (`None`: its last subscription ended).
pub type StreamSinkStatusTap = Box<dyn Fn(&str, Option<(&str, StreamStatus)>) + Send + Sync>;

/// The wire sink. Cheap to clone (an `Arc`); the clones are one sink.
#[derive(Clone)]
pub struct DataClientSinkStream {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for DataClientSinkStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataClientSinkStream")
            .field("venue", &self.shared.venue)
            .finish_non_exhaustive()
    }
}

/// What [`DataClientSinkStream::end_on_drop`] returns: ends its session silently when it drops.
#[derive(Debug)]
pub struct EndOnDrop(DataClientSinkStream);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.finish(None);
    }
}

impl DataClientSinkStream {
    /// A sink for one session of `venue`.
    pub fn new(venue: &str, limits: StreamSinkLimits) -> Self {
        Self {
            shared: Arc::new(Shared {
                venue: venue.to_string(),
                limits,
                state: Mutex::new(State {
                    queue: StreamQueue::new(limits.queue),
                    keys: HashMap::default(),
                    next_k: 1,
                    unsolicited: 0,
                    ended: None,
                    heartbeat_requested: false,
                    writer_waiting: false,
                    unbound_dropped: 0,
                }),
                cv: Condvar::new(),
                status_tap: OnceLock::new(),
                funding: AtomicBool::new(false),
                bar_fill: AtomicBool::new(false),
                venue_code: vike_model::Venue::from_word(venue).map(vike_model::Venue::code),
                refusal_kinds: AtomicBool::new(false),
            }),
        }
    }

    /// The subscriber reads the refusal classes (`StreamSubscriptionErrorKind::NotNow` and `Cap`): its connection
    /// said it reads the refusal frame (`vike_hub_protocol::handshake::HandshakeFrame::Reads`), and the host calls
    /// this before the session's first subscription. Idempotent; a session that never says so is sent each as the
    /// `Subscribe` its words class (`crate::legacy`).
    pub fn carry_refusal_kinds(&self) {
        self.shared.refusal_kinds.store(true, Ordering::Relaxed);
    }

    /// `err` as this session's subscriber reads it ([`DataClientSinkStream::carry_refusal_kinds`]).
    fn as_read(&self, err: StreamSubscriptionErrorKind) -> StreamSubscriptionErrorKind {
        if self.shared.refusal_kinds.load(Ordering::Relaxed) {
            err
        } else {
            crate::legacy::as_older_kind(err)
        }
    }

    /// The venue code every keyed tick of this session carries (`crate::binary_ticks`, version 2), `None` for a
    /// session whose venue has none: the writer's choice of a tick's body.
    pub fn venue_code(&self) -> Option<u8> {
        self.shared.venue_code
    }

    /// The subscriber decodes funding frames (its `StreamUp::Funding`): from here on `funding` is queued
    /// like `mark_tick`. Idempotent; a session that never says so is sent none.
    pub fn carry_funding(&self) {
        self.shared.funding.store(true, Ordering::Relaxed);
    }

    /// The subscriber decodes fill frames (its `StreamUp::BarFill`): from here on a `fill_bars` is queued as ONE
    /// frame on the series' close sequence. Idempotent; a session that never says so is sent each bar as a close.
    pub fn carry_bar_fill(&self) {
        self.shared.bar_fill.store(true, Ordering::Relaxed);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wake the writer, if it is waiting; drops the guard first.
    fn wake(&self, guard: MutexGuard<'_, State>) {
        let waiting = guard.writer_waiting;
        drop(guard);
        if waiting {
            self.shared.cv.notify_one();
        }
    }

    // ---- The reader side: a subscription's life -------------------------------------------------

    /// Bind (or find) the key for `symbol` ahead of a `subscribe_*` call. A fresh key is HELD.
    pub fn open_sub(&self, symbol: &str) -> Result<StreamSinkOpen, StreamSubscriptionErrorKind> {
        let mut g = self.lock();
        let st = &mut *g;
        if st.ended.is_some() {
            return Err(StreamSubscriptionErrorKind::Draining);
        }
        // The subscription's name, interned at this door: the key the session binds for it is admitted here.
        let symbol = Symbol::new(symbol);
        if let Some(entry) = st.keys.get_mut(&symbol) {
            let kind = if entry.solicited {
                StreamSinkOpenKind::Existing
            } else {
                entry.solicited = true;
                st.unsolicited = st.unsolicited.saturating_sub(1);
                StreamSinkOpenKind::Adopted
            };
            return Ok(StreamSinkOpen { k: entry.key.k(), kind });
        }
        let cap = self.shared.limits.max_keys;
        if st.keys.len() >= cap {
            let held = u32::try_from(st.keys.len()).unwrap_or(u32::MAX);
            return Err(StreamSubscriptionErrorKind::Budget {
                scope: StreamBudgetScope::SymbolsPerSession,
                held,
                cap: u32::try_from(cap).unwrap_or(u32::MAX),
            });
        }
        let Some(k) = st.alloc_k() else {
            return Err(StreamSubscriptionErrorKind::Budget {
                scope: StreamBudgetScope::KeyIdsPerSession,
                held: u32::MAX,
                cap: u32::MAX,
            });
        };
        // The key's name rides its row (`StreamQueueTake::name`): what a keyed tick of the key leaves out
        // (`crate::binary_ticks`, version 2), since the subscriber binds the same name from the key's `SubscribeOk`.
        let key = st.queue.bind(k, symbol);
        st.keys.insert(symbol, KeyEntry { key, solicited: true, subs: 0 });
        st.queue.hold(k);
        Ok(StreamSinkOpen { k, kind: StreamSinkOpenKind::Fresh })
    }

    /// The in-process `subscribe_*` returned `Ok`: queue the `SubscribeOk`. Dequeuing it releases a held key.
    pub fn sub_ok(&self, sid: u64, symbol: &str, opened: StreamSinkOpen) {
        let mut g = self.lock();
        let st = &mut *g;
        if let Some(entry) = st.keys.get_mut(&Symbol::new(symbol))
            && entry.key.k() == opened.k
        {
            entry.subs += 1;
        }
        st.push_control(StreamQueueControl::SubscribeOk { sid, k: opened.k });
        self.wake(g);
    }

    /// The in-process `subscribe_*` returned `Err`: queue the `SubscribeError`, and forget a key this call
    /// created (its held frames are purged: the client never learned it).
    pub fn sub_failed(
        &self,
        sid: u64,
        symbol: &str,
        opened: StreamSinkOpen,
        err: StreamSubscriptionErrorKind,
    ) {
        let mut g = self.lock();
        let st = &mut *g;
        let symbol = Symbol::new(symbol);
        match opened.kind {
            StreamSinkOpenKind::Fresh => {
                st.keys.remove(&symbol);
                st.queue.purge(opened.k);
            }
            StreamSinkOpenKind::Adopted => {
                if let Some(entry) = st.keys.get_mut(&symbol)
                    && entry.key.k() == opened.k
                    && entry.subs == 0
                {
                    entry.solicited = false;
                    st.unsolicited += 1;
                }
            }
            StreamSinkOpenKind::Existing => {}
        }
        let err = self.as_read(err);
        st.push_control(StreamQueueControl::SubscribeError { sid, err });
        self.wake(g);
    }

    /// Queue the refusal of a `Subscribe` that never got a key (a spelling the daemon will not carry, a
    /// subscription cap).
    pub fn refuse(&self, sid: u64, err: StreamSubscriptionErrorKind) {
        let err = self.as_read(err);
        let mut g = self.lock();
        g.push_control(StreamQueueControl::SubscribeError { sid, err });
        self.wake(g);
    }

    /// Answer a repeated `Subscribe` with the key it already has: no new subscription is counted.
    pub fn re_ack(&self, sid: u64, k: u32) {
        let mut g = self.lock();
        g.push_control(StreamQueueControl::SubscribeOk { sid, k });
        self.wake(g);
    }

    /// A subscription on `symbol` ended (its `unsubscribe` returned, so the feed emits nothing more for
    /// it). When it was the symbol's last, the key is released.
    pub fn sub_ended(&self, symbol: &str) {
        let mut g = self.lock();
        let st = &mut *g;
        let name = Symbol::new(symbol);
        let release = match st.keys.get_mut(&name) {
            Some(entry) => {
                entry.subs = entry.subs.saturating_sub(1);
                (entry.subs == 0 && entry.solicited).then_some(entry.key.k())
            }
            None => None,
        };
        if let Some(k) = release {
            st.keys.remove(&name);
            st.queue.release_key(k);
            drop(g);
            if let Some(tap) = self.shared.status_tap.get() {
                tap(symbol, None);
            }
        }
    }

    /// **Let the session's host watch its status words**: `tap` hears every `stream_status` as `Some((lane, status))`, and
    /// `None` when a symbol's last subscription ended. Set once. It runs on the feed's thread with no lock of this sink
    /// held, so it stays as cheap as a sink call must (the crate page's rule) and hears nothing per data frame.
    pub fn tap_status(&self, tap: StreamSinkStatusTap) {
        let _ = self.shared.status_tap.set(tap);
    }

    /// How many BOOK frames (an anchor or a delta) of `symbol`'s key this session has lost since the key
    /// was bound: evicted from the bounded queue, refused as non-finite or taken back by the writer as
    /// unsendable. A figure that only grows while the key lives (a key given back and bound again starts
    /// from zero, so compare for DIFFERENCE, not for more), `0` for a symbol with no key.
    ///
    /// A lost book frame is disclosed to the receiver as a `Gap`, but the receiver has no way to ask for a
    /// resync (the tube has no such frame). This is the SENDER's half of the cure, for a sender that
    /// diffs (`vike_gatewayhub`'s `FeedTickBookEncoder`): when the figure moved, the receiver's book is no longer
    /// the one the sender last encoded, so the next frame must be an anchor, not another delta.
    pub fn book_losses(&self, symbol: Symbol) -> u64 {
        let g = self.lock();
        let Some(entry) = g.keys.get(&symbol) else { return 0 };
        g.queue.lost_at(entry.key, StreamQueueVerb::Book)
            + g.queue.lost_at(entry.key, StreamQueueVerb::BookDelta)
    }

    /// Set the delivery class FLOOR of `lane` on key `k` (a subscriber's `Subscribe.class` or `Delivery` frame;
    /// [`DataClientSinkDelivery::Conflatable`] clears it). Applies to the frames pushed from here on; the ones already
    /// queued keep the rule they entered under. A change of the lane's class is announced to the
    /// receiver in frame order ([`StreamDown::Delivery`]); a floor that changes nothing (a lane of verbs
    /// that are already lossless, a bar lane) says nothing. Returns the lane's previous floor, so a
    /// caller whose subscription then failed can put it back.
    pub fn set_delivery(
        &self,
        k: u32,
        lane: StreamLabel,
        floor: DataClientSinkDelivery,
    ) -> DataClientSinkDelivery {
        let mut g = self.lock();
        let st = &mut *g;
        let previous = st.queue.floor_of(k, lane);
        if st.ended.is_some() {
            return previous;
        }
        if let Some(class) = st.queue.set_floor(k, lane, floor) {
            st.push_control(StreamQueueControl::Delivery { k, lane, class });
        }
        self.wake(g);
        previous
    }

    /// Answer a client `Ping`: the writer writes a `Heartbeat` at once.
    pub fn request_heartbeat(&self) {
        let mut g = self.lock();
        g.heartbeat_requested = true;
        self.wake(g);
    }

    /// **Queue a [`StreamDown::GridMoved`]** (the datahub's strategy lane, decision 0337): `venue`'s kept rows of
    /// `symbols` (every symbol when empty) moved at `stamp`. A control frame bound to no key; an ended session takes
    /// none.
    pub fn grid_moved(&self, venue: vike_model::Venue, symbols: Vec<String>, stamp: i64) {
        let mut g = self.lock();
        if g.ended.is_some() {
            return;
        }
        g.push_control(StreamQueueControl::GridMoved { venue, symbols, stamp });
        self.wake(g);
    }

    /// End the session. `Some(reason)` is written as the last frame (`Bye`); `None` ends it silently
    /// (the socket is already gone). Idempotent: the first reason stands. The backlog is discarded.
    pub fn finish(&self, reason: Option<StreamByeReason>) {
        let mut g = self.lock();
        g.end(reason);
        drop(g);
        self.shared.cv.notify_all();
    }

    /// A guard that ends the session silently ([`DataClientSinkStream::finish`] with `None`) when it drops: the
    /// reader holds it, so the session's queue ends when the reader leaves by ANY path, a panic
    /// included. The writer thread holds a clone of the socket, so without it a reader that unwound
    /// would leave a writer heartbeating on an open socket for a session nobody serves: a zombie the
    /// subscriber would believe in.
    #[must_use = "the session ends when the guard drops: bind it for the reader's life"]
    pub fn end_on_drop(&self) -> EndOnDrop {
        EndOnDrop(self.clone())
    }

    /// Whether the session has been ended.
    pub fn is_ended(&self) -> bool {
        self.lock().ended.is_some()
    }

    /// What the session did.
    pub fn summary(&self) -> StreamSinkSummary {
        let g = self.lock();
        StreamSinkSummary { queue: g.queue.stats(), unbound_dropped: g.unbound_dropped }
    }

    /// How many data frames and bytes are queued right now (the tests' view of the bounds).
    pub fn queued(&self) -> (usize, usize) {
        let g = self.lock();
        (g.queue.data_frames(), g.queue.data_bytes())
    }

    /// Whether the writer is parked: queue dry, every owed `Gap` disclosed, its batch written.
    #[cfg(test)]
    pub(crate) fn writer_parked(&self) -> bool {
        self.lock().writer_waiting
    }

    // ---- The writer side ------------------------------------------------------------------------

    /// The next thing the writer should do, waiting up to `wait` for one.
    pub fn next(&self, wait: Duration) -> StreamSinkNext {
        let deadline = Instant::now() + wait;
        let mut g = self.lock();
        loop {
            if let Some(end) = g.ended {
                return StreamSinkNext::End(end);
            }
            if g.heartbeat_requested {
                g.heartbeat_requested = false;
                return StreamSinkNext::Heartbeat;
            }
            if let Some(taken) = g.queue.take() {
                // A data frame carries its key's name to the writer, which leaves the text out where the frame
                // names exactly it (`crate::keyed`).
                return StreamSinkNext::Frame(taken);
            }
            let gaps = g.queue.tail_gaps();
            if !gaps.is_empty() {
                return StreamSinkNext::Gaps(gaps);
            }
            let now = Instant::now();
            if now >= deadline {
                return StreamSinkNext::Idle;
            }
            g.writer_waiting = true;
            let (guard, _) = self
                .shared
                .cv
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(PoisonError::into_inner);
            g = guard;
            g.writer_waiting = false;
        }
    }

    /// The writer found a lossless frame it could not send (over the frame ceiling): it is a hole.
    pub fn note_unsendable(&self, undo: StreamQueueUndo) {
        self.lock().queue.note_unsendable(undo);
    }

    // ---- The pump side --------------------------------------------------------------------------

    /// The key for `symbol`, binding an unasked one (and queuing its `Key` frame) if there is room.
    fn bind(&self, st: &mut State, symbol: Symbol) -> Option<StreamQueueKey> {
        if let Some(entry) = st.keys.get(&symbol) {
            return Some(entry.key);
        }
        if st.unsolicited >= self.shared.limits.max_unsolicited {
            return None;
        }
        let k = st.alloc_k()?;
        let key = st.queue.bind(k, symbol);
        st.keys.insert(symbol, KeyEntry { key, solicited: false, subs: 0 });
        st.unsolicited += 1;
        st.push_control(StreamQueueControl::Key { k, symbol: symbol.as_str().to_string() });
        Some(key)
    }

    fn push_data(&self, symbol: Symbol, payload: StreamQueuePayload) {
        // The finite scan of a folded `Book` walks every level: done here, outside the session lock the
        // pump and the writer share.
        let finite = payload.is_finite();
        let mut g = self.lock();
        let st = &mut *g;
        if st.ended.is_some() {
            return;
        }
        let Some(key) = self.bind(st, symbol) else {
            st.unbound_dropped += 1;
            return;
        };
        st.queue.push_data_at(key, payload, finite);
        self.wake(g);
    }

    fn push_status(&self, symbol: Symbol, control: impl FnOnce(u32) -> StreamQueueControl) {
        let mut g = self.lock();
        let st = &mut *g;
        if st.ended.is_some() {
            return;
        }
        let Some(key) = self.bind(st, symbol) else {
            st.unbound_dropped += 1;
            return;
        };
        st.push_control(control(key.k()));
        self.wake(g);
    }
}

impl DataClientSink for DataClientSinkStream {
    // A bar's series crosses typed: its key's number, and its interval's code on a binary body.
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.seed_count_bars(key, bars, Vec::new());
    }

    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.push_data(
            key.instrument.symbol,
            StreamQueuePayload::BarClose {
                interval: key.interval,
                bar: Box::new(bar),
                close_ms: None,
            },
        );
    }

    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        self.push_data(
            key.instrument.symbol,
            StreamQueuePayload::BarClose {
                interval: key.interval,
                bar: Box::new(bar),
                close_ms: Some(close_ms),
            },
        );
    }

    fn seed_count_bars(&self, key: SeriesKey, bars: Vec<Bar>, closes: Vec<i64>) {
        self.push_data(
            key.instrument.symbol,
            StreamQueuePayload::Seed { interval: key.interval, bars, closes },
        );
    }

    // An empty fill says nothing, and takes no sequence number.
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        if bars.is_empty() {
            return;
        }
        if !self.shared.bar_fill.load(Ordering::Relaxed) {
            for bar in bars {
                self.close_bar(key, bar);
            }
            return;
        }
        self.push_data(
            key.instrument.symbol,
            StreamQueuePayload::BarFill { interval: key.interval, bars },
        );
    }

    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.push_data(
            key.instrument.symbol,
            StreamQueuePayload::Forming { interval: key.interval, bar: Box::new(bar) },
        );
    }

    fn l2_snapshot(
        &self,
        _venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        self.push_data(
            Symbol::new(symbol),
            StreamQueuePayload::Depth { tick_size, bids, asks, timestamp: ts },
        );
    }

    // The tick verbs: a session carries one venue, so the key's symbol is all a frame is filed under, and no text is
    // read.
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.push_data(key.symbol, StreamQueuePayload::Quote(quote));
    }

    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        self.push_data(key.symbol, StreamQueuePayload::Trade(trade));
    }

    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        self.push_data(key.symbol, StreamQueuePayload::Book(book));
    }

    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.push_data(key.symbol, StreamQueuePayload::BookDelta(Box::new(update)));
    }

    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.push_data(key.symbol, StreamQueuePayload::Mark { price: px, timestamp: ts });
    }

    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.push_data(key.symbol, StreamQueuePayload::BarCloseTick { price: px, timestamp: ts });
    }

    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        if self.shared.funding.load(Ordering::Relaxed) {
            self.push_data(key.symbol, StreamQueuePayload::Funding(Box::new(funding)));
        }
    }

    fn stream_status(&self, _venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        if let Some(tap) = self.shared.status_tap.get() {
            tap(symbol, Some((&stream.to_string(), status)));
        }
        let stream = StreamWordWire::from(stream);
        self.push_status(Symbol::new(symbol), move |k| StreamQueueControl::Status {
            k,
            stream,
            status,
        });
    }

    fn data_delay(&self, _venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        let stream = StreamWordWire::from(stream);
        self.push_status(Symbol::new(symbol), move |k| StreamQueueControl::Delay {
            k,
            stream,
            delay,
        });
    }
}

#[cfg(test)]
#[path = "sink_tests.rs"]
mod sink_tests;
