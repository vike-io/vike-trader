//! **The `grid_changes` class** (decision 0337): the gatewayhub's grid detector hands the datahub every DIFFERENCE it
//! saw between a venue's grid and the datahub's kept row, and the datahub says when it has recorded one.
//!
//! [`Request::GridChangesOpen`](super::Request::GridChangesOpen) answered
//! [`Response::GridChangesOpened`](super::Response::GridChangesOpened) switches the socket: after it the daemon writes
//! [`GridChangesDown`] and the client writes [`GridChangesUp`]. `Scope::Read` (the datahub's key, as its catalog lane
//! is), gated by [`FEATURE_GATEWAY_GRID_CHANGES`](super::FEATURE_GATEWAY_GRID_CHANGES), an additive class (decision
//! 0112): an older daemon answers the open with `Response::Error` and keeps the connection.
//!
//! * **Only a difference crosses.** A read that matches the datahub's row sends nothing.
//! * **Every unrecorded difference is sent again on every new stream**, the latest of each symbol, so a datahub that
//!   restarted (or a stream that broke) loses none; within one stream a symbol's difference is sent once, and again
//!   only when the venue moved it once more.
//! * **A [`GridRecorded`] ends the symbol's SUPERSEDED window**: the daemon signs any order on it again (it signs only
//!   orders on the announced grid meanwhile) and its lent cells take the datahub's row.
//! * Numbers on the binary form (the owner's rule of 2026-12-02): every enum here crosses msgpack as its code
//!   (`vike_hub_protocol::coded_enum!`) and a venue as its code (`vike_model::venues::venue_coded`); JSON keeps the
//!   words.

use serde::{Deserialize, Serialize};
use vike_model::{Instrument, SymbolProperties, Venue};

/// Whether the venue lists the symbol as of the read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum GridStatus {
    /// Listed, on [`GridChange::properties`].
    Listed,
    /// The venue no longer lists it (its one-instrument read answered no such instrument, or its whole list holds no
    /// row of it); [`GridChange::properties`] is the datahub's last row, for the record.
    Delisted,
}

vike_hub_protocol::coded_enum!(GridStatus { Listed = 0, Delisted = 1 });

/// What found the difference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum GridChangeCause {
    /// The periodic pass over the watched symbols (every four hours).
    Periodic,
    /// A venue's own grid event (polymarket's `tick_size_change`, ctrader's symbol-changed event, fxcm's offers).
    Event,
    /// The re-read a venue's reject of an order on the symbol asked for.
    Reject,
    /// A mount's read of a symbol the datahub holds no row of (decision 0337's auto-fetch).
    Start,
}

vike_hub_protocol::coded_enum!(GridChangeCause { Periodic = 0, Event = 1, Reject = 2, Start = 3 });

/// **One difference** between what the venue states for a symbol and the datahub's kept row of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridChange {
    /// The venue.
    #[serde(with = "vike_model::venues::venue_coded")]
    pub venue: Venue,
    /// The symbol, in the engine's spelling (the user name the kept row is found by, `vike_catalog::kept_row_of`).
    pub symbol: String,
    /// The grid the venue states now, in the venue's units (the kept row's).
    pub properties: SymbolProperties,
    /// Listed or not.
    pub status: GridStatus,
    /// When the daemon saw it, epoch ms.
    pub seen_ms: i64,
    /// What found it.
    pub cause: GridChangeCause,
    /// The venue's whole row as read, when the read gave one: what a NEW instrument's row is written from. `None` for a
    /// grid-only difference (an event's values, an account list's grid), which the datahub writes over its own row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<Instrument>,
}

/// **The datahub recorded a symbol's difference** (its kept list's row is written, its stamp moved).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridRecorded {
    /// The venue.
    #[serde(with = "vike_model::venues::venue_coded")]
    pub venue: Venue,
    /// The symbol, as the [`GridChange`] named it.
    pub symbol: String,
    /// The kept list's version stamp after the write (for the logs; the daemon reads the row itself).
    pub stamp: i64,
}

/// A daemon frame on a `grid_changes` socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum GridChangesDown {
    /// One difference. BOXED: a row is several hundred bytes and the other variant none.
    Change(Box<GridChange>),
    /// Written after the stated heartbeat period of silence.
    Heartbeat,
}

vike_hub_protocol::coded_enum!(GridChangesDown { Change = 0, Heartbeat = 1 });

/// A client frame on a `grid_changes` socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum GridChangesUp {
    /// The datahub recorded this difference.
    Recorded(GridRecorded),
}

vike_hub_protocol::coded_enum!(GridChangesUp { Recorded = 0 });
