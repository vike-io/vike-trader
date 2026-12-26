//! **The two halves of one ring and the host's waker**: [`RingShmWriter::send`] and [`RingShmReader::recv`], the
//! counters, the word copies and the waits of the crate doc, every word touched through the one atomic view
//! (`RingShm::cells`). The peer is UNTRUSTED (the crate doc's rules): nothing here indexes what it did not check,
//! computes a position from a shared word, or panics on what it reads; a fault is sticky.
//!
//! ```text
//! producer send(kind, payload):              consumer recv:
//!   t = tail.load(Acquire)        // peer's    h = head.load(Acquire)                // peer's
//!   t forward, never past head_p, else FAULT   h - tail_p <= N, else FAULT
//!   head_p - t == N: FULL (a fault)            h == tail_p: spin, then sleep (below)
//!   write slot[head_p % N] (Relaxed)           copy slot[tail_p % N]'s head, judge it, copy its payload
//!   head_p += 1; head.store(Release)           tail_p += 1; tail.store(Release)
//!   fence(SeqCst)                              sleep: wait.store(1); fence(SeqCst); h moved? else futex_wait(wait, 1)
//!   wait != 0: wait.store(0); futex_wake
//! ```
//!
//! The two `SeqCst` fences are the sleep handshake (Dekker): the producer stores its head and then reads `wait`, the
//! consumer stores `wait` and then reads the head, so at least one sees the other and a wake-up is never lost.

#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustix::thread::futex;

use crate::layout::{
    Ring, SLOT_CELLS, SLOT_COUNT, SLOT_HEAD_CELLS, SLOT_PAYLOAD, SPURIOUS_WAKES_MAX,
};
use crate::region::{RingCells, RingShm};
use crate::{Recv, RingShmFault, SlotKind, Wait};

/// Whether this process may spin at all: it has two CPUs or more. Read once (the child reads it before its jail).
pub(crate) fn may_spin() -> bool {
    static SPIN: OnceLock<bool> = OnceLock::new();
    *SPIN.get_or_init(|| std::thread::available_parallelism().is_ok_and(|n| n.get() >= 2))
}

/// The producer half of one ring. Its head lives HERE and is only published.
pub struct RingShmWriter {
    region: Arc<RingShm>,
    ring: Ring,
    /// The next position this side writes at.
    head: u32,
    /// The peer's tail as last read: it may move forward, never back, never past `head`.
    tail: u32,
    fault: Option<RingShmFault>,
}

impl RingShmWriter {
    pub(crate) fn new(region: Arc<RingShm>, ring: Ring, start: u32) -> RingShmWriter {
        RingShmWriter { region, ring, head: start, tail: start, fault: None }
    }

    /// Publish one slot of `kind` with `payload` (empty for every kind but [`SlotKind::Message`]), and wake the
    /// consumer if it sleeps (one futex call; none while it spins).
    ///
    /// # Errors
    /// A payload over [`SLOT_PAYLOAD`] (the caller's to send on its socket instead), a peer's tail out of its bounds,
    /// or every slot full: a [`RingShmFault`], sticky.
    pub fn send(&mut self, kind: SlotKind, payload: &[u8]) -> Result<(), RingShmFault> {
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        let sent = self.put(kind, payload);
        if let Err(fault) = &sent {
            self.fault = Some(fault.clone());
        }
        sent
    }

    fn put(&mut self, kind: SlotKind, payload: &[u8]) -> Result<(), RingShmFault> {
        let room = if kind == SlotKind::Message { SLOT_PAYLOAD } else { 0 };
        let len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
        if payload.len() > room {
            return Err(RingShmFault::Len(len));
        }
        let region = Arc::clone(&self.region);
        let cells = region.ring(self.ring);
        let seen = cells.tail.load(Ordering::Acquire);
        if seen.wrapping_sub(self.tail) > self.head.wrapping_sub(self.tail) {
            return Err(RingShmFault::Counter { what: "tail", seen, held: self.tail });
        }
        self.tail = seen;
        if self.head.wrapping_sub(seen) as usize >= SLOT_COUNT {
            return Err(RingShmFault::Full);
        }
        let (head, body) = slot(&cells, self.head)?;
        let [seq, length, code, zero, ..] = head;
        seq.store(self.head, Ordering::Relaxed);
        length.store(len, Ordering::Relaxed);
        code.store(kind.code(), Ordering::Relaxed);
        zero.store(0, Ordering::Relaxed);
        for (cell, chunk) in body.iter().zip(payload.chunks(4)) {
            let mut word = [0u8; 4];
            for (to, from) in word.iter_mut().zip(chunk) {
                *to = *from;
            }
            cell.store(u32::from_le_bytes(word), Ordering::Relaxed);
        }
        self.head = self.head.wrapping_add(1);
        cells.head.store(self.head, Ordering::Release);
        wake_sleeper(cells.wait);
        Ok(())
    }
}

/// The consumer half of one ring. Its tail lives HERE and is only published.
pub struct RingShmReader {
    region: Arc<RingShm>,
    ring: Ring,
    /// The next position this side reads at.
    tail: u32,
    /// The host's: set by its [`RingShmWake`], so a wake from another thread ends the wait as [`Recv::Poked`]. `None` on
    /// the child, which nothing but its producer wakes.
    poked: Option<Arc<AtomicBool>>,
    fault: Option<RingShmFault>,
}

impl RingShmReader {
    pub(crate) fn new(
        region: Arc<RingShm>,
        ring: Ring,
        start: u32,
        poked: Option<Arc<AtomicBool>>,
    ) -> RingShmReader {
        RingShmReader { region, ring, tail: start, poked, fault: None }
    }

    /// Whether a slot is published and not taken: one atomic load, so a host that asked nothing finds what it was not
    /// asked to read.
    #[must_use]
    pub fn pending(&self) -> bool {
        self.region.ring(self.ring).head.load(Ordering::Acquire) != self.tail
    }

    /// The next slot: its payload copied into `out` (cleared first; at most [`SLOT_PAYLOAD`] bytes, so a buffer made
    /// with that capacity never grows), its kind answered. Waits as `wait` says: spin, then sleep on the futex until a
    /// slot comes, the deadline passes ([`Recv::Timeout`]) or the host's waker pokes ([`Recv::Poked`]). A slot
    /// published before a poke is taken first.
    ///
    /// # Errors
    /// The peer's head out of its bounds, a slot whose position, kind or length does not hold, or more than
    /// [`SPURIOUS_WAKES_MAX`] wake-ups with no progress: a [`RingShmFault`], sticky.
    pub fn recv(&mut self, out: &mut Vec<u8>, wait: &Wait) -> Result<Recv, RingShmFault> {
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        let got = self.wait_for(out, wait);
        if let Err(fault) = &got {
            self.fault = Some(fault.clone());
        }
        got
    }

    /// The slot at the tail if one is published, else the host's poke (taken) if one came. The poke is read BEFORE the
    /// slot, so a slot published before the poke is always the one answered (the poke kept for the next call); read
    /// after, a slot published between the two reads was answered as the poke, and a caller that then reads the
    /// poke's news (the child's end) never took that slot.
    fn take_or_poked(
        &mut self,
        cells: &RingCells<'_>,
        out: &mut Vec<u8>,
    ) -> Result<Option<Recv>, RingShmFault> {
        let poked = self.poked.as_ref().filter(|p| p.load(Ordering::Acquire));
        if let Some(got) = take(cells, &mut self.tail, out)? {
            return Ok(Some(got));
        }
        Ok(poked.is_some_and(|p| p.swap(false, Ordering::SeqCst)).then_some(Recv::Poked))
    }

    fn wait_for(&mut self, out: &mut Vec<u8>, wait: &Wait) -> Result<Recv, RingShmFault> {
        let region = Arc::clone(&self.region);
        let cells = region.ring(self.ring);
        let spin = if may_spin() { wait.spin } else { Duration::ZERO };
        let started = Instant::now();
        let spun = started.checked_add(spin).unwrap_or(started);
        let past = |now: Instant| wait.deadline.is_some_and(|deadline| now >= deadline);
        let mut turn: u32 = 0;
        loop {
            if let Some(got) = self.take_or_poked(&cells, out)? {
                return Ok(got);
            }
            if turn & 63 == 0 {
                let now = Instant::now();
                if past(now) {
                    return Ok(Recv::Timeout);
                }
                if now >= spun {
                    break;
                }
            }
            turn = turn.wrapping_add(1);
            std::hint::spin_loop();
        }
        let mut spurious: u32 = 0;
        loop {
            cells.wait.store(1, Ordering::Relaxed);
            fence(Ordering::SeqCst);
            if let Some(got) = self.take_or_poked(&cells, out)? {
                cells.wait.store(0, Ordering::Relaxed);
                return Ok(got);
            }
            let timeout = match wait.deadline {
                None => None,
                Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                    Some(left) if !left.is_zero() => futex::Timespec::try_from(left).ok(),
                    _ => {
                        cells.wait.store(0, Ordering::Relaxed);
                        return Ok(Recv::Timeout);
                    }
                },
            };
            // Its own end (a wake, `EAGAIN` for a word already cleared, `EINTR`, `ETIMEDOUT`) is judged below by what
            // moved, never by the call's answer: the word is the peer's to write too.
            let _ = futex::wait(cells.wait, futex::Flags::empty(), 1, timeout.as_ref());
            cells.wait.store(0, Ordering::Relaxed);
            if let Some(got) = self.take_or_poked(&cells, out)? {
                return Ok(got);
            }
            if past(Instant::now()) {
                return Ok(Recv::Timeout);
            }
            spurious = spurious.saturating_add(1);
            if spurious > SPURIOUS_WAKES_MAX {
                return Err(RingShmFault::Spurious(spurious));
            }
        }
    }
}

/// Take the slot at `tail` if one is published: copy its head, judge it, copy exactly its payload's words into `out`,
/// then free it. `None` when nothing is published.
fn take(
    cells: &RingCells<'_>,
    tail: &mut u32,
    out: &mut Vec<u8>,
) -> Result<Option<Recv>, RingShmFault> {
    let head = cells.head.load(Ordering::Acquire);
    let ahead = head.wrapping_sub(*tail);
    if ahead == 0 {
        return Ok(None);
    }
    if ahead as usize > SLOT_COUNT {
        return Err(RingShmFault::Counter { what: "head", seen: head, held: *tail });
    }
    let (words, body) = slot(cells, *tail)?;
    let [seq, length, code, ..] = words;
    let (seq, len, code) =
        (seq.load(Ordering::Relaxed), length.load(Ordering::Relaxed), code.load(Ordering::Relaxed));
    if seq != *tail {
        return Err(RingShmFault::Seq { seen: seq, held: *tail });
    }
    let kind = SlotKind::from_code(code).ok_or(RingShmFault::Kind(code))?;
    let room = if kind == SlotKind::Message { SLOT_PAYLOAD } else { 0 };
    let bytes = len as usize;
    if bytes > room {
        return Err(RingShmFault::Len(len));
    }
    out.clear();
    for cell in body.iter().take(bytes.div_ceil(4)) {
        out.extend_from_slice(&cell.load(Ordering::Relaxed).to_le_bytes());
    }
    out.truncate(bytes);
    *tail = tail.wrapping_add(1);
    cells.tail.store(*tail, Ordering::Release);
    Ok(Some(match kind {
        SlotKind::Message => Recv::Message,
        SlotKind::OnSocket => Recv::OnSocket,
        SlotKind::Close => Recv::Close,
    }))
}

/// The slot of position `at` (its low bits, from this side's own counter): its head words and its payload's.
fn slot<'a>(
    cells: &RingCells<'a>,
    at: u32,
) -> Result<(&'a [AtomicU32; SLOT_HEAD_CELLS], &'a [AtomicU32]), RingShmFault> {
    let index = at as usize & (SLOT_COUNT.wrapping_sub(1));
    cells
        .slots
        .get(index)
        .and_then(|slot: &[AtomicU32; SLOT_CELLS]| slot.split_first_chunk::<SLOT_HEAD_CELLS>())
        .ok_or(RingShmFault::Counter { what: "slot", seen: at, held: at })
}

/// Wake the consumer sleeping on `wait`, if it says it sleeps: the producer's half of the handshake (the module doc).
fn wake_sleeper(wait: &AtomicU32) {
    fence(Ordering::SeqCst);
    if wait.load(Ordering::Relaxed) != 0 {
        wait.store(0, Ordering::Relaxed);
        // A SHARED futex (no `PRIVATE`): the sleeper is another process. Its answer (how many woke) is not needed.
        let _ = futex::wake(wait, futex::Flags::empty(), 1);
    }
}

/// The host's waker of its from-child reader, held by other threads (the socket's reader, the proxy's close): it pokes
/// the reader ([`Recv::Poked`]) and wakes it if it sleeps, so a socket frame or a stop is seen at once, not at the
/// deadline.
#[derive(Clone)]
pub struct RingShmWake {
    region: Arc<RingShm>,
    poked: Arc<AtomicBool>,
}

impl RingShmWake {
    pub(crate) fn new(region: Arc<RingShm>, poked: Arc<AtomicBool>) -> RingShmWake {
        RingShmWake { region, poked }
    }

    /// Poke the host's reader and wake it if it sleeps.
    pub fn wake(&self) {
        self.poked.store(true, Ordering::SeqCst);
        wake_sleeper(self.region.ring(Ring::FromChild).wait);
    }
}
