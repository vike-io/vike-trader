//! COLD: the execution reports, which no backtest path runs (live-only, or behind `RARE_EXECUTION_REPORTS`): the
//! folds of an event the core made up, each with its report (`publish_synthesized`,
//! `publish_synthesized_numbered`, `publish_reconciled`, through `publish_reported`), a submit's registrations
//! (`report_submitted`, `report_registered`), the report (`execution_report`), whose order it is
//! (`execution_ownership`, its text fallback `minted_by_session_text`, `execution_attribution`) and the copy a fold
//! site keeps (`keep_for_report`). The role's contract, its cause and the one test a fold site pays:
//! `crates/vike-core/src/runtime/execution_report.rs`.

use crate::runtime::execution_report::ExecutionReportCause;
use vike_model::orders::client_id::{
    OrderClientIdAccountCode, OrderClientIdStrategyCode, OrderIdShape, order_client_id_minted_by,
};
use vike_model::orders::{
    ExecutionOwnership, ExecutionReport, ExecutionReportCommissionCorrection, ExecutionReportFill,
    ExecutionReportOrder,
};

use super::*;

/// Who an execution belongs to: [`ExecutionReport`]'s ownership, account, mount and strategy code.
struct ExecutionAttribution {
    ownership: ExecutionOwnership,
    account: Option<vike_model::accounts::account_keys::AccountLabel>,
    mount_id: Option<MountId>,
    strategy_code: Option<OrderClientIdStrategyCode>,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Fold one in-process lifecycle event the core made up (a deny, a capability reject, a cancel, a watchdog
    /// reject) into engine `index`, and journal its report: [`Self::publish_to`] plus the report. `request` is the
    /// order a deny refused, which the engine never registered.
    ///
    /// How often: once per lifecycle event the core makes up outside a submit's outbox: a combo's (`lower_combo`), a
    /// held release's end (`end_held_release`), the watchdog sweeps' (`sweep_stuck_orders`,
    /// `sweep_unanswered_commands`); never per bar, quote or fill.
    pub(crate) fn publish_synthesized(
        &mut self,
        index: usize,
        event: Event,
        request: Option<&OrderRequest>,
    ) -> EventBusFold {
        self.publish_reported(index, &mut Some(event), request, None, None)
    }

    /// [`Self::publish_synthesized`] of an event about the order the core numbered `order`, folded by that number
    /// ([`Self::publish_to_numbered`]), and lent in its caller's slot as that function takes it.
    ///
    /// How often: once per event a submit's outbox holds (`publish_and_drive_outbox`,
    /// `publish_and_drive_outbox_numbered`) and twice per order the capability preflight refuses
    /// (`synthesize_capability_reject_as`).
    pub(crate) fn publish_synthesized_numbered(
        &mut self,
        index: usize,
        event: &mut Option<Event>,
        request: Option<&OrderRequest>,
        order: Option<vike_execution::OrderCoreId>,
    ) -> EventBusFold {
        self.publish_reported(index, event, request, None, order)
    }

    /// [`Self::publish_synthesized`] for an event a RECONCILE pass of engine `index` made up (an adopted order, an
    /// `EXT-DROP-…` fill, an approved confirm): the account whose pass found it is the report's provenance, as a
    /// ring is for a venue event, so a foreign one still names it.
    ///
    /// How often: once per event a reconcile pass makes up (`fold_reconciled`, `confirm_reconcile`,
    /// `drop_orphan_position`); never outside a pass or its confirm.
    pub(crate) fn publish_reconciled(&mut self, index: usize, event: Event) -> EventBusFold {
        let provenance = self.engine(index).route_key;
        self.publish_reported(index, &mut Some(event), None, Some(provenance), None)
    }

    /// How often: once per event of its three callers ([`Self::publish_synthesized`],
    /// [`Self::publish_synthesized_numbered`], [`Self::publish_reconciled`]).
    fn publish_reported(
        &mut self,
        index: usize,
        event: &mut Option<Event>,
        request: Option<&OrderRequest>,
        provenance: Option<AccountRef>,
        order: Option<vike_execution::OrderCoreId>,
    ) -> EventBusFold {
        let mut counted = false;
        if let Some(Event::OrderDenied(denied)) = &event {
            self.note_denied(index, denied, request.map(|r| (r.venue, r.symbol)));
            // a repeated denial is counted, not reported one by one (`denial_streaks.rs`)
            counted =
                self.rare & RARE_JOURNAL != 0 && self.is_coalesced_denial(denied.order_client_id);
        }
        let kept = match &event {
            Some(event) if !counted => self.kept_for_report(event),
            _ => None,
        };
        let fold = self.publish_to_numbered(index, event, order);
        if let Some(kept) = kept {
            let now_ms = self.engine(index).now_ms;
            let cause = ExecutionReportCause::Event { event: &kept, fold, request };
            self.journal_execution_report(Some(index), cause, provenance, now_ms);
        }
        fold
    }

    /// The registrations of `submitted` on engine `engine_index` ([`Self::report_registered`] each one its engine
    /// holds), each asked by its request's key (decision 0317). Its callers ask only when execution reports are on.
    ///
    /// How often: once per submit lowered on a journaling core (`RARE_EXECUTION_REPORTS`, which its callers test
    /// first); never on a core that journals no execution report.
    pub(crate) fn report_submitted(&mut self, engine_index: usize, submitted: &[OrderRequest]) {
        for req in submitted {
            if self.engine(engine_index).registry.contains_key(&req.order_client_id) {
                self.report_registered(engine_index, req.order_client_id);
            }
        }
    }

    /// Journal the report of the order engine `engine_index` just registered under `key` (its `INITIALIZED` row; an
    /// emulated parent's terminal one).
    ///
    /// How often: once per order a submit registered ([`Self::report_submitted`]), per combo registered (`lower_combo`)
    /// and per emulated order ended (`end_emulated`); one bit of the rare word on a core that journals no execution
    /// report.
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
    ///
    /// How often: once per report asked of `journal_execution_report`, its one caller: an order event or a registration
    /// that owes one; never per market message.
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
        // a commission correction is stamped at its FILL's time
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
                Some(Event::Fill(f)) => {
                    let mut fill = ExecutionReportFill::of_fill(f);
                    // the rate the fold booked it at (decision 0243 item 6): an APPLIED fill on a symbol its engine's
                    // account quotes in a foreign currency at a usable rate, or no stamp
                    let applied = matches!(
                        cause,
                        ExecutionReportCause::Event { fold: EventBusFold::Applied, .. }
                    );
                    if let Some(account) = engine.filter(|_| applied).map(|e| &e.account)
                        && let Some(quote) = account.quote_currency_of(f.symbol)
                    {
                        let rate = account.quote_rate_of(f.symbol);
                        if rate.is_finite() && rate > 0.0 {
                            fill.quote_currency = Some(quote);
                            fill.account_per_quote = Some(rate);
                        }
                    }
                    Some(fill)
                }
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
    ///
    /// How often: once per report built with no request in hand ([`Self::execution_attribution`]), and once per key the
    /// cold `engine_without_row` (`cold/routing.rs`) and `mount_by_strategy_code` (`broker_drain.rs`) ask about;
    /// never per bar or quote.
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
    /// `crates/vike-core/src/runtime/cold/assemble.rs`'s `sessions_off_shape`): the current one when it is such, and each past
    /// one, by a FOREIGN key's text: such a session's ids are foreign keys (a test's `sess1234`, no generator's shape).
    ///
    /// How often: only for a FOREIGN key no registry holds, on a core whose current or a past session is not of the
    /// generator's shape (a test's session); never for a key of ours.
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

    /// Who an execution of the order of `key` on `venue` belongs to (the rules:
    /// `crates/vike-core/src/runtime/execution_report.rs`'s module doc). `in_hand`: the report is built from a request
    /// this core is submitting (a deny), which is this process's own order exactly as a registry entry is, though no
    /// registry holds it.
    ///
    /// How often: once per report built ([`Self::execution_report`], its one caller).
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
///
/// How often: once per event that owes a report (`CoreThread::owes_execution_report`: an event naming an order, on a
/// journaling core); never on a core that journals no execution report.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn keep_for_report(event: &Event) -> Box<Event> {
    Box::new(event.clone())
}
