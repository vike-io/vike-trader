//! **The queue against the queue it replaced.** `Oracle` below is `StreamQueue` as #4341 left it: its entries in a
//! `BTreeMap` by stamp, its lossless stamps in a `BTreeSet`, a key's books at slot `k`. A seeded run drives both with the
//! same long mix of pushes, takes, give-backs, holds, releases, purges, floors and control frames under bounds that
//! evict, and every answer must be the same: the frames in the same order with the same numbers, the same `Gap`s, the
//! same counters and losses. What the new queue changes is where it keeps things (entries in slots, key rows reused),
//! never what reaches the wire.

use std::collections::BTreeMap;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::test_support::bar_interval;

use vike_marketdata::L2BookUpdateKind;

use super::*;

struct OracleEntry {
    item: StreamQueueItem,
    cost: usize,
    /// The frame's stamp (epoch-ms): its payload's own, else the push clock. Meaningful for a
    /// lossless data frame, which is what the ledger tracks.
    timestamp: i64,
    /// Whether the frame was queued under the LOSSLESS rule: its verb's class and the key's floor AT
    /// THE TIME OF THE PUSH (`StreamQueue::is_lossless`). Decided once and carried, so the books (the
    /// lossless index or the conflatable slot) are balanced by the rule the frame entered under even
    /// when the key's floor changed while it waited.
    lossless: bool,
}

/// What the queue keeps for one `(k, verb)`: the `OracleVerbRow` of its verb in key `k`'s `OracleKeyRow`.
#[derive(Default)]
struct OracleVerbRow {
    /// The last `seq` assigned, `0` before the first.
    sequence: u64,
    /// The subscriber's class FLOOR where it is stronger than the verb's own (only a verb with a wire name is ever
    /// raised: [`StreamQueue::set_floor`]). `None` = the verb's own class.
    floor: Option<DataClientSinkDelivery>,
    /// The stamps of its queued lossless frames, oldest first.
    lossless: VecDeque<u64>,
    /// The conflatable slots by slot dimension (the bar interval for `Forming`, `None` otherwise): the stamp of the
    /// slot's unsent frame, `None` once it was taken. A dimension stays listed while the key lives.
    slots: Vec<(Option<BarInterval>, Option<u64>)>,
    ledger: Ledger,
}

/// What the queue keeps for one key: slot `k` of `StreamQueue::keys`.
#[derive(Default)]
struct OracleKeyRow {
    /// One per verb, at `StreamQueueVerb::index`.
    verbs: [OracleVerbRow; VERBS],
    /// How many queued entries mention the key (so a released key is freed once it drains).
    queued: usize,
    /// The key is no longer bound ([`StreamQueue::release_key`]): its row goes once `queued` is 0.
    released: bool,
}

/// The queue as #4341 left it.
struct Oracle {
    limits: StreamQueueLimits,
    stamp: u64,
    entries: BTreeMap<u64, OracleEntry>,
    data_bytes: usize,
    data_frames: usize,
    control_frames: usize,
    /// Each key's books AT ITS NUMBER: key `k` is slot `k` (the module doc's "The books are found by NUMBER").
    keys: Vec<Option<Box<OracleKeyRow>>>,
    /// Every queued lossless stamp, for the globally-oldest eviction.
    lossless_stamps: BTreeSet<u64>,
    /// The `(k, verb)` pairs whose ledger holds a hole, in key order: the order [`StreamQueue::tail_gaps`] discloses them.
    holey: BTreeSet<(u32, StreamQueueVerb)>,
    pending: HashSet<u32>,
    stats: StreamQueueStatistics,
}

impl Oracle {
    /// An empty queue at `limits`.
    fn new(limits: StreamQueueLimits) -> Self {
        Self {
            limits,
            stamp: 0,
            entries: BTreeMap::new(),
            data_bytes: 0,
            data_frames: 0,
            control_frames: 0,
            keys: Vec::new(),
            lossless_stamps: BTreeSet::new(),
            holey: BTreeSet::new(),
            pending: HashSet::new(),
            stats: StreamQueueStatistics::default(),
        }
    }

    fn row(&self, k: u32) -> Option<&OracleKeyRow> {
        self.keys.get(k as usize)?.as_deref()
    }

    fn row_mut(&mut self, k: u32) -> Option<&mut OracleKeyRow> {
        self.keys.get_mut(k as usize)?.as_deref_mut()
    }

    /// Key `k`'s row, made empty if it has none.
    fn row_or_new(&mut self, k: u32) -> &mut OracleKeyRow {
        let at = k as usize;
        if at >= self.keys.len() {
            self.keys.resize_with(at + 1, || None);
        }
        self.keys[at].get_or_insert_with(Box::default)
    }

    fn verb(&self, (k, verb): (u32, StreamQueueVerb)) -> Option<&OracleVerbRow> {
        Some(&self.row(k)?.verbs[verb.index()])
    }

    fn verb_mut(&mut self, (k, verb): (u32, StreamQueueVerb)) -> Option<&mut OracleVerbRow> {
        Some(&mut self.row_mut(k)?.verbs[verb.index()])
    }

    fn verb_or_new(&mut self, (k, verb): (u32, StreamQueueVerb)) -> &mut OracleVerbRow {
        &mut self.row_or_new(k).verbs[verb.index()]
    }

    /// What the queue has done so far.
    fn stats(&self) -> StreamQueueStatistics {
        self.stats
    }

    /// Data frames queued.
    fn data_frames(&self) -> usize {
        self.data_frames
    }

    /// Bytes of data frames queued.
    fn data_bytes(&self) -> usize {
        self.data_bytes
    }

    /// Control frames queued.
    fn control_frames(&self) -> usize {
        self.control_frames
    }

    /// Whether nothing at all is queued.
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn next_stamp(&mut self) -> u64 {
        self.stamp += 1;
        self.stamp
    }

    /// Hold `k`: its frames queue but are not delivered until its `SubscribeOk` is dequeued.
    fn hold(&mut self, k: u32) {
        self.pending.insert(k);
    }

    /// Whether `k` is held.
    fn is_held(&self, k: u32) -> bool {
        self.pending.contains(&k)
    }

    fn assign_sequence(&mut self, key: (u32, StreamQueueVerb)) -> u64 {
        let row = self.verb_or_new(key);
        row.sequence += 1;
        row.sequence
    }

    fn note_queued(&mut self, item: &StreamQueueItem) {
        if let Some(k) = item.key() {
            self.row_or_new(k).queued += 1;
        }
    }

    fn note_unqueued(&mut self, k: u32) {
        if let Some(row) = self.row_mut(k) {
            row.queued = row.queued.saturating_sub(1);
        }
    }

    /// Free a RELEASED key once nothing queued mentions it. Called after the work that might have
    /// needed its ledger (a dequeue), never from inside `unlink`.
    fn sweep(&mut self, k: u32) {
        if self.row(k).is_some_and(|row| row.released && row.queued == 0) {
            self.free_key(k);
        }
    }

    /// Remove an entry and every index that points at it. The one place the books are balanced.
    fn unlink(&mut self, stamp: u64) -> Option<OracleEntry> {
        let entry = self.entries.remove(&stamp)?;
        match &entry.item {
            StreamQueueItem::Control(_) => self.control_frames -= 1,
            StreamQueueItem::Data { k, payload, .. } => {
                self.data_frames -= 1;
                self.data_bytes -= entry.cost;
                let key = (*k, payload.verb());
                if entry.lossless {
                    self.lossless_stamps.remove(&stamp);
                    if let Some(row) = self.verb_mut(key) {
                        let d = &mut row.lossless;
                        if d.front() == Some(&stamp) {
                            d.pop_front();
                        } else {
                            d.retain(|s| *s != stamp);
                        }
                    }
                } else {
                    self.slot_release(key, payload.slot_dimension(), stamp);
                }
            }
        }
        if let Some(k) = entry.item.key() {
            self.note_unqueued(k);
        }
        Some(entry)
    }

    /// Point the conflatable slot `(key, dimension)` at `stamp`; the stamp it held before, if any.
    fn slot_replace(
        &mut self,
        key: (u32, StreamQueueVerb),
        dimension: Option<BarInterval>,
        stamp: u64,
    ) -> Option<u64> {
        let slots = &mut self.verb_or_new(key).slots;
        match slots.iter_mut().find(|slot| slot.0 == dimension) {
            Some(slot) => slot.1.replace(stamp),
            None => {
                slots.push((dimension, Some(stamp)));
                None
            }
        }
    }

    /// Forget the slot `(key, dimension)` if it still names `stamp` (a newer frame may have taken it).
    fn slot_release(
        &mut self,
        key: (u32, StreamQueueVerb),
        dimension: Option<BarInterval>,
        stamp: u64,
    ) {
        let Some(row) = self.verb_mut(key) else { return };
        if let Some(slot) = row.slots.iter_mut().find(|slot| slot.0 == dimension)
            && slot.1 == Some(stamp)
        {
            slot.1 = None;
        }
    }

    /// Queue one data frame of key `k`. Never blocks and never fails: it either queues, supersedes,
    /// evicts, or refuses a row that cannot cross (and discloses that).
    fn push_data(&mut self, k: u32, payload: StreamQueuePayload) -> StreamQueuePush {
        let finite = payload.is_finite();
        self.push_data_checked(k, payload, finite)
    }

    /// [`StreamQueue::push_data`] with the finite scan already done: `finite` MUST be
    /// `payload.is_finite()`. The scan of a folded `Book` walks every level, so the sink does it
    /// BEFORE it takes the session lock that guards this queue and passes the answer in.
    fn push_data_checked(
        &mut self,
        k: u32,
        payload: StreamQueuePayload,
        finite: bool,
    ) -> StreamQueuePush {
        let verb = payload.verb();
        let key = (k, verb);
        let seq = self.assign_sequence(key);
        let lossless = self.is_lossless(key);
        // The frame's time, for the ledger of a lossless verb: where a hole it falls into opens.
        let ts_ms = if lossless { payload.stamp().unwrap_or_else(vike_model::now_ms) } else { 0 };
        if !finite {
            self.stats.nonfinite += 1;
            if lossless {
                self.add_hole(key, seq, payload.stream(), ts_ms);
            }
            return StreamQueuePush::Refused;
        }
        let cost = payload.cost();
        if cost > self.limits.bytes {
            // Bigger than the whole bound: it could only ever evict itself AND everything else, so it
            // is refused alone. A lossless frame owes the disclosure; a conflatable one is latest-wins.
            if lossless {
                self.add_hole(key, seq, payload.stream(), ts_ms);
                self.stats.lossless_evicted += 1;
                return StreamQueuePush::Evicted(1);
            }
            self.stats.conflatable_evicted += 1;
            return StreamQueuePush::Refused;
        }
        let stamp = self.next_stamp();
        let replaced = if lossless {
            self.verb_or_new(key).lossless.push_back(stamp);
            self.lossless_stamps.insert(stamp);
            None
        } else {
            // The slot is `(k, verb)` and, for a forming bar, its interval (`slot_dimension`).
            self.slot_replace(key, payload.slot_dimension(), stamp)
        };
        let item = StreamQueueItem::Data { k, sequence: seq, payload };
        self.note_queued(&item);
        let mut superseded = false;
        if let Some(old) = replaced {
            // Latest-wins: the older unsent frame of the slot goes, and the survivor takes the
            // position of its own emission. (`unlink` leaves the new slot mapping alone because it
            // only removes a mapping that still names the stamp being unlinked.)
            self.unlink(old);
            superseded = true;
            self.stats.superseded += 1;
        }
        self.entries.insert(stamp, OracleEntry { item, cost, timestamp: ts_ms, lossless });
        self.data_frames += 1;
        self.data_bytes += cost;
        let evicted = self.enforce_bounds(k);
        if evicted > 0 {
            StreamQueuePush::Evicted(evicted)
        } else if superseded {
            StreamQueuePush::Superseded
        } else {
            StreamQueuePush::Queued
        }
    }

    /// Queue one control frame. `false` when the reserved lane is full: the caller ends the session.
    fn push_control(&mut self, control: StreamQueueControl) -> bool {
        if self.control_frames >= self.limits.control_frames {
            return false;
        }
        let stamp = self.next_stamp();
        let item = StreamQueueItem::Control(control);
        self.note_queued(&item);
        self.entries.insert(stamp, OracleEntry { item, cost: 0, timestamp: 0, lossless: false });
        self.control_frames += 1;
        true
    }

    /// The class `key` runs at right now: the verb's own, or the subscriber's floor if that is stronger.
    fn class_of(&self, key: (u32, StreamQueueVerb)) -> DataClientSinkDelivery {
        stronger(
            key.1.base(),
            self.verb(key).and_then(|row| row.floor).unwrap_or(DataClientSinkDelivery::Conflatable),
        )
    }

    /// Whether a frame of `key` pushed now is queued under the LOSSLESS rule: evictable only with a
    /// disclosed hole, numbered into the ledger. A data verb at [`DataClientSinkDelivery::Control`] is queued like a
    /// lossless one (the reserved control lane is for the wire's own frames; a data frame under it
    /// would be unbounded).
    fn is_lossless(&self, key: (u32, StreamQueueVerb)) -> bool {
        self.class_of(key) >= DataClientSinkDelivery::Lossless
    }

    /// Set the class FLOOR of `lane` on key `k` to `floor` (the weakest, [`DataClientSinkDelivery::Conflatable`],
    /// clears it). The floor applies to every verb of the lane (`vike_data::delivery::lane_verbs`) that
    /// has a wire name ([`StreamQueueVerb::gap_verb`]) and whose own class is weaker; every other verb keeps its
    /// own, so a floor is never a weakening and a lane of already-lossless verbs is unchanged.
    ///
    /// Returns the lane's class from now on (the strongest over its verbs) when it CHANGED, else
    /// `None`: the caller announces a change ([`StreamQueueControl::Delivery`]) and says nothing about a no-op.
    /// Frames already queued keep the rule they entered under (`OracleEntry::lossless`).
    fn set_floor(
        &mut self,
        k: u32,
        lane: StreamLabel,
        floor: DataClientSinkDelivery,
    ) -> Option<DataClientSinkDelivery> {
        let mut before = DataClientSinkDelivery::Conflatable;
        let mut after = DataClientSinkDelivery::Conflatable;
        for sink_verb in lane_verbs(lane) {
            let Some(verb) = StreamQueueVerb::from_sink_verb(*sink_verb) else { continue };
            let key = (k, verb);
            before = stronger(before, self.class_of(key));
            if verb.gap_verb().is_some() && floor > verb.base() {
                self.verb_or_new(key).floor = Some(floor);
            } else if let Some(row) = self.verb_mut(key) {
                row.floor = None;
            }
            after = stronger(after, self.class_of(key));
        }
        (after != before).then_some(after)
    }

    /// The floor `lane` of key `k` runs under: the strongest over its verbs, [`DataClientSinkDelivery::Conflatable`]
    /// when none is raised.
    fn floor_of(&self, k: u32, lane: StreamLabel) -> DataClientSinkDelivery {
        lane_verbs(lane)
            .iter()
            .filter_map(|v| StreamQueueVerb::from_sink_verb(*v))
            .filter_map(|verb| self.verb((k, verb))?.floor)
            .fold(DataClientSinkDelivery::Conflatable, stronger)
    }

    fn add_hole(&mut self, key: (u32, StreamQueueVerb), seq: u64, stream: StreamWordWire, ts: i64) {
        self.verb_or_new(key).ledger.add_hole(seq, stream, ts);
        self.holey.insert(key);
    }

    /// How many frames of lane `(k, verb)` have been lost (evicted, refused or unsendable) since the
    /// key was bound: a figure that only grows while the key lives, for a sender that must know its
    /// receiver's state has diverged (`crate::sink::DataClientSinkStream::book_losses`).
    fn lost(&self, k: u32, verb: StreamQueueVerb) -> u64 {
        self.verb((k, verb)).map_or(0, |row| row.ledger.lost)
    }

    fn oldest_lossless_of(&self, k: u32) -> Option<u64> {
        let row = self.row(k)?;
        StreamQueueVerb::GAPPABLE
            .iter()
            .filter_map(|v| row.verbs[v.index()].lossless.front().copied())
            .min()
    }

    fn enforce_bounds(&mut self, pusher: u32) -> usize {
        let mut evicted = 0;
        while self.data_bytes > self.limits.bytes || self.data_frames > self.limits.frames {
            // The key that is FILLING the queue pays: with older frames of its own queued, its oldest
            // goes. A key whose only queued frame is the one it just pushed (a quiet key into a queue
            // others filled) must not lose that frame to its neighbours' burst, so the globally oldest
            // lossless frame goes instead.
            let own: usize = self.row(pusher).map_or(0, |row| {
                StreamQueueVerb::GAPPABLE.iter().map(|v| row.verbs[v.index()].lossless.len()).sum()
            });
            let victim = if own > 1 {
                self.oldest_lossless_of(pusher)
            } else {
                self.lossless_stamps.first().copied()
            };
            if let Some(stamp) = victim {
                match self.unlink(stamp) {
                    Some(OracleEntry {
                        item: StreamQueueItem::Data { k, sequence: seq, payload },
                        timestamp: ts,
                        ..
                    }) => {
                        let key = (k, payload.verb());
                        self.add_hole(key, seq, payload.stream(), ts);
                        self.stats.lossless_evicted += 1;
                        evicted += 1;
                        self.sweep(k);
                    }
                    // An index that named a frame the map does not hold: unreachable by the books'
                    // construction, but a loop that made no progress would spin the pump's thread, so
                    // the stale stamp is dropped and the loop goes on.
                    _ => {
                        debug_assert!(false, "a lossless index named a missing entry");
                        self.lossless_stamps.remove(&stamp);
                        for row in self.keys.iter_mut().flatten() {
                            for verb in &mut row.verbs {
                                verb.lossless.retain(|s| *s != stamp);
                            }
                        }
                    }
                }
                continue;
            }
            // Nothing lossless left to give. Conflatable frames are bounded by their slots, so this is
            // reached only if a single frame outgrows the bound: shed the oldest, counted.
            let oldest_data = self
                .entries
                .iter()
                .find(|(_, e)| matches!(e.item, StreamQueueItem::Data { .. }))
                .map(|(s, _)| *s);
            match oldest_data {
                Some(stamp) => {
                    self.unlink(stamp);
                    self.stats.conflatable_evicted += 1;
                }
                None => break,
            }
        }
        evicted
    }

    fn first_deliverable(&self) -> Option<u64> {
        if self.pending.is_empty() {
            return self.entries.keys().next().copied();
        }
        self.entries
            .iter()
            .find(|(_, e)| e.item.key().is_none_or(|k| !self.pending.contains(&k)))
            .map(|(s, _)| *s)
    }

    /// The next frame to write, with the `Gap`s that precede it.
    fn take(&mut self) -> Option<StreamQueueTake> {
        let stamp = self.first_deliverable()?;
        let entry = self.unlink(stamp)?;
        let frame_ts = entry.timestamp;
        let lossless = entry.lossless;
        match entry.item {
            StreamQueueItem::Control(control) => {
                if let StreamQueueControl::SubscribeOk { k, .. } = &control {
                    self.pending.remove(k);
                }
                if let StreamQueueControl::Status { k, .. }
                | StreamQueueControl::Delay { k, .. }
                | StreamQueueControl::Delivery { k, .. } = &control
                {
                    self.sweep(*k);
                }
                Some(StreamQueueTake {
                    gaps: Vec::new(),
                    item: StreamQueueItem::Control(control),
                    undo: None,
                    name: None,
                })
            }
            StreamQueueItem::Data { k, sequence: seq, payload } => {
                let verb = payload.verb();
                let key = (k, verb);
                let mut gaps = Vec::new();
                let mut undo = None;
                if lossless {
                    let stream = payload.stream();
                    let ledger = &mut self.verb_or_new(key).ledger;
                    let previous = ledger.last_delivered;
                    let previous_timestamp = ledger.last_delivered_timestamp;
                    let holes = ledger.take_before(seq);
                    let drained = ledger.holes.is_empty();
                    ledger.last_delivered = Some(seq);
                    ledger.last_delivered_timestamp = Some(frame_ts);
                    if !holes.is_empty() {
                        // `holey` names exactly the pairs with a hole: only a frame that took the last one clears it.
                        if drained {
                            self.holey.remove(&key);
                        }
                        let opens = opens_at(previous_timestamp, &holes);
                        gaps = gaps_for(k, verb, previous.unwrap_or(0), seq, opens, holes);
                    }
                    undo = Some(StreamQueueUndo {
                        k,
                        verb,
                        sequence: seq,
                        previous,
                        previous_timestamp,
                        stream,
                        timestamp: frame_ts,
                    });
                }
                self.sweep(k);
                Some(StreamQueueTake {
                    gaps,
                    item: StreamQueueItem::Data { k, sequence: seq, payload },
                    undo,
                    name: None,
                })
            }
        }
    }

    /// `Gap`s for every hole that no queued frame will carry: the newest frames of a `(k, verb)` were
    /// the ones lost, so the writer discloses the loss now, naming the number the NEXT frame will
    /// carry as `to_sequence`. Held keys wait for their `SubscribeOk`.
    fn tail_gaps(&mut self) -> Vec<StreamDown> {
        if self.holey.is_empty() {
            return Vec::new();
        }
        let due: Vec<(u32, StreamQueueVerb)> = self
            .holey
            .iter()
            .filter(|key| {
                !self.pending.contains(&key.0)
                    && self.verb(**key).is_none_or(|row| row.lossless.is_empty())
            })
            .copied()
            .collect();
        let mut out = Vec::new();
        for key in due {
            if let Some(row) = self.verb_mut(key) {
                // The number the next frame will carry.
                let to = row.sequence + 1;
                let ledger = &mut row.ledger;
                let holes = std::mem::take(&mut ledger.holes);
                let opens = opens_at(ledger.last_delivered_timestamp, &holes);
                let from = ledger.last_delivered.unwrap_or(0);
                out.extend(gaps_for(key.0, key.1, from, to, opens, holes));
            }
            self.holey.remove(&key);
        }
        out
    }

    /// Take back a lossless frame the writer could not send: it never reached the peer, so it is a
    /// hole (disclosed with the next survivor or at the tail) and not a delivery.
    fn note_unsendable(&mut self, undo: StreamQueueUndo) {
        let StreamQueueUndo {
            k,
            verb,
            sequence: seq,
            previous,
            previous_timestamp,
            stream,
            timestamp: ts,
        } = undo;
        let key = (k, verb);
        self.stats.unsendable += 1;
        // A key that was freed while the frame was in the writer's hands has no reader left to tell.
        let Some(row) = self.verb_mut(key).filter(|row| row.sequence > 0) else { return };
        row.ledger.last_delivered = previous;
        row.ledger.last_delivered_timestamp = previous_timestamp;
        self.add_hole(key, seq, stream, ts);
    }

    /// Forget a key whose subscription failed to start: its held frames, its numbers and its holes.
    /// The client never learned the key, so nothing about it may reach the wire.
    fn purge(&mut self, k: u32) {
        self.pending.remove(&k);
        let stamps: Vec<u64> =
            self.entries.iter().filter(|(_, e)| e.item.key() == Some(k)).map(|(s, _)| *s).collect();
        for stamp in stamps {
            self.unlink(stamp);
        }
        self.free_key(k);
    }

    /// The key is no longer bound (its last subscription ended): free its numbers and holes once
    /// nothing queued mentions it.
    fn release_key(&mut self, k: u32) {
        if let Some(row) = self.row_mut(k) {
            row.released = true;
        }
        self.sweep(k);
    }

    fn free_key(&mut self, k: u32) {
        if let Some(row) = self.keys.get_mut(k as usize) {
            *row = None;
        }
        self.holey.retain(|key| key.0 != k);
    }
}

/// A small deterministic generator (xorshift64*): the run is the same on every machine and every build.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn level(price: f64) -> L2BookLevel {
    L2BookLevel { price, qty: 1.0 }
}

fn bar(ts: i64) -> Bar {
    vike_marketdata::test_support::distinct_ohlc_bar(ts, 3.0)
}

/// A payload of every data verb but the folded `Book` (stamped with the push clock, so two queues would stamp it
/// apart), now and then a non-finite quote. Every one carries its own stamp.
fn payload(seed: u64, ts: i64) -> StreamQueuePayload {
    let mut rng = Rng(seed | 1);
    let quote = |bid: f64| {
        StreamQueuePayload::Quote(TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid,
            ask: bid + 1.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Symbol::default(),
        })
    };
    match rng.below(15) {
        0..=3 => quote(1.0),
        4 => quote(f64::NAN),
        5 | 6 => StreamQueuePayload::Trade(TickTrade {
            timestamp: ts,
            local_timestamp: 0,
            price: 1.5,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Symbol::default(),
        }),
        7 => StreamQueuePayload::BookDelta(Box::new(L2BookUpdate {
            timestamp: ts,
            local_timestamp: 0,
            sequence: 0,
            kind: L2BookUpdateKind::Delta,
            tick_size: 0.1,
            bids: vec![level(1.0)],
            asks: vec![level(1.1)],
            symbol: Symbol::default(),
        })),
        8 => StreamQueuePayload::Mark { price: 1.0, timestamp: ts },
        9 => StreamQueuePayload::Forming {
            interval: bar_interval(if rng.below(2) == 0 { "1m" } else { "5m" }),
            bar: Box::new(bar(ts)),
        },
        10 => StreamQueuePayload::BarClose {
            interval: bar_interval("1m"),
            bar: Box::new(bar(ts)),
            close_ms: None,
        },
        11 => StreamQueuePayload::Depth {
            tick_size: 0.1,
            bids: vec![level(1.0)],
            asks: vec![level(1.1)],
            timestamp: ts,
        },
        12 => StreamQueuePayload::BarCloseTick { price: 1.0, timestamp: ts },
        13 => StreamQueuePayload::Funding(Box::new(FundingRate {
            timestamp: ts,
            symbol: String::new(),
            rate: 0.0001,
            interval_ms: None,
            next_timestamp: None,
            predicted: None,
            price: None,
        })),
        _ => {
            let n = 1 + rng.below(3);
            StreamQueuePayload::Seed {
                interval: bar_interval("5m"),
                bars: (0..n).map(|i| bar(ts + i64::try_from(i).unwrap_or(0))).collect(),
                closes: Vec::new(),
            }
        }
    }
}

/// Every answer the two queues give about their state, after each step.
fn same_state(new: &StreamQueue, old: &Oracle, at: &str) {
    assert_eq!(new.stats(), old.stats(), "{at}: counters");
    assert_eq!(new.data_frames(), old.data_frames(), "{at}: data frames");
    assert_eq!(new.data_bytes(), old.data_bytes(), "{at}: data bytes");
    assert_eq!(new.control_frames(), old.control_frames(), "{at}: control frames");
    assert_eq!(new.is_empty(), old.is_empty(), "{at}: emptiness");
    for k in 1..=KEYS {
        assert_eq!(new.is_held(k), old.is_held(k), "{at}: hold of {k}");
        assert_eq!(
            new.floor_of(k, StreamLabel::Depth),
            old.floor_of(k, StreamLabel::Depth),
            "{at}: floor of {k}"
        );
        let depth = (k, StreamQueueVerb::Depth);
        assert_eq!(new.class_of(depth), old.class_of(depth), "{at}: class of {k}");
        assert_eq!(new.is_lossless(depth), old.is_lossless(depth), "{at}: rule of {k}");
        for verb in StreamQueueVerb::GAPPABLE {
            assert_eq!(new.lost(k, verb), old.lost(k, verb), "{at}: losses of {k} {verb:?}");
        }
    }
}

/// Keys the run uses: few, so they collide in the bounds, the slots and the ledger.
const KEYS: u32 = 6;

/// One seeded run of `steps` under `limits`.
fn run(seed: u64, limits: StreamQueueLimits, steps: usize) {
    let mut new = StreamQueue::new(limits);
    let mut old = Oracle::new(limits);
    let mut rng = Rng(seed);
    // What the sink would hold for each key: kept after the key is released or purged, so a stale one is pushed too.
    let mut held: [Option<StreamQueueKey>; KEYS as usize + 1] = [None; KEYS as usize + 1];
    let mut sid = 0;
    for step in 0..steps {
        let at = format!("seed {seed:#x} {limits:?} step {step}");
        let k = 1 + u32::try_from(rng.below(u64::from(KEYS))).unwrap_or(0);
        let ts = i64::try_from(step).unwrap_or(0) * 10;
        match rng.below(100) {
            0..=49 => {
                let data = rng.next();
                let (fresh, oracle) = (payload(data, ts), payload(data, ts));
                let pushed = match held[k as usize] {
                    Some(key) if rng.below(2) == 0 => {
                        let finite = fresh.is_finite();
                        new.push_data_at(key, fresh, finite)
                    }
                    _ => new.push_data(k, fresh),
                };
                assert_eq!(pushed, old.push_data(k, oracle), "{at}: push");
            }
            50..=74 => match (new.take(), old.take()) {
                (None, None) => {}
                (Some(a), Some(b)) => {
                    assert_eq!(format!("{:?}", a.gaps), format!("{:?}", b.gaps), "{at}: gaps");
                    assert_eq!(format!("{:?}", a.undo), format!("{:?}", b.undo), "{at}: undo");
                    let give_back = rng.below(8) == 0;
                    if give_back && let (Some(x), Some(y)) = (a.undo, b.undo) {
                        new.note_unsendable(x);
                        old.note_unsendable(y);
                    }
                    let (a, b) = (a.item.into_frame(), b.item.into_frame());
                    assert_eq!(format!("{a:?}"), format!("{b:?}"), "{at}: frame");
                }
                (a, b) => panic!("{at}: one queue took {a:?}, the other {b:?}"),
            },
            75..=79 => {
                let (a, b) = (new.tail_gaps(), old.tail_gaps());
                assert_eq!(format!("{a:?}"), format!("{b:?}"), "{at}: tail gaps");
            }
            80..=84 => {
                let status = || StreamQueueControl::Status {
                    k,
                    stream: StreamWordWire::Lane(StreamLabel::Quotes),
                    status: StreamStatus::Live { gap_started_timestamp_ms: None },
                };
                assert_eq!(new.push_control(status()), old.push_control(status()), "{at}: status");
            }
            85 | 86 => {
                new.hold(k);
                old.hold(k);
            }
            87..=89 => {
                sid += 1;
                let ok = || StreamQueueControl::SubscribeOk { sid, k };
                assert_eq!(new.push_control(ok()), old.push_control(ok()), "{at}: subscribe ok");
            }
            90..=92 => {
                new.release_key(k);
                old.release_key(k);
            }
            93 => {
                new.purge(k);
                old.purge(k);
            }
            94..=96 => {
                let floor = if rng.below(2) == 0 {
                    DataClientSinkDelivery::Lossless
                } else {
                    DataClientSinkDelivery::Conflatable
                };
                assert_eq!(
                    new.set_floor(k, StreamLabel::Depth, floor),
                    old.set_floor(k, StreamLabel::Depth, floor),
                    "{at}: floor"
                );
            }
            97 => {
                let delivery = || StreamQueueControl::Delivery {
                    k,
                    lane: StreamLabel::Depth,
                    class: DataClientSinkDelivery::Lossless,
                };
                assert_eq!(
                    new.push_control(delivery()),
                    old.push_control(delivery()),
                    "{at}: delivery"
                );
            }
            98 => {
                let key = || StreamQueueControl::Key { k, symbol: format!("S{k}") };
                assert_eq!(new.push_control(key()), old.push_control(key()), "{at}: key");
            }
            _ => held[k as usize] = Some(new.bind(k, Symbol::new(&format!("S{k}")))),
        }
        same_state(&new, &old, &at);
    }
    // The tail: everything left comes out the same.
    loop {
        match (new.take(), old.take()) {
            (None, None) => break,
            (Some(a), Some(b)) => {
                assert_eq!(
                    format!("{:?}", a.gaps),
                    format!("{:?}", b.gaps),
                    "seed {seed:#x}: tail gaps"
                );
                let (a, b) = (a.item.into_frame(), b.item.into_frame());
                assert_eq!(format!("{a:?}"), format!("{b:?}"), "seed {seed:#x}: tail frame");
            }
            (a, b) => panic!("seed {seed:#x}: one queue took {a:?}, the other {b:?}"),
        }
    }
    let (a, b) = (new.tail_gaps(), old.tail_gaps());
    assert_eq!(format!("{a:?}"), format!("{b:?}"), "seed {seed:#x}: last tail gaps");
}

/// **The same frames, numbers and `Gap`s as the queue it replaced, in the same order**, over long seeded runs: under a
/// bound so tight every push evicts, under one that evicts now and then, and under one that never does.
#[test]
fn the_queue_answers_as_the_queue_it_replaced_over_long_seeded_runs() {
    let quote = FRAME_OVERHEAD + std::mem::size_of::<TickQuote>();
    let tight = StreamQueueLimits { bytes: quote * 12, frames: 10, control_frames: 6 };
    let loose = StreamQueueLimits { bytes: quote * 60, frames: 24, control_frames: 4 };
    let roomy = StreamQueueLimits { bytes: 1 << 22, frames: 1 << 12, control_frames: 64 };
    for seed in [0x9E37_79B9_7F4A_7C15, 0xD1B5_4A32_D192_ED03, 0x2545_F491_4F6C_DD1D, 42] {
        for limits in [tight, loose, roomy] {
            run(seed, limits, 25_000);
        }
    }
}
