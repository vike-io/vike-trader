//! **A venue's own grid event, told to the process's grid detector** (decision 0337's instant path): a bridge that hears
//! the venue state a symbol's grid with no read of its own asked for it (ctrader's `ProtoOASymbolChangedEvent`, whose
//! re-read the session makes anyway; an fxcm Offers row its price poll reads anyway) calls [`announce`], and the
//! gatewayhub's detector compares it with the datahub's row and hands over a difference.
//!
//! The shape is [`crate::read_budget`]'s: the gatewayhub installs ONE sink at boot, and a process with none (a test
//! driver, a tool) drops every event. No detector type crosses a layer: the sink takes the venue, the symbol (the
//! engine's spelling, the user name its kept row is found by) and the grid the venue states. ⚠ Only the grid fields
//! an event venue states are read off it (tick, lot, minimum and maximum size); the rest of the row stays the
//! datahub's. A bridge calls it only when the grid MOVED since it last told one (or the first time it sees a symbol):
//! the sink reads the datahub's row each time.

use std::sync::OnceLock;

use vike_model::{SymbolProperties, Venue};

/// What a sink is told: `(venue, symbol, the grid the venue states now)`.
pub type GridEventSink = Box<dyn Fn(Venue, &str, SymbolProperties) + Send + Sync>;

static SINK: OnceLock<GridEventSink> = OnceLock::new();

/// Give this process its grid detector. The first one stands: a daemon has one.
pub fn install(sink: GridEventSink) {
    let _ = SINK.set(sink);
}

/// The venue stated `grid` for `symbol`; a process with no sink drops it.
pub fn announce(venue: Venue, symbol: &str, grid: SymbolProperties) {
    if let Some(sink) = SINK.get() {
        sink(venue, symbol, grid);
    }
}
