//! HOT: the backtest path, one file a role: what a usual run (`crates/vike-core/CLAUDE.md`'s "Hot and cold: where a field
//! or a state goes") runs on every bar, step, quote, order or fill. A role's rare code is the file of the same name under
//! `runtime/cold/`; the types both name stay on the role's root page.
//!
//! The fence is the compiler: a body here past clippy's `too_many_lines` threshold fails clippy, unless it carries
//! `#[expect(clippy::too_many_lines, reason = "...")]`, which fails by itself once the body is cut below it.
#![deny(clippy::too_many_lines)]

use super::*;

pub(super) mod apply;
mod broker;
pub(super) mod broker_drain;
mod broker_slot;
mod broker_state;
mod broker_verbs;
pub(super) mod closed_trades;
mod conditional;
mod conditionals;
mod data_delay;
pub(super) mod dispatch;
mod history;
mod hooks;
pub(super) mod ingest;
mod inputs;
mod journaling;
mod modify;
mod moment;
mod mount_policy;
mod numbered;
mod order_client_id_labels;
mod order_events;
mod order_facts;
mod plans;
mod risk;
mod routed;
mod routing;
mod run_loop;
mod series;
mod status_gate;
pub(super) mod strategy_drive;
mod submit;
mod submit_facts;
mod subscriptions;
mod tick_rows;
mod views;
