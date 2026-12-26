//! **A shared-memory ring between the tradehub and ONE sandboxed strategy child** (decision 0281's reopener: "a MAPPED
//! region ... measured faster than the pipe"). The live mount's per-hook event goes one way and the child's reply the
//! other through memory both processes map, so a hook crosses with no `read`/`write` and, while both sides spin, no
//! system call at all.
//! It names no `vike-*` crate: what crosses is bytes, the child pipe's codec, which its user
//! (`vike-tradehub-core`'s `remote_strategy`) encodes and decodes.
//!
//! - **The region** ([`RingShmHost::create`]): one sealed `memfd` per child (`SHRINK | GROW | SEAL` before any other
//!   process holds it, so no page under either mapping can vanish and no access can `SIGBUS`), close-on-exec, mapped
//!   `MAP_SHARED`. The hub hands it to the child as fd 1 and the child maps it before its jail
//!   ([`RingShmChild::attach`], which refuses a header or a size that is not this build's). `src/layout.rs` is the
//!   map: a header page, then two rings of [`SLOT_COUNT`] slots of [`SLOT_BYTES`].
//! - **The counters** are `u32` positions that wrap. Each side keeps its OWN counter privately and only PUBLISHES it:
//!   the producer's head with `Release`, the consumer's tail with `Release` after its copy; each reads the peer's with
//!   `Acquire`. A slot is four words (its position, its length, its [`SlotKind`], zero), padding to 64 bytes, then the
//!   payload.
//! - **Waiting** ([`RingShmReader::recv`]): spin for the caller's budget ([`Wait::spin`], none on a one-CPU process),
//!   then sleep on a SHARED futex word the consumer sets before it sleeps. A producer calls the kernel only when that
//!   word says the consumer sleeps (a `SeqCst` fence pair on each side, so a wake-up is never lost), so a hook whose
//!   consumer still spins costs no system call.
//!
//! # The peer is UNTRUSTED (the child runs a user's code)
//!
//! Each rule is a code rule of `src/ring.rs` and a test of its own:
//! 1. **Atomic-only access.** The one view of the mapping is `&[AtomicU32; _]` (`src/region.rs`'s `RingShm::cells`, THE
//!    one `unsafe` site). No API returns a reference or a pointer into it; a read fills the caller's buffer. So every
//!    access of this process is atomic, whatever the peer writes and whenever.
//! 2. **Private counters.** Every index this side computes comes from its own counter, never from a shared word.
//! 3. **Bounds on the peer's counters**: its head at most [`SLOT_COUNT`] ahead of this side's tail; its tail never
//!    backwards and never past this side's head. Out of bounds is [`RingShmFault::Counter`].
//! 4. **Copy, then validate, then use only the copy**: the slot's head words are copied first and judged (position,
//!    kind, length), then exactly the payload's words are copied into the caller's buffer. No value is read twice from
//!    shared memory, so a check and its use cannot diverge; a torn copy is a message the peer could have sent.
//! 5. **A malformed slot is a refusal, never a panic**: `src/ring.rs` denies indexing, unchecked arithmetic, `unwrap`,
//!    `expect` and `panic`, and a fault is STICKY (every later call answers it).
//! 6. **Bounded effort**: every host wait ends at its deadline, the spin at its budget, and more than
//!    [`SPURIOUS_WAKES_MAX`] wake-ups with no progress in one wait are [`RingShmFault::Spurious`]. Nothing is allocated
//!    from a peer's number: a payload is at most [`SLOT_PAYLOAD`] bytes.
//!
//! What a fault means is the caller's: the tradehub reads it as the child's "garbage" (kill, nothing applied, restart).
//!
//! # Off Linux
//!
//! The types exist (so a caller compiles unchanged) but none can be made: [`RingShmHost::create`] refuses, and the
//! caller's spawn takes its pipe (`src/off_linux.rs`).

#![warn(clippy::undocumented_unsafe_blocks)]
#![warn(clippy::allow_attributes)]

use std::time::{Duration, Instant};

mod layout;

pub use layout::{SLOT_BYTES, SLOT_COUNT, SLOT_PAYLOAD, SPURIOUS_WAKES_MAX};

#[cfg(target_os = "linux")]
mod region;
#[cfg(target_os = "linux")]
mod ring;
#[cfg(target_os = "linux")]
pub use region::{RingShmChild, RingShmHost};
#[cfg(target_os = "linux")]
pub use ring::{RingShmReader, RingShmWake, RingShmWriter};

// Beside `ring`, not under it: its module denies what a test does (indexing, `expect`).
#[cfg(all(test, target_os = "linux"))]
mod ring_tests;

#[cfg(not(target_os = "linux"))]
mod off_linux;
#[cfg(not(target_os = "linux"))]
pub use off_linux::{RingShmChild, RingShmHost, RingShmReader, RingShmWake, RingShmWriter};

/// What a slot carries: its kind code is the slot's third word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    /// A message whose payload is the slot's own bytes.
    Message = 1,
    /// A message too big for a slot, sent on the caller's socket BEFORE this slot was published: the reader takes
    /// exactly one frame from the socket, so the ring stays the one ordered channel. No payload.
    OnSocket = 2,
    /// The producer is done: the ring's twin of an end of stream. No payload.
    Close = 3,
}

impl SlotKind {
    /// The kind's code, the slot's third word.
    #[must_use]
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// The kind of `code`, `None` for a code no kind has (a refusal: [`RingShmFault::Kind`]).
    #[must_use]
    pub const fn from_code(code: u32) -> Option<SlotKind> {
        match code {
            1 => Some(SlotKind::Message),
            2 => Some(SlotKind::OnSocket),
            3 => Some(SlotKind::Close),
            _ => None,
        }
    }
}

/// How one [`RingShmReader::recv`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recv {
    /// A [`SlotKind::Message`]: the caller's buffer holds its payload, exactly.
    Message,
    /// A [`SlotKind::OnSocket`]: the next message is on the socket.
    OnSocket,
    /// A [`SlotKind::Close`]: the producer is done.
    Close,
    /// The wait's deadline passed with nothing published.
    Timeout,
    /// The host's [`RingShmWake`] woke it: something the caller watches beside the ring may have moved (a socket frame,
    /// a stop). Not a spurious wake-up.
    Poked,
}

/// How long one [`RingShmReader::recv`] may spin and wait.
#[derive(Debug, Clone, Copy)]
pub struct Wait {
    /// How long it spins before it sleeps; none on a process with one CPU, where the spinner would hold the CPU its
    /// peer needs.
    pub spin: Duration,
    /// When it gives up ([`Recv::Timeout`]); `None` waits until a slot comes.
    pub deadline: Option<Instant>,
}

/// Why a ring is refused: what the peer did, in the words of the caller's "garbage" row. Sticky: a reader or writer that
/// answered one answers it to every later call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RingShmFault {
    /// A counter of the peer's out of its bounds (`what`: `head` or `tail`): the value `seen`, this side's own `held`.
    Counter { what: &'static str, seen: u32, held: u32 },
    /// A slot whose position word is not the position it was read at.
    Seq { seen: u32, held: u32 },
    /// A slot whose kind code no [`SlotKind`] has.
    Kind(u32),
    /// A slot whose length is over [`SLOT_PAYLOAD`], or not zero on a kind that carries no payload.
    Len(u32),
    /// Every slot still holds a message the peer has not taken.
    Full,
    /// More than [`SPURIOUS_WAKES_MAX`] wake-ups with no progress in one wait.
    Spurious(u32),
}

impl std::fmt::Display for RingShmFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RingShmFault::Counter { what, seen, held } => {
                write!(f, "the peer's {what} {seen} is out of bounds (this side holds {held})")
            }
            RingShmFault::Seq { seen, held } => {
                write!(f, "a slot of position {seen} read at {held}")
            }
            RingShmFault::Kind(code) => write!(f, "a slot of kind {code}, which no kind has"),
            RingShmFault::Len(len) => write!(f, "a slot of {len} bytes, over its kind's room"),
            RingShmFault::Full => f.write_str("every slot is full: the peer takes nothing"),
            RingShmFault::Spurious(wakes) => {
                write!(f, "{wakes} wake-ups with nothing published, over {SPURIOUS_WAKES_MAX}")
            }
        }
    }
}

impl std::error::Error for RingShmFault {}
