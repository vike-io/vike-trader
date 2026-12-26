//! **One progress frame for every long reply** (decision 0078's amendment of 2026-12-10): a reply that may take longer
//! than a client should wait in silence is preceded by progress frames, each a promise that ANOTHER frame (progress, or
//! the answer) follows within its stated `next_in_ms`. A client arms its idle bound per frame from that promise
//! ([`stall_bound`]), so work that keeps reporting runs as long as it takes and a wedged or vanished server is still
//! called dead.
//!
//! The rule began as the gatewayhub's fetch heartbeat (`vike_gatewayhub_client::proto::FetchProgress`, whose fetch
//! fields its own wire keeps) and is the hubs' since a second hub waits the same way: the backtesthub's job answer
//! (`vike_backtesthub_client::proto::Request::JobResult`). The cadence a server keeps ([`PROGRESS_EVERY`]), the floor
//! and ceiling a client believes ([`PROGRESS_STALL_FLOOR`], [`PROGRESS_NEXT_IN_CEILING`]) and the fold
//! ([`stall_bound`]) are defined here once for both; [`HubProgress`] is the frame a hub with no fields of its own
//! sends.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How often a server owes a running long reply a frame: one at once, then at least one every this long. EMITTED BY A
/// TIMER, not by the work's own steps: one step (a venue call, a store read) can block for many seconds, and the
/// client's stall bound is read against this cadence.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(5);

/// The FLOOR of the client's idle bound on a progress-framed reply: `max(PROGRESS_STALL_FLOOR, 3 × next_in_ms)`
/// ([`stall_bound`]). A reply that keeps sending frames is never clipped; only a wedged or vanished server is called
/// dead.
pub const PROGRESS_STALL_FLOOR: Duration = Duration::from_secs(30);

/// The most a stated `next_in_ms` is believed: one minute. The bound is `max(floor, 3 × next_in_ms)`, so an unbounded
/// promise would switch the stall detector off; a cadence over this is clamped DOWN.
pub const PROGRESS_NEXT_IN_CEILING: Duration = Duration::from_secs(60);

const _: () = assert!(
    PROGRESS_STALL_FLOOR.as_millis() >= 3 * PROGRESS_EVERY.as_millis(),
    "the stall floor must allow at least THREE missed progress beats: one missed beat is a loaded box, not a dead \
     server"
);
const _: () = assert!(
    PROGRESS_NEXT_IN_CEILING.as_millis() >= PROGRESS_EVERY.as_millis(),
    "the stated-cadence ceiling must admit the cadence the protocol itself specifies"
);

/// The idle bound against the next frame of a progress-framed reply: `max(floor, 3 × next_in_ms)`, the stated cadence
/// believed up to [`PROGRESS_NEXT_IN_CEILING`] and no further, so a server cannot switch the detector off.
#[must_use]
pub fn stall_bound(floor: Duration, next_in_ms: u64) -> Duration {
    let ceiling = u64::try_from(PROGRESS_NEXT_IN_CEILING.as_millis()).unwrap_or(u64::MAX);
    floor.max(Duration::from_millis(next_in_ms.min(ceiling).saturating_mul(3)))
}

/// [`PROGRESS_EVERY`] in the milliseconds a frame states.
#[must_use]
pub fn progress_every_ms() -> u64 {
    u64::try_from(PROGRESS_EVERY.as_millis()).unwrap_or(u64::MAX)
}

/// Whether the long work behind a reply is waiting or working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum ProgressState {
    /// Accepted and waiting (a queue, a budget, a lock).
    Queued,
    /// Working.
    Running,
}

/// One progress frame of a long reply: what the work is doing, for how long, and the server's promise of the next
/// frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct HubProgress {
    /// Waiting or working.
    pub state: ProgressState,
    /// Milliseconds since the server accepted the work.
    pub elapsed_ms: u64,
    /// **The server's promise: another frame of this reply within this many milliseconds.** The client arms
    /// [`stall_bound`] over it, so the cadence needs no compile-time agreement between independently deployed binaries.
    pub next_in_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bound believes a stated cadence up to the ceiling, never below the floor.
    #[test]
    fn the_stall_bound_is_three_beats_between_the_floor_and_the_ceiling() {
        assert_eq!(stall_bound(PROGRESS_STALL_FLOOR, 1_000), PROGRESS_STALL_FLOOR);
        assert_eq!(stall_bound(PROGRESS_STALL_FLOOR, 20_000), Duration::from_secs(60));
        assert_eq!(stall_bound(PROGRESS_STALL_FLOOR, u64::MAX), PROGRESS_NEXT_IN_CEILING * 3);
        assert_eq!(progress_every_ms(), 5_000);
    }

    /// The frame's bytes are the wire.
    #[test]
    fn the_progress_frame_is_pinned_to_its_json_bytes() {
        let frame =
            HubProgress { state: ProgressState::Running, elapsed_ms: 1200, next_in_ms: 5000 };
        let bytes = r#"{"state":"Running","elapsed_ms":1200,"next_in_ms":5000}"#;
        assert_eq!(serde_json::to_string(&frame).unwrap(), bytes);
        assert_eq!(serde_json::from_str::<HubProgress>(bytes).unwrap(), frame);
    }
}
