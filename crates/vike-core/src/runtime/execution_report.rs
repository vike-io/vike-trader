//! HOT: runs on every order event of a live run (`owes_execution_report`); no split without an F0.
//! **What the OMS states after each fold** (the execution stream to the datahub, the FIX drop copy's
//! ExecutionReport): which folds owe a report, whether the order is THIS install's, its account, mount and strategy
//! code, and the [`ExecutionReport`] built from the event and the engine's record AFTER the fold. The journal write is
//! `journaling/write_ahead.rs`'s `CoreThread::journal_execution_report`.
//!
//! - **Which folds owe one.** A fill or a commission correction naming a non-empty order client id, whatever the verdict (a
//!   fill the engine dropped is still the account's execution); an `OrderDenied`, always (the denied order is never
//!   registered, so the report is built from the request in hand); any other lifecycle event the engine APPLIED; an
//!   order the engine just registered. An event that names no order (the latency gate's empty-id fill, a balance, a
//!   funding payment) owes none, and its fold pays [`CoreThread::owes_execution_report`]'s one bool and one length.
//! - **Ours or foreign.** OURS = a live registry holds the id (only this process registers orders), or one of this
//!   install's order client id sessions, current or past (`CoreConfig::order_client_id_past_sessions`), minted it
//!   (`vike_model::orders::client_id::OrderSessions::minted_by` of the id's key, each session decoded once at assembly;
//!   the text rule `order_client_id_minted_by` only for a session not of the generator's shape, a cold fallback).
//!   Everything else is FOREIGN: another install's id,
//!   even with an equal strategy code; a venue-UI order; a reconcile `EXT-…` id. A foreign report names the account
//!   whose stream carried it (the gateway ring, or the account whose reconcile pass found it) and nothing else.
//! - **Attribution, from the id and the record, never from memory.** The mount is the one whose
//!   `Mount::order_client_id_code` equals the id's strategy code (a cancel-then-new replacement keeps its stem, so its
//!   code); a code no current mount carries leaves `mount_id` `None` and `strategy_code` set, for the publisher to name
//!   from the durable row. A v1 id carries no code: its mount is the live `order_client_id_mount` entry while the
//!   order rests. The account is the ring's, else the engine's that folded it, else the engine whose
//!   `Engine::account_code` the id names.
//!
//! Per ORDER event, never per market message: every function here but [`CoreThread::owes_execution_report`] is cold.

use super::*;
use vike_model::orders::client_id::{
    OrderClientIdAccountCode, OrderClientIdStrategyCode, OrderIdShape, order_client_id_minted_by,
};
use vike_model::orders::{
    ExecutionOwnership, ExecutionReport, ExecutionReportCommissionCorrection, ExecutionReportFill,
    ExecutionReportOrder,
};

/// What a report states the fold of.
pub(crate) enum ExecutionReportCause<'a> {
    /// `event`, folded with verdict `fold`; `request` is the order in hand when the engine never registered it (a
    /// deny). The event names its order by key (decision 0317), by which the report finds it with no name parsed.
    Event { event: &'a Event, fold: EventBusFold, request: Option<&'a OrderRequest> },
    /// The order the engine just registered under this key.
    Registered(OrderIdKey),
}

/// Who an execution belongs to: [`ExecutionReport`]'s ownership, account, mount and strategy code.
struct ExecutionAttribution {
    ownership: ExecutionOwnership,
    account: Option<vike_model::accounts::account_keys::AccountLabel>,
    mount_id: Option<MountId>,
    strategy_code: Option<OrderClientIdStrategyCode>,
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

    /// Fold one in-process lifecycle event the core made up (a deny, a capability reject, a cancel, a watchdog
    /// reject) into engine `index`, and journal its report: [`Self::publish_to`] plus the report. `request` is the
    /// order a deny refused, which the engine never registered.
    pub(crate) fn publish_synthesized(
        &mut self,
        index: usize,
        event: Event,
        request: Option<&OrderRequest>,
    ) -> EventBusFold {
        self.publish_reported(index, event, request, None, None)
    }

    /// [`Self::publish_synthesized`] of an event about the order the core numbered `order`, folded by that number
    /// ([`Self::publish_to_numbered`]).
    pub(crate) fn publish_synthesized_numbered(
        &mut self,
        index: usize,
        event: Event,
        request: Option<&OrderRequest>,
        order: Option<vike_execution::OrderCoreId>,
    ) -> EventBusFold {
        self.publish_reported(index, event, request, None, order)
    }

    /// [`Self::publish_synthesized`] for an event a RECONCILE pass of engine `index` made up (an adopted order, an
    /// `EXT-DROP-…` fill, an approved confirm): the account whose pass found it is the report's provenance, as a
    /// ring is for a venue event, so a foreign one still names it.
    pub(crate) fn publish_reconciled(&mut self, index: usize, event: Event) -> EventBusFold {
        let provenance = self.engine(index).route_key;
        self.publish_reported(index, event, None, Some(provenance), None)
    }

    fn publish_reported(
        &mut self,
        index: usize,
        event: Event,
        request: Option<&OrderRequest>,
        provenance: Option<AccountRef>,
        order: Option<vike_execution::OrderCoreId>,
    ) -> EventBusFold {
        let mut counted = false;
        if let Event::OrderDenied(denied) = &event {
            self.note_denied(index, denied, request.map(|r| (r.venue, r.symbol)));
            // a repeated denial is counted, not reported one by one (`denial_streaks.rs`)
            counted =
                self.rare & RARE_JOURNAL != 0 && self.is_coalesced_denial(denied.order_client_id);
        }
        let kept = if counted { None } else { self.kept_for_report(&event) };
        let fold = self.publish_to_numbered(index, event, order);
        if let Some(kept) = kept {
            let now_ms = self.engine(index).now_ms;
            let cause = ExecutionReportCause::Event { event: &kept, fold, request };
            self.journal_execution_report(Some(index), cause, provenance, now_ms);
        }
        fold
    }

    /// Journal the report of the order engine `engine_index` just registered under `order_client_id` (its
    /// `INITIALIZED` row; an emulated parent's terminal one).
    /// The registrations of `submitted` on engine `engine_index` ([`Self::report_registered`] each one its engine
    /// holds), each asked by its request's key (decision 0317). Its callers ask only when execution reports are on.
    pub(crate) fn report_submitted(&mut self, engine_index: usize, submitted: &[OrderRequest]) {
        for req in submitted {
            if self.engine(engine_index).registry.contains_key(&req.order_client_id) {
                self.report_registered(engine_index, req.order_client_id);
            }
        }
    }

    pub(crate) fn report_registered(&mut self, engine_index: usize, key: OrderIdKey) {
        if self.rare & RARE_EXECUTION_REPORTS != 0 {
            let now_ms = self.engine(engine_index).now_ms;
            let cause = ExecutionReportCause::Registered(key);
            self.journal_execution_report(Some(engine_index), cause, None, now_ms);
        }
    }

    /// The report `cause` owes on engine `engine_index` (`None`: no engine folded it), `ring` the account whose
    /// stream carried it, `caused_by_sequence` the record whose fold it states and `now_ms` that fold's clock;
    /// `None` when it owes none.
    pub(crate) fn execution_report(
        &self,
        engine_index: Option<usize>,
        cause: &ExecutionReportCause<'_>,
        ring: Option<AccountRef>,
        caused_by_sequence: u64,
        now_ms: i64,
    ) -> Option<ExecutionReport> {
        let (key, event, request) = match cause {
            ExecutionReportCause::Event { event, fold, request } => {
                let owed = matches!(
                    event,
                    Event::Fill(_) | Event::CommissionCorrection(_) | Event::OrderDenied(_)
                ) || *fold == EventBusFold::Applied;
                if !owed {
                    return None;
                }
                (*event.order_client_id()?, Some(*event), *request)
            }
            ExecutionReportCause::Registered(key) => (*key, None, None),
        };
        // the order by its key
        let get = |i: usize| self.engine(i).registry.get(&key);
        let record = match engine_index {
            Some(i) => get(i),
            None => (0..=self.hot.extra_engines.len()).find_map(get),
        };
        // the refusal as it travels (decision 0319), which a screen renders: the gate's for a deny, the venue's for a
        // reject or a cancel, the core's for one it made up
        let error = match event {
            Some(Event::OrderDenied(e)) => e.error,
            Some(Event::OrderRejected(e)) => e.error,
            Some(Event::OrderCanceled(e)) => e.error,
            Some(Event::OrderCancelRejected(e)) => e.error,
            Some(Event::OrderModifyRejected(e)) => e.error,
            _ => None,
        };
        // A deny's order is the request in hand: the engine never registered it, and a record under its id is
        // another order's.
        let order = match (event, request, record) {
            (Some(Event::OrderDenied(_)), Some(req), _) => {
                Some(ExecutionReportOrder::of_request(req, vike_model::OrderStatus::Denied))
            }
            (_, _, Some(record)) => Some(ExecutionReportOrder::of_record(record)),
            (Some(Event::OrderRejected(_)), Some(req), None) => {
                Some(ExecutionReportOrder::of_request(req, vike_model::OrderStatus::Rejected))
            }
            _ => None,
        };
        let engine = engine_index.map(|i| self.engine(i));
        let (venue, mut symbol) = match event {
            Some(Event::Fill(f)) => (Some(f.venue), f.symbol),
            Some(Event::CommissionCorrection(a)) => (Some(a.venue), a.symbol),
            _ => match request.or(record.map(|r| &r.request)) {
                Some(r) => (Some(r.venue), r.symbol),
                None => (engine.map(|e| e.venue), vike_marketdata::Symbol::default()),
            },
        };
        if symbol.is_empty()
            && let Some(e) = engine
        {
            symbol = vike_marketdata::Symbol::new(&e.symbol); // an order naming no symbol trades its engine's own
        }
        // a commission correction is stamped at its FILL's time, as the materializer's correction row was
        let at_ms = match event {
            Some(Event::Fill(f)) => f.timestamp,
            Some(Event::CommissionCorrection(a)) => a.timestamp,
            _ => now_ms,
        };
        let who = self.execution_attribution(engine_index, key, venue, ring, request.is_some());
        Some(ExecutionReport {
            caused_by_sequence,
            at_ms,
            ownership: who.ownership,
            account: who.account,
            venue,
            symbol,
            order_client_id: key,
            venue_order_id: record.and_then(|r| r.venue_order_id.clone()),
            mount_id: who.mount_id,
            strategy_code: who.strategy_code,
            order,
            fill: match event {
                Some(Event::Fill(f)) => Some(ExecutionReportFill::of_fill(f)),
                _ => None,
            },
            commission_correction: match event {
                Some(Event::CommissionCorrection(a)) => {
                    Some(ExecutionReportCommissionCorrection::of_adjustment(a))
                }
                _ => None,
            },
            error,
            cancel_cause: match event {
                Some(Event::OrderCanceled(e)) => Some(e.cause),
                _ => None,
            },
        })
    }

    /// **Is the order of `key` this install's?** The live registry first, asked by the key (exact, decision 0317), then
    /// the sessions that minted this install's ids, the current one and the past ones, each a space decoded once
    /// (`OrderSessions::minted_by`: the key's row against the session's numbers, no text). Only a FOREIGN key is read
    /// as text, against a session not of the generator's shape: its text is its sender's, the one form it has.
    pub(crate) fn execution_ownership(&self, key: OrderIdKey) -> ExecutionOwnership {
        let held =
            (0..=self.hot.extra_engines.len()).any(|i| self.engine(i).registry.contains_key(&key));
        if held {
            // the registry's answer is exact: no session copy, no id parse
            return ExecutionOwnership::Ours;
        }
        let sessions = self.hot.engine.registry.sessions();
        let space = self.hot.order_client_id_gen.space();
        let minted = space.is_some_and(|space| {
            sessions.minted_by(key, space, self.hot.order_client_id_gen.sequence())
        }) || self
            .cold
            .past_order_id_spaces
            .iter()
            .any(|&(past, last)| sessions.minted_by(key, past, last))
            || (!key.is_ours()
                && (space.is_none() || !self.cold.past_session_texts.is_empty())
                && self.minted_by_session_text(key));
        if minted { ExecutionOwnership::Ours } else { ExecutionOwnership::Foreign }
    }

    /// [`Self::execution_ownership`]'s cold fallback for a session not of the generator's shape (said at assembly,
    /// `crates/vike-core/src/runtime/assemble.rs`'s `sessions_off_shape`): the current one when it is such, and each past
    /// one, by a FOREIGN key's text: such a session's ids are foreign keys (a test's `sess1234`, no generator's shape).
    // shortcut: an off-shape session whose ids happen to split as ours (a 7-hex `deadbee`'s `deadbee12`) is not told
    // ours; no generator mints one, upgrade to a rule over the key's parts if one ever does.
    #[cold]
    #[inline(never)]
    fn minted_by_session_text(&self, key: OrderIdKey) -> bool {
        let order_client_id = self.name_of_key(key);
        let ids = &self.hot.order_client_id_gen;
        let current = ids.space().is_none().then_some((ids.session_str(), ids.sequence()));
        current
            .into_iter()
            .chain(self.cold.past_session_texts.iter().map(|(past, last)| (past.as_str(), *last)))
            .any(|(session, last)| {
                order_client_id_minted_by(order_client_id.as_str(), session, last)
            })
    }

    /// Who an execution of the order of `key` on `venue` belongs to (the module doc's rules). `in_hand`: the report is
    /// built from a request this core is submitting (a deny), which is this process's own order exactly as a
    /// registry entry is, though no registry holds it.
    fn execution_attribution(
        &self,
        engine_index: Option<usize>,
        key: OrderIdKey,
        venue: Option<vike_model::Venue>,
        ring: Option<AccountRef>,
        in_hand: bool,
    ) -> ExecutionAttribution {
        // the account's label as the report names it, when `route_key` is an account of `venue`
        let label = |venue: vike_model::Venue, route_key: AccountRef| {
            (route_key.venue == venue).then_some(route_key.label)
        };
        let ring_account = ring.zip(venue).and_then(|(key, venue)| label(venue, key));
        let ownership =
            if in_hand { ExecutionOwnership::Ours } else { self.execution_ownership(key) };
        if ownership == ExecutionOwnership::Foreign {
            return ExecutionAttribution {
                ownership,
                account: ring_account,
                mount_id: None,
                strategy_code: None,
            };
        }
        // a key of ours answers its shape from its session row, no text; a foreign one's text is its sender's
        let shape = self.hot.engine.registry.sessions().shape_of(key);
        let (strat, account_code) = match shape {
            Some(OrderIdShape::V2(row)) => (Some(row.strat), row.account),
            _ => (None, None),
        };
        let account = ring_account
            .or_else(|| {
                engine_index.map(|i| self.engine(i)).and_then(|e| label(e.venue, e.route_key))
            })
            .or_else(|| {
                let code = account_code.filter(|c| *c != OrderClientIdAccountCode::NONE)?;
                (0..=self.hot.extra_engines.len())
                    .map(|i| self.engine(i))
                    .find(|e| e.account_code == code)
                    .and_then(|e| label(e.venue, e.route_key))
            });
        let (mount_id, strategy_code) = match (strat, shape) {
            (Some(strat), _) if strat != OrderClientIdStrategyCode::NONE => {
                let slot = self.hot.mounts.iter().position(|m| {
                    m.as_ref().is_some_and(|m| m.order_client_id_code == Some(strat))
                });
                (slot.and_then(|i| self.hot.mount_ids.get(i)), Some(strat))
            }
            (None, Some(OrderIdShape::V1)) => (
                self.mount_of_key_on(engine_index, key).and_then(|i| self.hot.mount_ids.get(i)),
                None,
            ),
            _ => (None, None),
        };
        ExecutionAttribution { ownership, account, mount_id, strategy_code }
    }
}

/// [`CoreThread::kept_for_report`]'s copy, out of line: only an event that names an order reaches it.
#[cold]
#[inline(never)]
fn keep_for_report(event: &Event) -> Box<Event> {
    Box::new(event.clone())
}
