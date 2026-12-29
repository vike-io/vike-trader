//! What the observer stream holds of each publish beside its wire: the numbered recent-event twins.

use super::*;
use vike_model::orders::client_id::OrderSessionsRead;

impl PublishedFrame {
    pub(crate) fn new(wire: CoreSnapshotWire, sessions: Arc<dyn OrderSessionsRead>) -> Self {
        PublishedFrame { wire, sessions }
    }
}

/// How many recent-event twins the publisher keeps beyond the core's ring, for a capped subscriber's next frame to carry
/// the twins of the frames it was not sent. At two frames a second that is the twins of 2,000 events a second.
const EVENT_LOG_CAP: usize = 4_096;

/// **Every recent-event twin the publisher has seen** (`CoreSnapshotWire::recent_notes`, what a reader decides on and
/// the lines a screen shows are said from). The core's ring (`recent_events_cap`, 64) rolls over, so a subscriber sent
/// one frame in several would never see a twin that came and went between two of its frames: the last
/// [`EVENT_LOG_CAP`] are kept, by the number the core gave each.
#[derive(Default)]
pub(super) struct EventLog {
    /// The twins noted, oldest first, by their own `sequence` (the core numbers them from 1, rising by one).
    twins: VecDeque<RecentNoteWire>,
}

impl EventLog {
    /// Keep each twin of `twins` newer than the newest kept.
    pub(super) fn note(&mut self, twins: &[RecentNoteWire]) {
        let newest = self.twins.back().map_or(0, |twin| twin.sequence);
        self.twins.extend(twins.iter().filter(|twin| twin.sequence > newest).cloned());
        while self.twins.len() > EVENT_LOG_CAP {
            self.twins.pop_front();
        }
    }

    /// The twins numbered `from..to` this log still holds, oldest first.
    pub(super) fn twins_between(&self, from: u64, to: u64) -> Vec<RecentNoteWire> {
        self.twins.iter().filter(|twin| (from..to).contains(&twin.sequence)).cloned().collect()
    }
}
