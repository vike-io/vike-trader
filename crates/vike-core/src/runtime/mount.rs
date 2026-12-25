//! A mount at run time: its doors, its not-active policy, its published rows, a sandboxed mount's mint gate, its inputs,
//! its closed trades, and the mount data a caller hands in.

use super::*;

// A live mount's CLOSED TRADES (decision 0271 item 8): the simulator's ledger, booked per delivered fill.
pub(super) mod closed_trades;
// A live mount's INPUTS (decision 0271's live half): opened at mount, fed on the bar lane, read as of
// the decision's close, a stale one holding opening orders.
pub(super) mod inputs;
// A sandboxed mount's mint gate: the core mints no id for it while one of its events is in flight (decision 0313).
pub(super) mod mint_gate;
// A mount's not-active policy carried out (decision 0305, verdict 8): its opening orders cancelled, `stop`, resume.
pub(super) mod mount_policy;
pub(super) mod mount_rows;
mod mount_runtime;
pub(super) mod mount_types;
