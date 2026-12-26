//! COLD: the rare code of the roles whose backtest path is under `runtime/hot/`, one file a role of the same name: what
//! runs only in a named rare state (`crates/vike-core/CLAUDE.md`'s "Hot and cold: where a field or a state goes"), and
//! the live-only code, which carries no `#[cold]` for being here (the live path is `runtime_latency`'s to judge).
//!
//! The fence is the compiler: no body here is forced into a hot caller (`clippy::inline_always` is denied).
//!
//! **The safety switches** live here whole, with no hot half: the silence dead-man (`deadman.rs`), the trade link
//! (`execution_link.rs`), the journal stall (`journal_stall.rs`) and the trading-status cache (`trading_status.rs`,
//! its reads too: a backtest's order reaches them only past the status gate's rare word).
#![deny(clippy::inline_always)]

use super::*;

pub(super) mod account_change;
pub(super) mod apply;
pub(super) mod assemble;
pub(super) mod bar_grid;
pub(super) mod boot_restore;
pub(super) mod broker_drain;
pub(super) mod closed_trades;
mod combo;
mod conditional;
mod conditionals;
pub(super) mod core_held;
mod funding;
pub(super) mod history;
// The in-bar facts a book asked for: its mounts' strategies note their fills' prices (`StrategyInBarFacts`).
mod data_delay;
mod denial_streaks;
pub(super) mod dispatch;
pub(in crate::runtime) mod execution_report;
pub(super) mod held_release;
mod hooks;
mod in_bar_facts;
pub(super) mod ingest;
pub(super) mod inputs;
mod journal_records;
pub(super) mod journaling;
pub(super) mod late_join;
mod liveness;
pub(super) mod mint_gate;
mod moment;
pub(super) mod mount_policy;
pub(super) mod mount_rows;
mod mount_runtime;
mod mount_unlatch;
mod order_client_id_labels;
mod order_events;
mod order_facts;
mod order_list;
mod plans;
mod publish;
pub(crate) mod recent;
pub(crate) mod recent_order_client_ids;
mod recon_held;
mod reconcile;
pub(super) mod reconcile_pass;
mod reconcile_stops;
pub(super) mod restore;
mod ring;
pub(super) mod risk;
pub(super) mod routing;
mod run_loop;
mod series;
pub(super) mod spawn;
mod status_gate;
mod submit;
pub(super) mod submit_facts;
mod subscriptions;
mod tick_rows;
mod timers;
mod views;
mod write_ahead;

pub(super) mod deadman;
pub(super) mod execution_link;
// A journal STALL's halt lifts by itself once the writer has caught up (decision 0279's amendment of 2026-11-25).
pub(super) mod journal_stall;
// The trading-status cache (decision 0305): one folded status per engine and per mount, refreshed at transitions.
pub(super) mod trading_status;
