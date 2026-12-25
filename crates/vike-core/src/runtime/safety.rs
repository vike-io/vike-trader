//! The core's safety switches: the silence and link dead-men, the trade link, the journal stall, the trading-status cache.

use super::*;

pub(super) mod deadman;
pub(super) mod execution_link;
// A journal STALL's halt lifts by itself once the writer has caught up (decision 0279's amendment of 2026-11-25).
pub(super) mod journal_stall;
// The trading-status cache (decision 0305): one folded status per engine and per mount, refreshed at transitions.
pub(super) mod trading_status;
