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
mod broker;
pub(super) mod broker_drain;
pub(super) mod broker_slot;
pub(super) mod broker_state;
mod broker_verbs;
pub(super) mod closed_trades;
// The per-owner closing law's judge of an operator's order at dispatch (door spec §2a).
pub(super) mod closes;
mod closing_only;
mod combo;
mod conditional;
mod conditionals;
pub(super) mod contingency;
pub(super) mod core_held;
mod funding;
pub(super) mod history;
// The in-bar facts a book asked for: its mounts' strategies note their fills' prices (`StrategyInBarFacts`).
mod data_delay;
mod delivery_window;
mod denial_streaks;
pub(super) mod dispatch;
// The EMULATED orders (decision 0275): a pegged order or a visible size the venue does not hold, worked
// by the core through one plain limit at a time.
mod emulated;
pub(in crate::runtime) mod execution_report;
mod exit;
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
pub(super) mod modify;
mod modify_rest;
pub(super) mod moment;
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
// A strategy's REBALANCE to target weights: the one law the simulator works it with, over the mount's own order seam.
pub(super) mod rebalance;
pub(crate) mod recent;
pub(crate) mod recent_order_client_ids;
mod recon_held;
mod reconcile;
pub(super) mod reconcile_pass;
mod reconcile_stops;
pub(super) mod restore;
mod ring;
pub(super) mod risk;
mod routed;
pub(super) mod routing;
mod run_loop;
pub(super) mod series;
pub(super) mod spawn;
mod status_gate;
mod strategy_drive;
mod submit;
pub(super) mod submit_facts;
pub(super) mod subscriptions;
pub(super) mod tick_rows;
mod timers;
mod views;
// A live mount's WARM START: its series' closed bars stepped through its bar hook once, every order refused.
pub(super) mod warm_start;
mod watchdog_orders;
mod write_ahead;

pub(super) mod deadman;
pub(super) mod execution_link;
// A journal STALL's halt lifts by itself once the writer has caught up (decision 0279's amendment of 2026-11-25).
pub(super) mod journal_stall;
// The trading-status cache (decision 0305): one folded status per engine and per mount, refreshed at transitions.
pub(super) mod trading_status;
