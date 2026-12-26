//! An operator's cancel or modify the order registry cannot act on, said out loud; the recovered orders announced.

use super::*;
use crate::runtime::apply::modify::OrderLocation;

impl<C: ExecutionClient> CoreThread<C> {
    /// **An operator's cancel that reaches NOTHING is said out loud, never accepted in silence.**
    /// Called only from the external `Command::Order` arm of `dispatch` (a CLI verb, a GUI click, the
    /// MCP door, Telegram), BEFORE the cancel is applied, and it changes nothing about how the cancel
    /// is applied: no venue call, no new cancel path, no event for a registry order.
    ///
    /// The engine cancels only an order its registry holds (`Engine::cancel_order_with_intent`
    /// answers `false` and sends nothing otherwise), and a venue order the registry does not hold is
    /// the normal state after a restart on every venue that does not restore its orders (measured on
    /// seven venues on the CI box after the 2026-10-24 restart: Hyperliquid, IBKR, OKX, Bybit, Deribit,
    /// cTrader, OANDA): the pass holds it as an `UnknownOrder` row, and a
    /// `cancel <order client id>` / `mass-cancel <venue>` was Acked, logged as `command accepted`, and did
    /// nothing, with no event. Now:
    ///
    /// * `OrderIntent::Cancel(order client id)`, and each id of an `OrderIntent::CancelBatch`, that reaches no live order
    ///   ([`Self::order_location`]: the order itself or its modify chain's live order) and lies in no store of the core's own
    ///   publishes an `OrderCancelRejected` line (reason in plain words, naming the held `UnknownOrder`
    ///   row when one names the order client id, or the chain's newest order) and a WARN.
    /// * `OrderIntent::MassCancel` and `OrderIntent::MarketExit` (whose cancel leg is the same registry
    ///   walk) say once that the `UnknownOrder` rows of their scope were NOT cancelled
    ///   ([`Self::report_unreached_rows`]).
    /// * `OrderIntent::Modify` that reaches no live order by the same resolution says so too, as an
    ///   `OrderModifyRejected` line ([`Self::report_unheld_modify`]).
    ///
    /// ⚠ **Operator path ONLY, by where it is called.** A STRATEGY's cancel of a registry-less order
    /// (`SpreadMaker`'s `cancel` of a restored quote before the first pass, or a cancel that
    /// races a fill) goes through `apply_intent_routed` and stays silent exactly as before; it would
    /// be one line per tick if it spoke. An order that IS in a registry but already terminal also stays
    /// silent: this answers "the registry does not hold it", nothing more.
    ///
    /// The line is rendered into the recent-events ring directly rather than published on the bus: the
    /// bus would hand the event to the engine, whose fold counts a lifecycle event for an unknown order client id
    /// into `events_dropped_order_unknown` (a health counter about VENUE events) and drops it. Nothing is
    /// journaled (the cancel command itself already is), so a replay is unchanged.
    ///
    /// Off the per-message fold: one operator command, and the scan of the held rows runs only on this
    /// miss.
    ///
    /// `#[inline(never)]` (as `set_account_trading_state`, `hold_account` and `account_command_lands`
    /// carry it; `crates/vike-core/CLAUDE.md` asks it of every cold helper `dispatch` calls): it has
    /// ONE call site, the shape the optimizer inlines first, and its body (`format!`, `tracing::warn!`,
    /// iterator chains, the ring write) would grow the function the core-hop gate measures. The same
    /// goes for the two helpers it calls, which only its miss branches reach. No `#[cold]`: the
    /// neighbours carry none, and an operator's cancel is rare, not unlikely.
    #[inline(never)]
    pub(crate) fn report_unheld_cancel(&mut self, intent: &OrderIntent) {
        // WHAT the verb cancels is the core's own table (`OrderIntent::cancel_reach`): every id a cancel or a cancel
        // batch names (a batch's ids went unsaid until the owner's A7 of 2026-11-29), a mass cancel's scope, and a market
        // exit's cancel leg, which walks the same registry and so skips the same rows. A flatten names no cancel: it
        // lowers to reduce-only MARKET legs on the positions (`apply/exit.rs`'s `lower_flatten`; what rests that would
        // reverse one is taken and said by `watchdog/closes.rs`'s `take_resting_closes`), so it skips no held row.
        match intent.cancel_reach() {
            vike_model::OrderIntentCancels::Ids(keys) => {
                for &key in keys {
                    self.report_unheld_cancel_of(key);
                }
            }
            vike_model::OrderIntentCancels::Scope { venue, symbol, account } => {
                self.report_unreached_rows("MassCancel", venue, symbol, account)
            }
            vike_model::OrderIntentCancels::ScopeThenFlatten { venue, account } => {
                self.report_unreached_rows("MarketExit (its cancel leg)", venue, None, account)
            }
            // a modify cancels nothing, but reaches the order the cancel's one resolution names
            vike_model::OrderIntentCancels::Nothing => {
                if let OrderIntent::Modify { order_client_id: key, new_trigger_price, .. } = intent
                {
                    self.report_unheld_modify(*key, new_trigger_price.is_some());
                }
            }
        }
    }

    /// [`Self::report_unheld_cancel`] of one id an operator's cancel names: said when the ONE place the cancel finds
    /// ([`Self::order_location`]) is no store of the core's own and no live order ([`Self::unheld_cancel_reason`]).
    fn report_unheld_cancel_of(&mut self, key: OrderIdKey) {
        // A core-held stop that FIRED and waits for its close's verdict, by the key: the cancel withdraws its re-arm and
        // says so itself (`withdraw_fired_stop`), never that the id was never placed here. Not a place: its close is
        // the venue's order.
        if self.rare & RARE_FIRED_STOPS != 0 && self.cold.fired_stops.iter().any(|fs| fs.names(key))
        {
            return;
        }
        let Some(refusal) = self.unheld_cancel_reason(key) else { return };
        // a cancel that withdraws a modify whose old order's end is proven did something: the apply says what
        // (`withdraw_modifies`, which also says why an unproven one's cancel is still said NOT sent)
        if self.modifies_open() && self.cancel_withdraws_a_modify(key) {
            return;
        }
        tracing::warn!(target: "vike_core::core", order_client_id = %self.key_shown(key), "cancel NOT sent: {refusal}");
        let event = Event::OrderCancelRejected(vike_model::events::OrderCancelRejected {
            order_client_id: key,
            timestamp: self.hot.engine.now_ms,
            error: Some(vike_errors::NestedError::new(refusal.error_code())),
        });
        self.note_event(&event);
    }

    /// **An operator's modify that reaches no live order is said, never dropped in silence**: the place the cancel
    /// finds ([`Self::order_location`]) in the modify's words, a non-terminal `OrderModifyRejected` in the ring and a
    /// WARN, as the cancel's are (nothing published, nothing journaled, so a replay is unchanged). Silent for a live
    /// order (the apply modifies it), an ended order the apply answers itself ([`Self::apply_answers_ended_modify`]),
    /// and an order a store of the core's own holds (the apply edits it or refuses it in its own words). An ended order
    /// of no chain the apply would pass in silence gets the cancel-then-new path's answer, `ReplaceNotResting`. A
    /// strategy's modify is the drain's (`broker_drain.rs`'s `deny_modify_of_no_order`). `#[inline(never)]` for the
    /// reason [`Self::report_unheld_cancel`] states.
    #[inline(never)]
    fn report_unheld_modify(&mut self, key: OrderIdKey, moves_trigger: bool) {
        if self.core_holds_key(key) {
            return;
        }
        let order = || self.name_of_key(key);
        let said = |r: &dyn vike_errors::ErrorEnum| (r.to_string(), r.checked_error());
        let (refusal, error) = match self.order_location(key) {
            // `core_holds_key` above answered every store of the core's own already
            OrderLocation::HeldOrder(_)
            | OrderLocation::HeldRelease(_)
            | OrderLocation::EmulatedArm(_)
            | OrderLocation::EmulatedWorking(_)
            | OrderLocation::Live { .. } => return,
            OrderLocation::Ended { .. } if self.apply_answers_ended_modify(key, moves_trigger) => {
                return;
            }
            OrderLocation::Ended { chain: false, .. } => {
                said(&vike_execution::execution_engine::RefusalExecutionOrder::ReplaceNotResting)
            }
            OrderLocation::NotAdoptedYet { head, .. } => {
                said(&RefusalCoreOrder::ModifyNotAdoptedYet {
                    order: order(),
                    head: self.name_of_key(head),
                })
            }
            OrderLocation::HeldAsRow { head, row, .. } => {
                said(&RefusalCoreOrder::ModifyHeldAsRow {
                    order: order(),
                    head: self.name_of_key(head),
                    row,
                })
            }
            OrderLocation::Ended { last, .. } => said(&RefusalCoreOrder::ModifyChainEnded {
                order: order(),
                last: self.name_of_key(last),
            }),
            OrderLocation::Unknown { .. } => said(&RefusalCoreOrder::ModifyNeverPlaced),
        };
        tracing::warn!(target: "vike_core::core", order_client_id = %self.key_shown(key), "modify NOT sent: {refusal}");
        let event = Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
            order_client_id: key,
            timestamp: self.hot.engine.now_ms,
            denial: None,
            error: error.map(vike_errors::NestedError::new),
        });
        self.note_event(&event);
    }

    /// The `MassCancel` / `MarketExit` half of [`Self::report_unheld_cancel`]: one ring note and one
    /// WARN naming the held `UnknownOrder` rows of the command's scope (the venue, and the account's
    /// route key when it names one), which the registry walk cannot reach. Nothing when there are
    /// none.
    ///
    /// Says nothing for a command the cancel itself refuses or ignores: an account named with no
    /// venue (`refuse_venueless_account`), and a symbol named with no venue (the arm notes "symbol
    /// without venue is ignored" and cancels nothing).
    ///
    /// ⚠ **A symbol is not a filter here.** The rows are counted by venue and account only, though each
    /// names its order's symbol (`ReconcileHeldAlert::read_symbol`), so with a symbol the count is an upper
    /// bound and the line says "up to N". The symbol is not echoed: it is wire text.
    ///
    /// `#[inline(never)]` for the reason [`Self::report_unheld_cancel`] states; reached from it alone.
    #[inline(never)]
    fn report_unreached_rows(
        &mut self,
        verb: &'static str,
        venue: Option<vike_model::Venue>,
        symbol: Option<vike_marketdata::Symbol>,
        account: Option<&vike_model::accounts::account_keys::AccountLabel>,
    ) {
        if venue.is_none() && (account.is_some() || symbol.is_some()) {
            return;
        }
        // the account the verb names, compared as a value
        let route = venue.zip(account).map(|(venue, a)| AccountRef { venue, label: *a });
        let ids: Vec<u64> = self
            .cold
            .reconcile_alerts
            .iter()
            .filter(|(_, h)| {
                h.kind == ReconcileDivergenceKind::UnknownOrder
                    && venue.is_none_or(|v| h.venue == v)
                    && route.is_none_or(|r| r == h.route_key)
            })
            .map(|(&id, _)| id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let (count, rows) = (ids.len(), named_row_ids(&ids));
        let note = match venue {
            None => NoteCoreOrder::UnreachedRowsNode { verb, count, rows },
            Some(venue) if symbol.is_some() => {
                NoteCoreOrder::UnreachedRowsUpTo { verb, venue, count, rows }
            }
            Some(venue) => NoteCoreOrder::UnreachedRows { verb, venue, count, rows },
        };
        tracing::warn!(target: "vike_core::core", unreached = count, "{note}");
        self.say_note(&note);
    }

    /// The refusal of an unheld cancel, `None` for a cancel that reaches a store of the core's own (the apply cancels it
    /// there) or a live order (or an ended order of no chain, which says nothing as it always did):
    /// [`Self::order_location`]'s answer, most specific first. The order named
    /// itself held as an `UnknownOrder` row, or remembered by the ownership file and not judged yet by the first
    /// reconcile pass; its modify chain's newest order held or remembered so (naming it); the chain ended (naming its
    /// last order); else the rows the node holds, or "nothing known by that id".
    ///
    /// The row is matched on the order client id the row carries as a field (`ReconcileHeldAlert::reported_order`),
    /// equal, never found in its text (decision 0301): cancelling `b6lim` while only `b6lim2` is held names no row,
    /// and neither does `Some`, `BTC` or the venue's name.
    ///
    /// `#[inline(never)]` for the reason [`Self::report_unheld_cancel`] states; reached from it alone.
    #[inline(never)]
    fn unheld_cancel_reason(&self, key: OrderIdKey) -> Option<RefusalCoreOrder> {
        let order = || self.name_of_key(key);
        Some(match self.order_location(key) {
            OrderLocation::HeldOrder(_)
            | OrderLocation::HeldRelease(_)
            | OrderLocation::EmulatedArm(_)
            | OrderLocation::EmulatedWorking(_)
            | OrderLocation::Live { .. }
            | OrderLocation::Ended { chain: false, .. } => return None,
            OrderLocation::HeldAsRow { head, row, .. } if head == key => {
                let detail = self.cold.reconcile_alerts.get(&row).map(|h| h.detail.clone());
                RefusalCoreOrder::CancelNotHeldRow { row, detail: detail.unwrap_or_default() }
            }
            OrderLocation::HeldAsRow { head, row, .. } => RefusalCoreOrder::CancelChainRow {
                order: order(),
                head: self.name_of_key(head),
                row,
            },
            OrderLocation::NotAdoptedYet { head, .. } if head == key => {
                RefusalCoreOrder::CancelNotHeldYet
            }
            OrderLocation::NotAdoptedYet { head, .. } => RefusalCoreOrder::CancelChainNotHeldYet {
                order: order(),
                head: self.name_of_key(head),
            },
            OrderLocation::Ended { last, .. } => {
                RefusalCoreOrder::CancelChainEnded { order: order(), last: self.name_of_key(last) }
            }
            OrderLocation::Unknown { .. } => {
                let ids: Vec<u64> = (self.cold.reconcile_alerts.iter())
                    .filter(|(_, h)| h.kind == ReconcileDivergenceKind::UnknownOrder)
                    .map(|(&id, _)| id)
                    .collect();
                if ids.is_empty() {
                    RefusalCoreOrder::CancelNotHeldUnknown
                } else {
                    RefusalCoreOrder::CancelNotHeldRows {
                        count: ids.len(),
                        rows: named_row_ids(&ids),
                    }
                }
            }
        })
    }

    /// **The operator's `recon cancel <id>` (decision 0196, rule (b)): ONE cancel, sent for the order
    /// ONE held `UnknownOrder` row names.** Nothing else ever sends such a cancel: [`Self::report_unheld_cancel`]
    /// only says that a `cancel` / `mass-cancel` / `market-exit` could not reach the row, and no strategy,
    /// GUI or MCP command builds [`Command::CancelReconcileOrder`].
    ///
    /// It checks, in this order, and a failed check is a ring note plus a WARN and **sends nothing**:
    /// the row exists; it is an `UnknownOrder` row; its account's latest pass still raises it
    /// ([`reconcile_pass::is_stale`]); the core runs an engine for its account; that engine's tier is
    /// `demo` (a `paper` book has no venue order and a `live` one is the owner's call, 0196); the row
    /// carries a client id the venue can cancel by (`ReconcileHeldAlert::reported_order`); and no registry holds that id (a
    /// registry order is cancelled by `cancel`, never by this verb).
    ///
    /// The cancel goes through the account's own client, `ExecutionClient::cancel` with
    /// [`OrderCancelIntent::Unspecified`] (never held back), the entry the engine itself calls once its registry
    /// has found the order; there is no new trait method. Whether the venue's adapter can act on an id
    /// this process did not place is the adapter's own fact (decision 0196 lists the venues; Hyperliquid's
    /// bridge reads the id as the venue's own `cloid` and cancels it as printed); the note
    /// therefore says SENT, never "cancelled". It folds nothing and removes no row: the order's end
    /// arrives as a venue event, and the row clears at the next reconcile pass that no longer raises it.
    ///
    /// ⚠ **The client is told the row's symbol FIRST** (`ExecutionClient::adopt_restored`, FIFO with the
    /// cancel behind it, over the trade link too), where [`row_symbol_is_taught`] says the pair is
    /// true. A per-symbol router (binance, bybit, okx) learns a foreign order's symbol only from its
    /// own submit or from this call, and sends a cancel of an order client id it never heard of to the MOUNTED
    /// symbol, where the venue's "unknown order" is swallowed as "already gone": the verb said SENT,
    /// the order kept resting and the row stayed (`crates/vike-bridge-core/src/per_symbol.rs`'s
    /// `OrderClientIdSymbols`). It registers nothing in the engine and folds nothing.
    ///
    /// `#[inline(never)]` for the reason [`Self::report_unheld_cancel`] states: one call site in
    /// `dispatch`, and a body of `format!`s, a scan and a client call. A cold operator command.
    #[inline(never)]
    pub(crate) fn cancel_reconcile_order(&mut self, id: u64) {
        let Some(held) = self.cold.reconcile_alerts.get(&id) else {
            return self.refuse_reconcile_cancel(NoteCoreReconCancel::NoRow { row: id });
        };
        let (kind, venue, route_key, detail) =
            (held.kind, held.venue, held.route_key, held.detail.clone());
        let stale = reconcile_pass::is_stale(&self.cold.reconcile_pass, held);
        let reported = held.reported_order.clone();
        if kind != ReconcileDivergenceKind::UnknownOrder {
            let kind = kind.word();
            return self
                .refuse_reconcile_cancel(NoteCoreReconCancel::NotUnknownOrder { row: id, kind });
        }
        if stale {
            let account = route_key;
            return self.refuse_reconcile_cancel(NoteCoreReconCancel::Stale { row: id, account });
        }
        let Some(engine_index) = self.engine_index_for_route_key(route_key) else {
            let account = route_key;
            return self
                .refuse_reconcile_cancel(NoteCoreReconCancel::NoEngine { row: id, account });
        };
        let tier = self.engine(engine_index).tier;
        if tier != vike_model::AccountTier::Demo {
            let (account, tier) = (route_key, tier.as_str());
            return self.refuse_reconcile_cancel(NoteCoreReconCancel::NotDemo {
                row: id,
                account,
                tier,
            });
        }
        let Some(vike_execution::RestoredOrder { order_client_id: key, symbol, .. }) = reported
        else {
            return self.refuse_reconcile_cancel(NoteCoreReconCancel::NoOrderId { row: id });
        };
        let order_client_id = self.name_of_key(key);
        let registry_holds = self.hot.engine.registry.holds(&key)
            || self.hot.extra_engines.iter().any(|(_, e)| e.registry.holds(&key));
        if registry_holds {
            let order = order_client_id;
            return self
                .refuse_reconcile_cancel(NoteCoreReconCancel::RegistryHolds { row: id, order });
        }
        if row_symbol_is_taught(self.engine(engine_index).venue) {
            let engine = self.engine_mut(engine_index);
            engine.client.adopt_restored(
                &[vike_execution::RestoredOrder::new(key, symbol)],
                engine.registry.sessions(),
            );
        }
        // A cancel leaves even when the journal could not record it (decision 0279's addendum of 2026-11-23).
        let _ = self.engine_mut(engine_index).fence_send();
        let engine = self.engine_mut(engine_index);
        let sent =
            engine.client.cancel(key, engine.registry.sessions(), OrderCancelIntent::Unspecified);
        if let Err(why) = sent {
            return self.refuse_reconcile_cancel(NoteCoreReconCancel::NotSent { row: id, why });
        }
        self.pump_client();
        tracing::info!(
            target: reconcile_pass::CONFIRM_VERDICT_TARGET, id, account = %route_key, order_client_id = %order_client_id,
            "reconcile cancel SENT"
        );
        let order = order_client_id;
        self.say_note(&NoteCoreReconCancel::Sent {
            row: id,
            venue,
            order,
            account: route_key,
            detail,
        });
    }

    /// The refusal half of [`Self::cancel_reconcile_order`]: a ring note and a WARN on the confirm-verdict
    /// target (which the daemon's file layer keeps at `warn`), nothing sent. `#[inline(never)]` as its caller.
    #[inline(never)]
    fn refuse_reconcile_cancel(&mut self, refused: NoteCoreReconCancel) {
        tracing::warn!(
            target: reconcile_pass::CONFIRM_VERDICT_TARGET, why = %refused,
            "reconcile cancel REFUSED"
        );
        self.say_note(&refused);
    }

    /// The `confirm_reconcile` twin of the teaching in [`Self::cancel_reconcile_order`]: the orders an operator's
    /// confirm of a `JournalDivergence` just put back into the registry (`reregister_orders`) are
    /// announced to the account's client as the restore announces an adopted one, so a later `cancel`
    /// of one lands on its own symbol and not the mounted one. Where [`row_symbol_is_taught`] says
    /// so; an order with no order client id or no symbol is skipped (nothing to teach). `#[inline(never)]`
    /// as its caller's other cold helpers; reached from `confirm_reconcile` only.
    #[inline(never)]
    pub(crate) fn announce_recovered_orders(
        &mut self,
        index: usize,
        orders: &[vike_model::OrderStatusReport],
    ) {
        if !row_symbol_is_taught(self.engine(index).venue) {
            return;
        }
        let pairs: Vec<vike_execution::RestoredOrder> = orders
            .iter()
            .filter(|r| !r.symbol.is_empty())
            .filter_map(vike_execution::RestoredOrder::of_report)
            .collect();
        if !pairs.is_empty() {
            let engine = self.engine_mut(index);
            engine.client.adopt_restored(&pairs, engine.registry.sessions());
        }
    }
}
