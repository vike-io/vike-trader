//! **What the OMS states after each fold** (the execution stream to the datahub, the FIX drop copy's
//! ExecutionReport): which folds owe a report, whether the order is THIS install's, its account, mount and strategy
//! code, and the [`ExecutionReport`] built from the event and the engine's record AFTER the fold. The journal write is
//! `cold/write_ahead.rs`'s `CoreThread::journal_execution_report`.
//!
//! - **Which folds owe one.** A fill or a commission correction naming a non-empty order client id, whatever the verdict (a
//!   fill the engine dropped is still the account's execution); an `OrderDenied`, always (the denied order is never
//!   registered, so the report is built from the request in hand); any other lifecycle event the engine APPLIED; an
//!   order the engine just registered. An event that names no order (the latency gate's empty-id fill, a balance, a
//!   funding payment) owes none, and its fold pays [`CoreThread::owes_execution_report`]'s one bool and one length.
//! - **Ours or foreign.** OURS = a live registry holds the id (only this process registers orders), or one of this
//!   install's order client id sessions, current or past (`CoreConfig::order_client_id_past_sessions`), minted it
//!   (`vike_order_sessions::OrderSessions::minted_by` of the id's key, each session decoded once at assembly; a
//!   past session not of the generator's shape is numbered once there and asked by key,
//!   `vike_order_sessions::OrderSessions::minted_by_off_shape`, the table reading the foreign key's text).
//!   Everything else is FOREIGN: another install's id,
//!   even with an equal strategy code; a venue-UI order; a reconcile `EXT-…` id. A foreign report names the account
//!   whose stream carried it (the gateway ring, or the account whose reconcile pass found it) and nothing else.
//! - **Attribution, from the id and the record, never from memory.** The mount is the one whose
//!   `Mount::order_client_id_code` equals the id's strategy code (a cancel-then-new replacement keeps its stem, so its
//!   code); a code no current mount carries leaves `mount_id` `None` and `strategy_code` set, for the publisher to name
//!   from the durable row. A v1 id carries no code: its mount is the live `order_client_id_mount` entry while the
//!   order rests. The account is the ring's, else the engine's that folded it, else the engine whose
//!   `Engine::account_code` the id names.
//! - **The booked rate on a fill** (decision 0243 item 6). A fill its engine APPLIED on a symbol the engine's account
//!   quotes in a foreign currency states that currency and the rate the fold booked it at
//!   (`vike_execution::Account::quote_currency_of`, `vike_execution::Account::quote_rate_of`), so a sheet values it as
//!   the engine did; a dropped fill, a dollar-quoted one and one with no usable rate state none.
//!
//! Per ORDER event, never per market message, and never on a backtest's path, so the role has no file under
//! `runtime/hot/`. It is two files: this page (its contract, the cause the fold sites and the reports name, and the
//! one test a fold site pays, `owes_execution_report` under `kept_for_report`: both carry `#[inline(always)]`,
//! which `runtime/cold.rs` refuses, so they stay here) and `crates/vike-core/src/runtime/cold/execution_report.rs`
//! (the rest: a submit's registrations, `report_submitted` and `report_registered`, `publish_reported` and its
//! three doors, the report itself, `execution_report`, whose order it is, `execution_ownership`, and
//! `execution_attribution`).

use crate::runtime::cold::execution_report::keep_for_report;

use super::*;

/// What a report states the fold of.
pub(crate) enum ExecutionReportCause<'a> {
    /// `event`, folded with verdict `fold`; `request` is the order in hand when the engine never registered it (a
    /// deny). The event names its order by key (decision 0317), by which the report finds it with no name parsed.
    Event { event: &'a Event, fold: EventBusFold, request: Option<&'a OrderRequest> },
    /// The order the engine just registered under this key.
    Registered(OrderIdKey),
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **The one test a fold site pays**: a journaling core and an event naming an order.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    pub(crate) fn owes_execution_report(&self, event: &Event) -> bool {
        self.rare & RARE_EXECUTION_REPORTS != 0
            && event.order_client_id().is_some_and(|id| !id.is_empty())
    }

    /// The copy of `event` a fold site keeps for its report, taken before the bus consumes the event: `None` (one
    /// bool, one length) unless it [owes one](Self::owes_execution_report).
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    pub(crate) fn kept_for_report(&self, event: &Event) -> Option<Box<Event>> {
        if self.owes_execution_report(event) { Some(keep_for_report(event)) } else { None }
    }
}
