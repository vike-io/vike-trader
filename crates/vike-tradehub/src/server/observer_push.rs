//! `server::observer_push` — the observe stream's writer: a subscriber's writer that builds its own frames from the
//! publisher's newest. The owner's ruling of 2026-11-18 put both of its settings rows (the cap and the compression) in
//! the database, OFF by default ("add this to settings but by default turned off").
//!
//! ## Who it writes for
//!
//! Every subscriber (`Request::SubscribeWith`, the one subscription of protocol 6): a whole snapshot, then patches, in
//! numbers. The plain `Subscribe` / `SubscribeNewest` path of the names form went with protocol 6.
//!
//! ## What it does
//!
//! - **The cap** (`config.observer_frames_per_second`, [`crate::publish::ObserverStream::frame_gap`]): at most that many
//!   frames a second. The writer is woken by each push, but it never writes the queue: when a frame is due it builds it
//!   from the publisher's NEWEST ([`PublisherHandle::latest_frame`]), so the subscriber gets the latest state, never a
//!   backlog. Each frame is a whole snapshot (every open order and every one that ended within the hour, the positions, the
//!   trading state, the HALT sentinel, the fault), so a frame it skipped holds no fact the newest does not, BUT the
//!   recent events: the core's ring is 64 events, and an order's fill, ack, refusal or a halt is one that can roll off
//!   between two capped frames. So the typed twins of the frames this subscriber was not sent (`recent_notes`, what a
//!   reader decides on and a screen says) RIDE THE NEXT ONE, ahead of its own ([`ObserverPush::frame`], from the
//!   publisher's numbered log), and none is lost while the log holds it. Without the cap nothing is carried.
//! - **The form** (`vike_hub_protocol::frame::BodyCodec`): every frame and heartbeat goes in the form the subscription
//!   arrived in, msgpack for a client of this build (JSON for one that writes JSON).
//! - **Compression** (`config.observer_frame_compression`, for a subscriber that asked): DEFLATE, one compressor for
//!   both forms. A msgpack subscriber's body is deflated behind
//!   `vike_tradehub_client::observe_stream::MSGPACK_DEFLATE_BODY_MAGIC`; a JSON one behind
//!   `vike_tradehub_client::observe_stream::COMPRESSED_BODY_MARKER`. Not the codec's LZ4 form on this stream: deflate
//!   sends fewer bytes, whole frames and patches alike (`measure_bytes_and_time_per_publish`), over the desktop's tunnel.
//! - **The newest** (a reader that says what it read): one frame on its way, the next when the reader has read it.
//! - **Patches** (always: it changes how the state is sent, never what the reader rebuilds): a whole snapshot first,
//!   then only what changed since the frame this writer sent last (`vike_tradehub_client::observe_patch`), a new or
//!   edited bar per series instead of 300, the changed fields of an order, a position, an account. Each frame is
//!   numbered and names the one it applies to, so a reader that missed one asks again (`Request::ObserveResync`) and
//!   the next frame is whole. The diff is against what was SENT, so the cap and the newest skip frames freely. It is
//!   typed (`vike_tradehub_client::observe_patch::diff_snapshots`, the tree diff's very bytes): the writer keeps the
//!   snapshot it sent, by pointer when it sent the publisher's own, and an order or bar that did not change costs a
//!   comparison.
//! - **Numbers** (always, decision 0323 and protocol 6): the patches' identities and words are numbers
//!   (`vike_tradehub_client::observe_names`). The writer keeps what this connection was told (`NamesOut`) and puts what
//!   a frame names that it was not told inside that frame (`SnapshotPatchWire::names`); a resync's whole frame is told
//!   whole again. The words are this process's one table (`crate::publish::observe_words`); a whole frame's
//!   declaration says the process's identity, a patch's not.
//!
//! ## What it does not touch
//!
//! The trading core, its strategy lanes and every control path: this runs on the subscriber's own connection thread,
//! after the publisher's one arc-swap load of the core's published snapshot, and the publisher's push never blocks on it
//! (`crate::publish`'s module doc). A `Request::Snapshot` is answered as before.

use std::borrow::Cow;
use std::collections::HashSet;
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::ops::Range;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use vike_hub_protocol::frame::{
    BodyCodec, decode_body, encode_reply, read_frame_raw, write_reply_as,
};
use vike_tradehub_client::observe_names::NamesOut;
use vike_tradehub_client::observe_patch;
use vike_tradehub_client::observe_stream::{compress_body, deflate_msgpack_body, frame_body};
use vike_tradehub_client::proto::{
    ObserveSubscriptionWire, Request, Response, SeriesKeyWire, SnapshotPatchWire,
};
use vike_tradehub_client::wire::{BarSeriesWire, RecentNoteWire};

use crate::publish::{PublishedFrame, PublisherHandle, PublisherSubscription, ShapedWake};

use super::{LinkPolicy, WRITER_RECV_TIMEOUT, log_push_write_end, write_all_flush};

/// What a subscriber asked of its stream ([`super::run_push_writer`]'s argument).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PushShape {
    /// It says what it has read and is sent the newest next.
    pub(super) newest: bool,
    /// It reads a compressed body.
    pub(super) compressed: bool,
    /// The bar series it shows (`None`: every series), until it says otherwise.
    pub(super) series: Option<Vec<SeriesKeyWire>>,
    /// The form its frames go in: the one its subscription arrived in.
    pub(super) codec: BodyCodec,
}

impl PushShape {
    /// A `SubscribeWith`, which arrived in `codec`'s form.
    pub(super) fn asked(subscription: &ObserveSubscriptionWire, codec: BodyCodec) -> Self {
        PushShape {
            newest: subscription.newest,
            compressed: subscription.compressed,
            series: subscription.series.clone(),
            codec,
        }
    }
}

/// **One subscriber's frame builder**: what the node's rows and the subscriber's asks make of the publisher's newest.
pub(super) struct ObserverPush {
    /// Carry the twins of the frames not sent (the cap is on).
    carry: bool,
    /// The form the frames are written in: the subscription's ([`PushShape::codec`]), JSON or msgpack.
    codec: BodyCodec,
    /// Deflate the body: the row is on AND the subscriber asked for compression.
    deflate: bool,
    /// The number after the newest recent-event twin (`CoreSnapshotWire::recent_notes`) this subscriber was sent.
    sent_twins_end: Option<u64>,
    /// What this subscriber was sent last ([`Patching`]).
    patching: Patching,
    /// The bar series this subscriber shows; `None` is every series.
    series: Option<HashSet<SeriesKeyWire>>,
    /// What this connection was told of the names its numbers stand for.
    names: NamesOut,
}

/// A patched subscription's side of the stream: the snapshot it was sent last, and the number of that frame.
#[derive(Default)]
struct Patching {
    /// The snapshot the subscriber holds, as this writer sent it (the publisher's own frame when it was sent unchanged,
    /// so no copy); `None` before the first frame and after a resync, so the next frame is whole.
    sent: Option<Arc<PublishedFrame>>,
    /// The number of the last frame sent (0 before the first).
    frame: u64,
}

impl ObserverPush {
    pub(super) fn new(shape: &PushShape, publisher: &PublisherHandle) -> Self {
        let stream = publisher.observer_stream();
        let (codec, deflate) = Self::form(shape.codec, shape.compressed && stream.compression);
        ObserverPush {
            carry: stream.frame_gap().is_some(),
            codec,
            deflate,
            sent_twins_end: None,
            patching: Patching::default(),
            series: shape.series.clone().map(HashSet::from_iter),
            names: NamesOut::new(
                vike_tradehub_client::observe_names::process(),
                crate::publish::observe_words::words(),
            ),
        }
    }

    /// What a subscription in `connection`'s form is written in, and whether it is deflated, when it is `compress`ed:
    /// JSON or msgpack (a subscription in the codec's LZ4 form is written msgpack: this stream's one compressor is
    /// deflate), deflated when compressed.
    fn form(connection: BodyCodec, compress: bool) -> (BodyCodec, bool) {
        match connection {
            BodyCodec::Json => (BodyCodec::Json, compress),
            BodyCodec::Msgpack | BodyCodec::MsgpackLz4 => (BodyCodec::Msgpack, compress),
        }
    }

    /// The subscriber shows `series` now (`None`: every series).
    pub(super) fn show(&mut self, series: Option<Vec<SeriesKeyWire>>) {
        self.series = series.map(HashSet::from_iter);
    }

    /// The reader missed a frame: the next one is whole, and told whole again.
    pub(super) fn resync(&mut self) {
        self.patching.sent = None;
        self.names.forget();
    }

    /// The whole frame to write for `latest`. `missed` answers the recent-event twins numbered in its range
    /// ([`PublisherHandle::missed`]).
    pub(super) fn frame(
        &mut self,
        latest: &Arc<PublishedFrame>,
        missed: impl FnOnce(Range<u64>) -> Vec<RecentNoteWire>,
    ) -> io::Result<Arc<Vec<u8>>> {
        // The twins by the core's own numbers: after the last one sent, before the frame's oldest.
        let twins = latest.wire.recent_notes.as_deref().unwrap_or_default();
        let twins_missed = match (self.sent_twins_end, twins.first()) {
            (Some(sent), Some(first)) if self.carry && sent < first.sequence => {
                sent..first.sequence
            }
            _ => 0..0,
        };
        let carried_twins = if twins_missed.is_empty() { Vec::new() } else { missed(twins_missed) };
        let carries = !carried_twins.is_empty();
        // A frame with no twin: the core has kept none, and its first is numbered 1.
        self.sent_twins_end = Some(twins.last().map_or(1, |twin| twin.sequence + 1));
        // A series the subscriber does not show keeps its key and sends no bar, so the reader still knows it is there.
        // Typed on both sides: the subscriber's key was read once when its request came, the series' is the frame's.
        let hidden = |key: &BarSeriesWire| {
            self.series.as_ref().is_some_and(|shown| {
                !shown.contains(&SeriesKeyWire {
                    venue: key.venue,
                    symbol: key.symbol,
                    interval: key.interval,
                })
            })
        };
        let filters = latest
            .wire
            .bars
            .iter()
            .any(|s| hidden(s) && (!s.closed.is_empty() || s.forming.is_some()));
        let wire = if !carries && !filters {
            Cow::Borrowed(&latest.wire)
        } else {
            let mut wire = latest.wire.clone();
            if let Some(notes) = &mut wire.recent_notes {
                notes.splice(0..0, carried_twins);
            }
            for series in wire.bars.iter_mut().filter(|s| hidden(s)) {
                series.closed = Vec::new();
                series.forming = None;
            }
            Cow::Owned(wire)
        };
        let shown = match wire {
            Cow::Borrowed(_) => Arc::clone(latest),
            Cow::Owned(wire) => Arc::new(PublishedFrame::new(wire, Arc::clone(&latest.sessions))),
        };
        // The patch made inside the writer's numbered scope over the frame's order table (the core's), carrying what it
        // names that this connection was not told.
        let patching = &mut self.patching;
        let (patch, due) = self.names.write(&latest.sessions, || patching.next(shown));
        let mut patch = patch?;
        if let Response::SnapshotPatch(patched) = &mut patch {
            patched.names = due.map(Box::new);
        }
        Ok(Arc::new(framed(self.codec, self.deflate, &patch)?))
    }
}

/// `response` as the whole frame the writer sends: in `codec`'s form, deflated when `deflate`.
fn framed(codec: BodyCodec, deflate: bool, response: &Response) -> io::Result<Vec<u8>> {
    match (deflate, codec) {
        (true, BodyCodec::Json) => {
            let json = serde_json::to_vec(response)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            frame_body(&compress_body(&json))
        }
        (true, _) => frame_body(&deflate_msgpack_body(&encode_reply(codec, response)?[4..])),
        (false, _) => {
            let mut frame = Vec::new();
            write_reply_as(&mut frame, codec, response)?;
            Ok(frame)
        }
    }
}

impl Patching {
    /// The next `Response::SnapshotPatch`: what changed since the frame sent last, or the whole of `shown` when nothing
    /// was sent or the reader resynced. Made inside a `NamesOut`'s scope, so its tree is numbers; the caller adds the
    /// `names` it declares.
    fn next(&mut self, shown: Arc<PublishedFrame>) -> io::Result<Response> {
        let patch = match &self.sent {
            Some(sent) => observe_patch::diff_snapshots(&sent.wire, &shown.wire)
                .map(|patch| patch.unwrap_or_else(|| serde_json::json!({}))),
            None => observe_patch::whole(&shown.wire),
        }
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let base = self.sent.is_some().then_some(self.frame);
        self.frame += 1;
        self.sent = Some(shown);
        Ok(Response::SnapshotPatch(Box::new(SnapshotPatchWire {
            frame: self.frame,
            base,
            patch,
            names: None,
        })))
    }
}

/// [`super::run_push_writer`]: the subscriber's writer here, and a thread hearing its reader.
pub(super) fn run_shaped(
    stream: &mut TcpStream,
    publisher: &PublisherHandle,
    peer: Option<SocketAddr>,
    policy: LinkPolicy,
    shape: PushShape,
) {
    let subscription = publisher.subscribe_shaped();
    let reads = match spawn_reader(stream, &subscription) {
        Ok(reads) => reads,
        Err(e) => {
            tracing::warn!(?peer, error = %e, "vike-tradehub observe: no reader of the subscriber's words, closing");
            return;
        }
    };
    write_shaped(stream, publisher, &subscription, peer, policy, &shape);
    // A read parked on this socket ends only here.
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = reads.join();
}

/// The thread that hears a shaped subscriber's reader until the socket ends; nothing else reads this connection now. A
/// frame it cannot decode is passed over, as the session passes one over.
fn spawn_reader(
    stream: &TcpStream,
    subscription: &PublisherSubscription,
) -> io::Result<thread::JoinHandle<()>> {
    let mut read_half = stream.try_clone()?;
    read_half.set_read_timeout(None)?;
    let words = subscription.reader_words();
    thread::Builder::new().name("th-observer-words".into()).spawn(move || {
        while let Ok(body) = read_frame_raw(&mut read_half) {
            match decode_body(&body) {
                Ok(Request::FrameRead) => words.say(|w| w.read = true),
                Ok(Request::ObserveResync) => words.say(|w| w.resync = true),
                Ok(Request::ObserveSeries { series }) => words.say(|w| w.series = Some(series)),
                _ => {}
            }
        }
    })
}

/// TESTS ONLY: each shaped frame's write, by the peer it went to, stamped on the writer's own clock (the stamp the cap
/// reads), so a test reads the cap's pacing where it is decided and not through a reader's scheduling: a reader woken late
/// once read two frames 186 ms apart that this writer wrote 250 ms apart (#3654's CI).
#[cfg(test)]
pub(super) static FRAMES_WRITTEN: std::sync::Mutex<Vec<(SocketAddr, Instant)>> =
    std::sync::Mutex::new(Vec::new());

/// The shaped writer's loop: a frame when one is due and something is new, a heartbeat when the socket has been quiet for
/// one, until a write fails or the publisher stops.
fn write_shaped(
    stream: &mut TcpStream,
    publisher: &PublisherHandle,
    subscription: &PublisherSubscription,
    peer: Option<SocketAddr>,
    policy: LinkPolicy,
    shape: &PushShape,
) {
    let gap = publisher.observer_stream().frame_gap();
    let mut push = ObserverPush::new(shape, publisher);
    // Something the subscriber has not been sent: a push (the subscribe's own counts), or a word that changes the frame.
    let mut pending = false;
    // A frame is on its way to a reader that says what it read, and unread.
    let mut on_its_way = false;
    let mut last_frame: Option<Instant> = None;
    let mut last_write = Instant::now();
    loop {
        // With a frame held back by the cap, wake when it is due rather than at the next push; one waiting for the
        // reader's word is woken by the word itself.
        let until_due = gap
            .zip(last_frame)
            .map(|(gap, at)| gap.saturating_sub(at.elapsed()))
            .filter(|_| pending && !(shape.newest && on_its_way))
            .unwrap_or(WRITER_RECV_TIMEOUT);
        match subscription
            .wait_shaped(until_due.clamp(Duration::from_millis(1), WRITER_RECV_TIMEOUT))
        {
            ShapedWake::Closed => {
                tracing::info!(?peer, "vike-tradehub observe: publisher stopped, closing push");
                return;
            }
            ShapedWake::Woke { framed, words } => {
                pending |= framed;
                if words.read {
                    on_its_way = false;
                }
                if words.resync {
                    push.resync();
                    pending = true;
                }
                if let Some(series) = words.series {
                    push.show(series);
                    pending = true;
                }
            }
        }
        let cap_allows = gap.zip(last_frame).is_none_or(|(gap, at)| at.elapsed() >= gap);
        if pending
            && cap_allows
            && !(shape.newest && on_its_way)
            && let Some(latest) = publisher.latest_frame()
        {
            let written = push
                .frame(&latest, |twins| publisher.missed(twins))
                .and_then(|frame| write_all_flush(stream, &frame));
            if let Err(e) = written {
                log_push_write_end(&e, peer, "push write", policy.push_write_timeout);
                return;
            }
            pending = false;
            on_its_way = shape.newest;
            last_frame = Some(Instant::now());
            last_write = Instant::now();
            #[cfg(test)]
            if let (Some(peer), Some(at)) = (peer, last_frame) {
                FRAMES_WRITTEN
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((peer, at));
            }
        } else if last_write.elapsed() >= policy.observe_heartbeat {
            if let Err(e) = write_reply_as(stream, shape.codec, &Response::Pong) {
                log_push_write_end(&e, peer, "heartbeat write", policy.push_write_timeout);
                return;
            }
            last_write = Instant::now();
        }
    }
}

#[path = "observer_push_tests.rs"]
#[cfg(test)]
mod observer_push_tests;
