//! A mount at run time: its doors, its not-active policy, its published rows, a sandboxed mount's mint gate, its inputs,
//! its closed trades, and the mount data a caller hands in.
//!
//! This page is the role's root: the closed trades' contract (`mount/closed_trades.rs`), the policy's contract
//! (`mount/mount_policy.rs`) and the mount data stay under it. The doors (`mount_runtime.rs`), the published rows
//! (`mount_rows.rs`), the mint gate (`mint_gate.rs`), the inputs (`inputs.rs`), the policy carried out
//! (`mount_policy.rs`) and the closed trades past the per-fill booking (`closed_trades.rs`) are under
//! `runtime/cold/`; what a hook lane pays per delivery is `crates/vike-core/src/runtime/hot/inputs.rs`'s `inputs_at`
//! and `crates/vike-core/src/runtime/hot/mount_policy.rs`, and what a delivered fill pays is
//! `crates/vike-core/src/runtime/hot/closed_trades.rs`'s `book_closed_trade`.

use super::*;

// A live mount's CLOSED TRADES (decision 0271 item 8): the simulator's ledger, booked per delivered fill.
pub(super) mod closed_trades;
// A mount's not-active policy carried out (decision 0305, verdict 8): its opening orders cancelled, `stop`, resume.
pub(super) mod mount_policy;
pub(super) mod mount_types;
