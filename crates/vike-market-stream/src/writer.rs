//! The stream session's WRITER thread: the only thread that writes to the session's socket after the
//! `DataOpened` reply, and the only one that serializes a frame.
//!
//! It drains `crate::sink::DataClientSinkStream::next`: frames in emission order, the `Gap`s the queue owes
//! in front of them, a `Heartbeat` after the stated period of silence or on a client `Ping`, and the
//! closing `Bye`. A write that blocks past the socket's write timeout (a peer that has stopped reading)
//! or fails ends the session; nothing on this thread is ever waited for by a venue pump.
//!
//! # Lapses
//!
//! A LAPSE is one overflow EPISODE the reader lost frames in, not one `Gap` frame: ONE overflow holes
//! every busy `(key, verb)` at once (three hot symbols times three lossless verbs is nine `Gap`s), and
//! the queue discloses each at the first survivor of its own lane, so the `Gap`s of one overflow arrive
//! as a burst. An EPISODE is the run of disclosures that start inside `lapse_episode` of the FIRST one
//! (an anchored window, not a sliding one: a laggard that never recovers still opens a new episode
//! every `lapse_episode`). Every `Gap` is still written, and so is its `GapStart` at the receiver;
//! only the COUNT changes. More than `lapse_budget` episodes inside `lapse_window` ends the session
//! with `StreamByeReason::TooSlow` (after the gap that opened the episode that crossed the budget), and the
//! datahub's client reconnects and re-seeds. A session that keeps losing frames is being lied to more
//! slowly, so it is cut off rather than served an ever-staler stream. (Counting per `Gap` made one
//! overflow across three symbols a session close: `lapses=9` against a budget of 8.)
//!
//! # Batching
//!
//! The writer encodes frames into ONE buffer and writes the buffer with ONE `write_all` (one `sendto`)
//! instead of a write per frame: on the 2026-10-14 the CI box box the per-frame syscall was 54% of the
//! tube's CPU. The bytes are the same length-prefixed frames in the same order, `Gap`s and the closing
//! `Bye` included. A batch ends when the queue runs DRY (the writer never waits for more frames: the
//! last frame queued is written at once), or at `BATCH_FRAMES` frames, `BATCH_BYTES` bytes, or when its
//! oldest frame has waited `BATCH_AGE`; so a frame is delayed by at most the time to encode the frames in
//! front of it in its batch. A write fault now loses the batch, not one frame: the session ends either
//! way and the receiver discloses every held key as a `GapStart`.
//!
//! # Binary tick bodies and the key's name
//!
//! On every session a quote, trade or book delta is written as its KEYED `crate::binary_ticks` body (the key and the
//! session venue's code, `DataClientSinkStream::venue_code`; the key's own name left out), and a mark, candle-close
//! tick or depth frame as its version-1 body, in the same batch and order. Every other frame, and a tick that codec
//! cannot carry, is the session's codec form, with the key's own name left out of a tick, a bar or a funding row
//! there too (`crate::keyed::mark`, against the name the queue keeps on the key's row: `StreamQueueTake::name`).
//!
//! # A frame the writer cannot send
//!
//! A frame is serialized HERE, so this is where a frame over `GATEWAY_DOWN_FRAME_CEILING_BYTES` is found.
//! The client would treat a longer frame as a framing fault that kills the session, so it is not sent:
//! a lossless frame is taken back from the delivery books and becomes a hole (`Queue::note_unsendable`),
//! disclosed like any other; the incident is logged at `error`.
//!
//! **A `Seed` is the one frame that is cut to fit instead.** A REST warm-up is up to a thousand bars
//! (binance, bybit, aster, deribit), about 150 KB of JSON, and the strategy lane's 128 KiB ceiling was
//! sized for a book: dropping it meant the maker started with no bar history. A seed over the ceiling goes
//! out as its NEWEST bars that fit (`Batch::put_seed`, logged at `warn` with the count left out): the
//! consumer replaces its series with the seed and the newest bars are the ones a warm-up needs. A seed
//! that fits is unchanged, byte for byte.
//!
//! **A `BarFill` is split instead, never cut**: every bar of it is a close the consumer missed. A fill over the
//! ceiling goes out as consecutive parts, oldest first, each on the fill's one sequence and each but the last saying
//! `more` (`Batch::put_fill`); the receiver hands them on as one fill. A fill with a bar no frame can carry is
//! refused whole, a hole like any other.

use std::io::{self, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, Symbol};

use vike_hub_protocol::frame::{BodyCodec, MSGPACK_BODY_MAGIC, encode_reply};

use crate::binary_ticks::{encode_binary_tick_into, encode_keyed_tick_into};
use crate::frame::encode_capped_in;
use crate::keyed::{BarOut, mark};
use crate::queue::{StreamQueueItem, StreamQueuePayload, StreamQueueTake};
use crate::sink::{DataClientSinkStream, StreamSinkNext};
use crate::wire::{StreamByeReason, StreamDown};

/// What the writer is configured with.
#[derive(Debug, Clone, Copy)]
pub struct StreamWriterConfig {
    /// The heartbeat period stated in `DataOpened`: a `Heartbeat` after this much silence.
    pub heartbeat: Duration,
    /// Overflow EPISODES allowed inside `lapse_window` (see the module doc).
    pub lapse_budget: u64,
    /// The window the budget is counted in.
    pub lapse_window: Duration,
    /// How long after the first `Gap` of an episode further `Gap`s still belong to it.
    pub lapse_episode: Duration,
    /// The longest frame the peer reads (the gatewayhub's `GATEWAY_DOWN_FRAME_CEILING_BYTES`): a frame over it
    /// is not sent.
    pub down_frame_ceiling_bytes: u32,
    /// The form every frame is written in (`vike_hub_protocol::frame::BodyCodec`): the form of the session's open, which the
    /// ceiling is counted in too.
    pub codec: BodyCodec,
}

/// The most frames one batch carries before it is written.
const BATCH_FRAMES: usize = 64;
/// The most bytes one batch carries before it is written (a frame that crosses it ends the batch).
const BATCH_BYTES: usize = 64 * 1024;
/// The longest the first frame of a batch waits for the batch to be written, however many frames are
/// still queued behind it.
const BATCH_AGE: Duration = Duration::from_micros(250);
/// A buffer that a very large frame grew past this is replaced by a small one after the write, so
/// an idle session does not pin the biggest frame it ever sent.
const BATCH_KEEP_BYTES: usize = 4 * BATCH_BYTES;

/// The body length of `msg` in the plain form `codec` (JSON, or msgpack behind its magic), or `None` when it does not
/// encode: what the seed cut counts.
fn plain_body_len(codec: BodyCodec, msg: &impl Serialize) -> Option<usize> {
    encode_reply(codec, msg).ok().map(|frame| frame.len() - 4)
}

/// The refusal of a frame a row of which is already named the key's left-out marker (`crate::keyed::mark` answered
/// `false`): `InvalidData`, so it is dropped before its first byte and a lossless one disclosed as a hole, never sent
/// as the key's name.
fn named_the_key_name() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "a row of the frame is named the key's left-out marker, so it cannot cross as itself",
    )
}

/// The frames the writer has encoded and not yet written: ONE `write_all` per batch instead of one
/// per frame. See the module doc's "Batching".
struct Batch<W: Write> {
    out: W,
    buffer: Vec<u8>,
    frames: usize,
    /// When the oldest buffered frame was encoded.
    since: Option<Instant>,
    ceiling: u32,
    codec: BodyCodec,
}

impl<W: Write> Batch<W> {
    fn new(out: W, ceiling: u32, codec: BodyCodec) -> Self {
        Self {
            out,
            buffer: Vec::with_capacity(BATCH_BYTES + 4096),
            frames: 0,
            since: None,
            ceiling,
            codec,
        }
    }

    fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// Encode `frame` after the buffered ones. `InvalidData` (over the ceiling) adds nothing.
    fn put(&mut self, frame: &StreamDown) -> io::Result<()> {
        self.put_encoded(frame)
    }

    /// [`Batch::put`] for a data frame (the module doc's "Binary tick bodies and the key's name"): a per-tick frame
    /// as its binary body (keyed with the session venue's code `venue_code`, the key alone where the tick names
    /// exactly the key's `name`), anything else, or a tick that codec cannot carry, in the codec form with the key's
    /// own name left out.
    fn put_data(
        &mut self,
        mut frame: StreamDown,
        venue_code: Option<u8>,
        name: Option<Symbol>,
    ) -> io::Result<()> {
        let encoded = match venue_code {
            Some(code) => {
                encode_keyed_tick_into(&mut self.buffer, &frame, self.ceiling, code, name)
            }
            None => encode_binary_tick_into(&mut self.buffer, &frame, self.ceiling),
        };
        if encoded {
            self.frames += 1;
            self.since.get_or_insert_with(Instant::now);
            return Ok(());
        }
        if let Some(name) = name
            && !mark(&mut frame, name)
        {
            return Err(named_the_key_name());
        }
        self.put_encoded(&frame)
    }

    /// A folded book as the `StreamDown::Book` frame it is, serialized from the queue's `Arc` itself
    /// ([`BookRef`]): `StreamQueueItem::into_frame` deep-copies the whole book into a `Box` just to serialize it.
    fn put_book(&mut self, k: u32, seq: u64, book: &L2Book) -> io::Result<()> {
        self.put_encoded(&ByRef::book(BookRef { k, sequence: seq, book }))
    }

    /// A seed as the `StreamDown::Seed` it is, serialized from the queue's own bars ([`SeedRef`]), their key's own
    /// name already left out (`crate::keyed::mark`). Over the ceiling it is cut to the newest bars that fit; `Ok`
    /// carries how many OLDER bars were left out (`0`: the whole seed). `InvalidData` (not even one bar fits) adds
    /// nothing. A trade-count seed's `closes` (index for index with `bars`, empty for a time seed) are cut with
    /// their bars.
    fn put_seed(
        &mut self,
        k: u32,
        seq: u64,
        interval: BarInterval,
        bars: &[Bar],
        closes: &[i64],
    ) -> io::Result<usize> {
        let err = match self.put_encoded(&ByRef::seed(SeedRef {
            k,
            sequence: seq,
            interval,
            bars,
            closes,
        })) {
            Ok(()) => return Ok(0),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => e,
            Err(e) => return Err(e),
        };
        // The body is the empty frame plus each bar and a comma between them (compact JSON), or the empty frame,
        // each bar and an array head of at most four more bytes (msgpack: the comma per bar covers it). Counted
        // in the PLAIN form: an LZ4 reply is never longer than its plain msgpack, magic and all.
        let plain = match self.codec {
            BodyCodec::Json => BodyCodec::Json,
            BodyCodec::Msgpack | BodyCodec::MsgpackLz4 => BodyCodec::Msgpack,
        };
        let Some(mut used) = plain_body_len(
            plain,
            &ByRef::seed(SeedRef { k, sequence: seq, interval, bars: &[], closes: &[] }),
        ) else {
            return Err(err);
        };
        // A count seed's `closes` key and brackets, which the empty frame skips: 12 bytes of JSON, fewer in msgpack.
        if !closes.is_empty() {
            used = used.saturating_add(16);
        }
        // A bar's own bytes: its body less the msgpack magic the empty frame already counts.
        let magic = if plain == BodyCodec::Json { 0 } else { MSGPACK_BODY_MAGIC.len() };
        let mut kept = 0;
        for (i, bar) in bars.iter().enumerate().rev() {
            let mut one = plain_body_len(plain, &BarOut(bar)).map_or(usize::MAX, |n| n - magic);
            // ...and its close with the comma before it.
            if let Some(close) = closes.get(i) {
                let close = plain_body_len(plain, close).map_or(usize::MAX, |n| n - magic);
                one = one.saturating_add(close).saturating_add(1);
            }
            used = used.saturating_add(one).saturating_add(usize::from(kept > 0));
            if used > self.ceiling as usize {
                break;
            }
            kept += 1;
        }
        if kept == 0 {
            return Err(err);
        }
        let tail = &bars[bars.len() - kept..];
        let closes = closes.get(closes.len().saturating_sub(kept)..).unwrap_or_default();
        self.put_encoded(&ByRef::seed(SeedRef { k, sequence: seq, interval, bars: tail, closes }))?;
        Ok(bars.len() - kept)
    }

    /// A fill as one `StreamDown::BarFill`, or over the ceiling as consecutive parts of it, oldest first (each part
    /// the longest head of the rest that fits, found by halving), every part on the fill's `seq` and each but the
    /// last saying `more`. Its bars' key name is already left out (`crate::keyed::mark_bars`). An error (a bar that
    /// fits no frame alone) takes back every part already put, so a refused fill adds nothing. Built from owned
    /// frames: a fill is once per reconnect, so the copy is no hot-path cost.
    fn put_fill(
        &mut self,
        k: u32,
        seq: u64,
        interval: BarInterval,
        bars: &[Bar],
    ) -> io::Result<()> {
        let (len, frames, since) = (self.buffer.len(), self.frames, self.since);
        let mut rest = bars;
        while !rest.is_empty() {
            let mut take = rest.len();
            loop {
                let (part, after) = rest.split_at(take);
                let frame = StreamDown::BarFill {
                    k,
                    sequence: seq,
                    interval,
                    bars: part.to_vec(),
                    more: !after.is_empty(),
                };
                match self.put_encoded(&frame) {
                    Ok(()) => {
                        rest = after;
                        break;
                    }
                    // Any error here is the encoder's refusal of a frame too big, which adds nothing.
                    Err(_) if take > 1 => take /= 2,
                    Err(e) => {
                        self.buffer.truncate(len);
                        self.frames = frames;
                        self.since = since;
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }

    fn put_encoded(&mut self, frame: &impl Serialize) -> io::Result<()> {
        encode_capped_in(&mut self.buffer, self.codec, frame, self.ceiling)?;
        self.frames += 1;
        self.since.get_or_insert_with(Instant::now);
        Ok(())
    }

    /// Whether the batch must be written now, though more may be queued: it is as big as it may be, or
    /// its oldest frame has waited `BATCH_AGE`.
    fn full(&self, now: Instant) -> bool {
        self.frames >= BATCH_FRAMES
            || self.buffer.len() >= BATCH_BYTES
            || self.since.is_some_and(|s| now.saturating_duration_since(s) >= BATCH_AGE)
    }

    /// Write what is buffered, in one `write_all`. The buffer is emptied whatever the outcome: after a
    /// fault the session is over and a retry could only write half a batch twice.
    fn flush(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let result = self.out.write_all(&self.buffer).and_then(|()| self.out.flush());
        self.buffer.clear();
        if self.buffer.capacity() > BATCH_KEEP_BYTES {
            self.buffer = Vec::with_capacity(BATCH_BYTES + 4096);
        }
        self.frames = 0;
        self.since = None;
        result
    }
}

/// A `StreamDown` frame written from BORROWED parts: `StreamDown`'s own coded form, its variant's code (binary) or
/// name (readable) as a one-entry map over `payload`, the variant's fields. The bytes are `StreamDown`'s, byte for
/// byte in both forms (`writer_tests.rs`'s `..._serialized_by_reference_is_the_stream_down_..._byte_for_byte`), so a
/// rename or a code moved in `StreamDown` fails those tests and not a client.
struct ByRef<P> {
    code: u32,
    name: &'static str,
    payload: P,
}

impl<'a> ByRef<SeedRef<'a>> {
    fn seed(payload: SeedRef<'a>) -> Self {
        ByRef { code: StreamDown::SEED_CODE, name: "Seed", payload }
    }
}

impl<'a> ByRef<BookRef<'a>> {
    fn book(payload: BookRef<'a>) -> Self {
        ByRef { code: StreamDown::BOOK_CODE, name: "Book", payload }
    }
}

impl<P: Serialize> Serialize for ByRef<P> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let readable = serializer.is_human_readable();
        let mut map = serializer.serialize_map(Some(1))?;
        if readable {
            map.serialize_entry(self.name, &self.payload)?;
        } else {
            map.serialize_entry(&self.code, &self.payload)?;
        }
        map.end()
    }
}

/// `StreamDown::Book`'s fields over a borrowed book.
#[derive(Serialize)]
struct BookRef<'a> {
    k: u32,
    sequence: u64,
    book: &'a L2Book,
}

/// `StreamDown::Seed`'s fields over borrowed bars, so a cut seed is a slice of the queue's own `Vec` and not a copy.
#[derive(Serialize)]
struct SeedRef<'a> {
    k: u32,
    sequence: u64,
    #[serde(with = "crate::wire::interval")]
    interval: BarInterval,
    #[serde(with = "crate::keyed::bars")]
    bars: &'a [Bar],
    #[serde(skip_serializing_if = "<[i64]>::is_empty")]
    closes: &'a [i64],
}

/// Write the batch and stamp the write; `false` (after the log line) when the session must end.
fn flush<W: Write>(out: &mut Batch<W>, last_write: &mut Instant, session: u64) -> bool {
    match out.flush() {
        Ok(()) => {
            *last_write = Instant::now();
            true
        }
        Err(e) => {
            tracing::info!(session, error = %e, "vike-gatewayhub stream: write fault; closing");
            false
        }
    }
}

/// The writer loop. Returns when the session is over; the socket is shut down on the way out, which is
/// what wakes the reader thread parked on it.
pub fn run_writer(
    mut stream: TcpStream,
    sink: &DataClientSinkStream,
    config: StreamWriterConfig,
    session: u64,
) {
    drive(&mut stream, sink, config, session);
    // However the loop ended, nothing more is queued and the reader must wake.
    sink.finish(None);
    let _ = stream.shutdown(Shutdown::Both);
}

/// The loop of [`run_writer`] over any sink of bytes (the tests count its writes).
fn drive<W: Write>(w: W, sink: &DataClientSinkStream, config: StreamWriterConfig, session: u64) {
    let mut out = Batch::new(w, config.down_frame_ceiling_bytes, config.codec);
    let mut last_write = Instant::now();
    let mut lapses = Lapses::new(Instant::now());
    'session: loop {
        // With frames buffered the writer never waits: it takes what is queued NOW and writes the moment
        // the queue is dry, so batching adds no latency to a frame that is the last one queued.
        let wait = if out.is_empty() {
            config.heartbeat.saturating_sub(last_write.elapsed())
        } else {
            Duration::ZERO
        };
        match sink.next(wait) {
            StreamSinkNext::Frame(taken) => {
                let StreamQueueTake { gaps, item, undo, name } = taken;
                if !gaps.is_empty() && !lapse(&mut out, &gaps, &mut lapses, &config) {
                    break 'session;
                }
                let put = match item {
                    StreamQueueItem::Data {
                        k,
                        sequence: seq,
                        payload: StreamQueuePayload::Book(book),
                    } => out.put_book(k, seq, &book),
                    StreamQueueItem::Data {
                        k,
                        sequence: seq,
                        payload: StreamQueuePayload::Seed { interval, mut bars, closes },
                    } => {
                        if let Some(name) = name
                            && !crate::keyed::mark_bars(&mut bars, name)
                        {
                            Err(named_the_key_name())
                        } else {
                            out.put_seed(k, seq, interval, &bars, &closes).map(|left_out| {
                                if left_out > 0 {
                                    tracing::warn!(
                                        session,
                                        k,
                                        interval = %interval,
                                        kept = bars.len() - left_out,
                                        left_out,
                                        ceiling = config.down_frame_ceiling_bytes,
                                        "vike-gatewayhub stream: a seed was over the frame ceiling; its \
                                         newest bars were sent and the older ones left out"
                                    );
                                }
                            })
                        }
                    }
                    StreamQueueItem::Data {
                        k,
                        sequence: seq,
                        payload: StreamQueuePayload::BarFill { interval, mut bars },
                    } => {
                        if let Some(name) = name
                            && !crate::keyed::mark_bars(&mut bars, name)
                        {
                            Err(named_the_key_name())
                        } else {
                            out.put_fill(k, seq, interval, &bars)
                        }
                    }
                    item => out.put_data(item.into_frame(), sink.venue_code(), name),
                };
                match put {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                        // Refused before its first byte: the stream is in step, the frame is a hole.
                        tracing::error!(
                            session,
                            error = %e,
                            "vike-gatewayhub stream: a frame could not be sent and was dropped; \
                             a lossless one is disclosed as a Gap"
                        );
                        if let Some(undo) = undo {
                            sink.note_unsendable(undo);
                        }
                    }
                    Err(e) => {
                        tracing::info!(session, error = %e, "vike-gatewayhub stream: write fault; closing");
                        break 'session;
                    }
                }
                if out.full(Instant::now()) && !flush(&mut out, &mut last_write, session) {
                    break 'session;
                }
            }
            StreamSinkNext::Gaps(gaps) => {
                if !lapse(&mut out, &gaps, &mut lapses, &config)
                    || !flush(&mut out, &mut last_write, session)
                {
                    break 'session;
                }
            }
            StreamSinkNext::Heartbeat => {
                if out.put(&StreamDown::Heartbeat).is_err()
                    || !flush(&mut out, &mut last_write, session)
                {
                    break 'session;
                }
            }
            StreamSinkNext::Idle => {
                // The queue is dry: whatever is buffered goes out now.
                if !out.is_empty() {
                    if !flush(&mut out, &mut last_write, session) {
                        break 'session;
                    }
                } else if last_write.elapsed() >= config.heartbeat
                    && (out.put(&StreamDown::Heartbeat).is_err()
                        || !flush(&mut out, &mut last_write, session))
                {
                    break 'session;
                }
            }
            StreamSinkNext::End(reason) => {
                if let Some(reason) = reason {
                    let _ = out.put(&StreamDown::Bye(reason));
                }
                break 'session;
            }
        }
    }
    // Every way out of the loop but a write fault leaves frames the peer is owed (the `Bye`, the frames
    // before a refused `Gap`): they go out, in order. After a fault the buffer is already empty.
    let _ = out.flush();
}

/// The lapse counter: overflow EPISODES inside the budget window (see the module doc).
#[derive(Debug)]
struct Lapses {
    /// Where the current budget window began.
    window_start: Instant,
    /// Where the current episode began; `None` before the first disclosure of the window.
    episode_start: Option<Instant>,
    /// Episodes counted in the current window.
    count: u64,
}

impl Lapses {
    fn new(now: Instant) -> Self {
        Self { window_start: now, episode_start: None, count: 0 }
    }

    /// A disclosure begins at `now`: the episodes counted so far INCLUDING it. A disclosure inside
    /// `config.lapse_episode` of its episode's first one is the same episode and adds nothing.
    fn note(&mut self, now: Instant, config: &StreamWriterConfig) -> u64 {
        if now.saturating_duration_since(self.window_start) >= config.lapse_window {
            *self = Self::new(now);
        }
        let same_episode = self
            .episode_start
            .is_some_and(|s| now.saturating_duration_since(s) < config.lapse_episode);
        if !same_episode {
            self.episode_start = Some(now);
            self.count = self.count.saturating_add(1);
        }
        self.count
    }
}

/// Buffer the gaps of one disclosure and count it (it adds a lapse only when it opens an episode).
/// `false` when the session must end: a gap that cannot be encoded, or the lapse budget crossed (the
/// `TooSlow` bye is buffered and written here, after the gaps that precede it).
fn lapse<W: Write>(
    out: &mut Batch<W>,
    gaps: &[StreamDown],
    lapses: &mut Lapses,
    config: &StreamWriterConfig,
) -> bool {
    let count = lapses.note(Instant::now(), config);
    for gap in gaps {
        if out.put(gap).is_err() {
            return false;
        }
    }
    if count > config.lapse_budget {
        let _ = out.put(&StreamDown::Bye(StreamByeReason::TooSlow { lapses: count }));
        let _ = out.flush();
        tracing::info!(
            lapses = count,
            "vike-gatewayhub stream: closed (too slow - gap disclosures over budget)"
        );
        return false;
    }
    true
}

#[cfg(test)]
#[path = "writer_tests.rs"]
mod writer_tests;
