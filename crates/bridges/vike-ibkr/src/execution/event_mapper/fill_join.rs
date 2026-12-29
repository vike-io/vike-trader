//! The two-message fill join (traps 1, 2 and 5): an execution and its commission parked in either order, the stranded
//! ones swept for recovery, and the commission book a late commission corrects (decision 0238).

use super::*;

impl EventMapper {
    pub(crate) fn on_execution_details(&mut self, e: IbkrExecutionDetails) -> Vec<Event> {
        // The IB `execution_id` IS this venue's `trade_id` (module doc), and this mapper's ENTIRE
        // dedup structure is keyed on it: `emitted` (which is what makes a `reqExecutions` replay
        // safe — trap 5 returns the whole day indiscriminately), `pending`, `commissions`, and the
        // engine's own `seen_trade_ids` downstream. Refused at INGRESS rather than at the two
        // `FillEvent` sites, because an id-less execution would poison all four maps under one
        // shared `""` key: distinct executions would overwrite each other's pending halves, and the
        // replayed copies would look already-emitted (or re-emit) at random. Nothing is synthesized
        // in its place — `order_id` is per-ORDER, so an order_id-keyed fill would swallow every
        // later fill of the same order. IB always sets `execId`, so this is a malformed-frame path.
        let Ok(trade_id) = TradeId::new(&e.exec_id) else {
            tracing::warn!(
                order_id = e.order_id,
                "ibkr: execDetails carries no `execId` — dropping it; that id is this venue's fill \
                 dedup key, and an id-less execution cannot be replay-deduped or joined to its \
                 commissionReport"
            );
            return vec![];
        };
        if self.emitted.contains_key(&e.exec_id) {
            // Re-delivery of an execution whose fill already emitted — the ordinary case after a
            // `reqExecutions` replay (module doc trap 5), which returns the whole day
            // indiscriminately. Dropping it here is what keeps the replay safe: re-buffering it
            // would let the replayed commission re-join and re-advance `fill_state` (see the
            // `emitted` field doc). Nothing is lost — the fill was already emitted once.
            tracing::debug!(
                exec_id = %e.exec_id,
                order_id = e.order_id,
                "ibkr: re-delivered execDetails for an already-emitted fill — ignored"
            );
            return vec![];
        }
        let (key, recovered) = match self.resolve(e.order_id, &e.order_ref) {
            Some(key) => (key, false),
            // An execution of THIS client's order (the exec loop checked the client id) that this
            // connection knows nothing about, replayed while it learns the venue: the order FINISHED while
            // the connection was down, and this is a fill it missed. It is recovered by its orderRef (our
            // order client id) as a PARTIAL (nothing here says how the order ended), changing no bookkeeping; the
            // engine's trade-id dedup drops what it already folded, and applies what it had not.
            // ONLY for an order the host TAUGHT a symbol: the fill then carries the symbol the engine mounts. An
            // untaught one would carry the instrument IB echoes (`AAPL.IBEOS.USD` for an overnight execution of an
            // `AAPL.SMART.USD` order), and whether the engine books it or drops it would be decided by that spelling
            // alone - so it is not emitted at all, and falls to the unroutable arm below.
            None if e.recoverable
                && !e.order_ref.is_empty()
                && self.symbols.symbol_of(self.key_of_ref(&e.order_ref)).is_some() =>
            {
                (self.key_of_ref(&e.order_ref), true)
            }
            None => {
                if e.recoverable
                    && !e.order_ref.is_empty()
                    && !self.unroutable.contains_key(&e.exec_id)
                {
                    tracing::info!(
                        order_client_id = %e.order_ref,
                        exec_id = %e.exec_id,
                        side = if e.side_buy { "buy" } else { "sell" },
                        qty = e.shares,
                        price = e.price,
                        echoed = %e.symbol,
                        "ibkr: replayed execution of an order nobody taught this connection - nothing emitted \
                         (its symbol is unknown, so the fill could only carry the instrument IB echoed); if the \
                         engine had not already booked it, the reconcile pass reports it as a MissingFill or \
                         PositionDrift for the operator to confirm"
                    );
                }
                // Unknown / already-forgotten order (an external fill, or one arriving after this
                // order's terminal): there is no order client id to attribute it to, so nothing can be emitted.
                // This drop is PRE-EXISTING; it is only logged now, because it is also the
                // DEFINITIVE EXPIRY for a parked commission — the execution has now ARRIVED and is
                // unroutable, so its parked half can never join and is released here rather than held
                // for the process lifetime.
                //
                // Event-driven, not clock-driven, deliberately: this mapper is a pure, fixture-tested
                // fold with no clock, and `IbkrCommissionReport` carries no timestamp to age by. A
                // `SystemTime::now()` sweep would buy a weaker guarantee at the cost of making every
                // fixture test time-dependent.
                //
                // The execution is also REMEMBERED as unroutable, so that a commission arriving AFTER it
                // is dropped instead of parked: a fresh connection replays the whole day's executions,
                // one commission each, and for the orders that finished before this connection nothing can
                // ever join them (review of W14b, finding 6).
                self.note_unroutable(e.exec_id.clone());
                if self.commissions.remove(&e.exec_id).is_some() {
                    tracing::warn!(
                        exec_id = %e.exec_id,
                        order_id = e.order_id,
                        "ibkr: releasing parked commission — its execDetails resolved to no local \
                         order, so the pair can never join"
                    );
                } else {
                    tracing::debug!(
                        exec_id = %e.exec_id,
                        order_id = e.order_id,
                        "ibkr: execDetails for an unknown/forgotten order — nothing emitted"
                    );
                }
                return vec![];
            }
        };
        // Routable now (an earlier delivery of it may not have been: the order may have been learned
        // since): its commission joins it as usual.
        self.unroutable.remove(&e.exec_id);
        let mut out = vec![];
        // Exec-before-open: a fill before ACCEPTED synthesizes the accept to backfill the mapping. NOT for a
        // recovered fill: that order is not one this connection holds (it finished at the venue while the
        // connection was down), so an accept for it would be an unfounded claim that it is alive. On an engine
        // order that is already terminal it is dropped as a liveness event onto a killed order (a
        // `events_dropped_order_already_closed` count and a "position may be STRANDED" error at EVERY replay), and its
        // numeric `order_id` is the PREVIOUS connection's: `ensure_accepted` would remove that number from
        // `unacked`, which on this connection may be a different, live order's.
        // The order is tracked under the id THIS connection bound for the order client id, not under the number the
        // execution names: an execution resolved by its `orderRef` can carry another number, and every
        // per-order structure (unacked, fill tracking, the cancel's flush) is keyed on the bound one.
        let order_id =
            if recovered { e.order_id } else { self.ids.order_id_of(key).unwrap_or(e.order_id) };
        if !recovered && let Some(event) = self.ensure_accepted(key, order_id, None) {
            out.push(event);
        }
        // Once per execution: a re-delivery of one still waiting for its commission replaces its entry below, and one whose
        // fill went out never gets here (`emitted`).
        if !recovered
            && !self.pending.contains_key(&e.exec_id)
            && let Some(executed) = self.executions.get_mut(&order_id)
        {
            *executed += e.shares;
        }
        // An order REBOUND from the venue and never taught (see `is_untaught`): the execution is tracked and joined
        // like any other, but its fill is not emitted (`join_fill`), so there is no symbol to stamp or to warn about.
        let untaught = self.is_untaught(key);
        let symbol = if untaught { e.symbol.clone() } else { self.fill_symbol(key, &e.symbol) };
        let p = PendingFill {
            order_id,
            trade_id,
            key,
            symbol,
            side: if e.side_buy { 1 } else { -1 },
            shares: e.shares,
            price: e.price,
            ts: e.ts,
            recovered,
            untaught,
            // Unstamped: the mapper has no clock, so the first `sweep_pending` stamps it. An entry
            // that joins before any sweep observes it is never stamped at all.
            first_seen_ms: None,
            recovery_attempts: 0,
            escalated: false,
        };
        // Commission-first: its half is already parked, so the pair completes HERE. Before the
        // reverse index existed this branch did not — the commission had been discarded on
        // arrival, and this execution buffered into `pending` awaiting a commission that had
        // already come and gone, so its fill was never emitted at all.
        if let Some(pc) = self.commissions.remove(&e.exec_id) {
            out.extend(self.join_fill(&e.exec_id, p, pc.commission, &pc.currency));
            return out;
        }
        // Exec-first: buffer the fill by exec_id; it emits when its commission joins.
        self.pending.insert(e.exec_id, p);
        out
    }

    pub(crate) fn on_commission_report(&mut self, c: IbkrCommissionReport) -> Vec<Event> {
        if self.emitted.contains_key(&c.exec_id) {
            // A commission for an exec whose fill already emitted: a late real report for a
            // cancel-flushed partial (booked with its commission unknown), IB REVISING a commission it sent, an IB
            // re-send, or a `reqExecutions` replay. The one that states a commission the engine was not told becomes an
            // `Event::CommissionCorrection` (decision 0238); every other is a no-op — and crucially NOT parked, so a
            // replay cannot leak one `commissions` entry per already-emitted fill.
            return self.late_commission(c);
        }
        if self.unroutable.contains_key(&c.exec_id) {
            // The commission of an execution that resolved to no local order (see `note_unroutable`):
            // nothing can join it, so it is dropped, not parked.
            tracing::debug!(
                exec_id = %c.exec_id,
                "ibkr: commissionReport for an execution that matched no local order — dropped"
            );
            return vec![];
        }
        let Some(p) = self.pending.remove(&c.exec_id) else {
            // NOT a drop any more. This arm used to `return vec![]`, on the assumption that a
            // commission can only precede its execution when IB re-sends. It cannot: IBKR
            // delivers the two halves in either order by design (module doc trap 2, quoting
            // `ibapi` 3.2.1's `CommissionReport` docs).
            // Discarding the commission ALSO stranded the execution that arrived afterwards — it
            // sat in `pending` forever, reachable by no sweep (the only one is `on_order_status`'s
            // cancel arm, and a filled order is not cancelled; reconnect re-requests OPEN orders
            // only, and a filled order is not open). So the fill never emitted: position and
            // realized PnL silently disagreed with the venue. Park the half we have;
            // `on_execution_details` completes it.
            self.park_commission(c);
            return vec![];
        };
        self.join_fill(&c.exec_id, p, c.commission, &c.currency)
    }

    /// A `commissionReport` for an execution whose fill already went out: the commission the engine holds for it is
    /// now stated, or revised. Emits an `Event::CommissionCorrection` carrying how much MORE the commission is than the fill
    /// carried, IN TOTAL, so the engine books the difference to what it already booked and the same figure again
    /// books nothing (`vike_execution::Account::apply_commission_correction`); emits nothing when the report states the commission
    /// the engine was already told.
    ///
    /// Nothing is emitted, and the reason is said, for a report this venue's shapes cannot make a correction of:
    /// a non-finite commission; a currency other than the one the commission was stated in (the correction is an amount
    /// in THAT currency); and an exactly-`0.0` report over a commission already non-zero, because an unset protobuf field
    /// is indistinguishable from a real zero (module doc) and must never zero out a commission the fill carried.
    ///
    /// ⚠ The memory is this mapper's: a rebuilt connection starts with none, so a revision that arrives after a
    /// rebuild is not told (its replayed pair is the engine's `seen_trade_ids` duplicate).
    pub(super) fn late_commission(&mut self, c: IbkrCommissionReport) -> Vec<Event> {
        let Some(book) = self.commission_book.get_mut(&c.exec_id) else {
            // An untaught fill (nothing was emitted for it) or an execution past the book's bound: as before.
            return vec![];
        };
        if !c.commission.is_finite() {
            tracing::warn!(
                exec_id = %c.exec_id,
                commission = c.commission,
                "ibkr: a commissionReport for an already-emitted fill carries a non-finite commission - ignored, \
                 the engine's fee for this execution is unchanged"
            );
            return vec![];
        }
        let stated = if book.fill_asset.is_empty() { &book.told_asset } else { &book.fill_asset };
        if !stated.is_empty() && !c.currency.is_empty() && !stated.eq_ignore_ascii_case(&c.currency)
        {
            tracing::warn!(
                exec_id = %c.exec_id,
                commission = c.commission,
                currency = %c.currency,
                stated_in = %stated,
                "ibkr: a commissionReport for an already-emitted fill states its fee in another currency than \
                 the one the engine holds it in - ignored (a correction is an amount in the fee's own currency); \
                 reconcile the fee by hand"
            );
            return vec![];
        }
        if c.commission == 0.0 && (book.fill_commission != 0.0 || book.told_extra != 0.0) {
            tracing::warn!(
                exec_id = %c.exec_id,
                fill_commission = book.fill_commission,
                told_extra = book.told_extra,
                "ibkr: a commissionReport of exactly 0.0 arrived for a fill whose fee is already non-zero - ignored \
                 (an unset field is indistinguishable from a real zero, and must not undo a fee)"
            );
            return vec![];
        }
        let extra = c.commission - book.fill_commission;
        if (extra - book.told_extra).abs() < COMMISSION_EPS {
            return vec![]; // the commission the engine already holds: a re-send or a replay
        }
        let previous = book.told_extra;
        book.told_extra = extra;
        if book.told_asset.is_empty() {
            book.told_asset = c.currency.clone();
        }
        let asset =
            if book.fill_asset.is_empty() { c.currency.as_str() } else { book.fill_asset.as_str() };
        tracing::info!(
            exec_id = %c.exec_id,
            order_client_id = %self.ids.sessions().display(book.key),
            commission = c.commission,
            fill_commission = book.fill_commission,
            extra,
            previous,
            currency = %asset,
            "ibkr: the commission of an execution whose fill went out earlier is now stated (or revised): \
             a fee adjustment is sent so the account books the difference"
        );
        let adjustment = Event::CommissionCorrection(CommissionCorrectionEvent {
            trade_id: book.trade_id.clone(),
            order_client_id: book.key,
            venue: vike_model::Venue::Ibkr,
            symbol: Symbol::new(&book.symbol),
            last_price: book.px,
            extra_commission: extra,
            commission_asset: vike_model::Asset::from_word(asset),
            timestamp: book.ts,
        });
        vec![adjustment]
    }

    /// Park a commission whose execution has not arrived yet. Bounded by
    /// [`MAX_PARKED_COMMISSIONS`]: at the cap the OLDEST park is evicted and `warn!`ed.
    ///
    /// **Oldest-first is the correct direction here** (the mirror of #937's front-trim, for the
    /// opposite reason): the oldest park has had the longest opportunity for its execDetails to
    /// arrive and still has not, so it is the likeliest to be genuinely orphaned, while the
    /// newest parks are precisely the ones still mid-race. The `min_by_key` scan is O(n), but it
    /// runs ONLY at the cap.
    pub(super) fn park_commission(&mut self, c: IbkrCommissionReport) {
        // A duplicate commission replaces its own entry and cannot grow the map, so it must not
        // evict anything.
        if self.commissions.len() >= MAX_PARKED_COMMISSIONS
            && !self.commissions.contains_key(&c.exec_id)
        {
            // Resolved to an OWNED key first, so the `iter()` borrow of `self.commissions` is
            // provably over before the `remove` below takes it mutably.
            let oldest =
                self.commissions.iter().min_by_key(|(_, pc)| pc.seq).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.commissions.remove(&oldest);
                // The ONE path that can still lose something, so it is loud. What is lost is a
                // COMMISSION figure, not a fill — unless that execution does eventually arrive, in which
                // case it buffers into `pending` and strands (the documented residual; the cap is
                // ~5x above any realistic in-flight depth, so reaching it is already pathological
                // and this line is the evidence).
                tracing::warn!(
                    exec_id = %oldest,
                    cap = MAX_PARKED_COMMISSIONS,
                    "ibkr: parked-commission cap reached — evicted the oldest unjoined commission; \
                     if its execDetails still arrives, that fill will strand in `pending`"
                );
            }
        }
        let seq = self.commission_sequence;
        self.commission_sequence += 1;
        tracing::debug!(
            exec_id = %c.exec_id,
            "ibkr: commissionReport arrived before its execDetails — parked for join"
        );
        self.commissions.insert(
            c.exec_id,
            PendingCommission { commission: c.commission, currency: c.currency, seq },
        );
    }

    /// Record that a fill has been emitted for `exec_id`, so any re-delivered half of that pair is
    /// a no-op. Bounded by [`MAX_EMITTED_EXECUTION_IDS`], evicting the OLDEST first — the oldest
    /// execution is the least likely to still be replayed, and (unlike a `pending` eviction) losing
    /// the record cannot lose a fill.
    pub(super) fn note_emitted(&mut self, exec_id: String) {
        if self.emitted.len() >= MAX_EMITTED_EXECUTION_IDS && !self.emitted.contains_key(&exec_id) {
            // Resolve to an OWNED key first so the `iter()` borrow ends before the `remove`.
            let oldest = self.emitted.iter().min_by_key(|(_, seq)| **seq).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.emitted.remove(&oldest);
            }
        }
        let seq = self.emitted_sequence;
        self.emitted_sequence += 1;
        self.emitted.insert(exec_id, seq);
    }

    /// Age every buffered-but-unjoined execution against `now_ms` and report what to do about the
    /// ones past `grace_ms`. Called by the exec loop on a fixed cadence; **emits no events and
    /// removes nothing** — it only annotates `pending` and hands the caller a decision.
    ///
    /// `now_ms` is an opaque MONOTONIC millisecond stamp: only differences of it are used, so the
    /// caller should derive it from an `Instant` (immune to wall-clock jumps) and tests can pass
    /// any literal. Nothing in this module reads a clock (module doc).
    ///
    /// ## Why this exists (module doc trap 5)
    /// The fill is emitted exclusively by the commission join, so an execution whose
    /// commissionReport never arrives — on an order that is never cancelled — used to be held
    /// forever and its fill never emitted: position and realized PnL silently short, with no trace.
    ///
    /// ## Why it recovers rather than emits
    /// The three shapes that "just emit it" could take are all worse:
    /// - `commission: 0.0` — silently understates cost basis on every recovered fill. A silent
    ///   wrong number is worse than a loud missing one, and this is the one thing the fix must not
    ///   do.
    /// - a commission-optional `FillEvent` — `commission` is a bare `f64` with no way to say
    ///   "unknown"; giving it one is a `vike-model` wire-schema change touching every venue, the
    ///   journal and the parity fixtures. Out of this crate. It remains the ONLY way to close the
    ///   final residual below.
    /// - flush on a `Filled` order status — unsafe, and already ruled out: that status routinely
    ///   arrives BETWEEN the two halves, so it would turn ordinary fills into zero-commission
    ///   partials and desynchronise `fill_state`.
    ///
    /// The venue has the number, so ask for it. `reqExecutions` re-delivers the current day's
    /// executions AND their commission reports, whereupon the ordinary join emits the fill with the
    /// REAL commission. Each entry gets [`MAX_PENDING_RECOVERY_ATTEMPTS`] requests, each restarting
    /// its clock; the entry is NEVER evicted, so even a very late commissionReport still emits it
    /// correctly.
    ///
    /// ## The residual, stated rather than hidden
    /// If IBKR genuinely has no commissionReport for an execution (or it aged past the current-day
    /// window `reqExecutions` is limited to), the fill still does not emit — it is reported ONCE as
    /// a [`StrandedFill`] carrying everything an operator needs, and held. Closing that last case
    /// needs the commission-optional `FillEvent` above.
    pub(crate) fn sweep_pending(&mut self, now_ms: i64, grace_ms: i64) -> PendingSweep {
        let mut out = PendingSweep::default();
        for (exec_id, p) in self.pending.iter_mut() {
            let first = *p.first_seen_ms.get_or_insert(now_ms);
            if now_ms.saturating_sub(first) < grace_ms {
                continue;
            }
            if p.recovery_attempts < MAX_PENDING_RECOVERY_ATTEMPTS {
                p.recovery_attempts += 1;
                p.first_seen_ms = Some(now_ms); // restart the clock for the next attempt
                out.recover.push(exec_id.clone());
            } else if !p.escalated {
                p.escalated = true;
                out.stranded.push(StrandedFill {
                    exec_id: exec_id.clone(),
                    order_client_id: self.ids.sessions().render(p.key),
                    order_id: p.order_id,
                    symbol: p.symbol.clone(),
                    side: p.side,
                    shares: p.shares,
                    price: p.price,
                });
            }
        }
        // `HashMap` iteration order is random; sort so the result (and every log line built from
        // it) is deterministic.
        out.recover.sort();
        out.stranded.sort_by(|a, b| a.exec_id.cmp(&b.exec_id));
        out
    }

    /// Mint the joined `Fill` for `exec_id` and decide partial-vs-final. The ONE place a joined
    /// `FillEvent` is built, reached from BOTH arrival orders — so neither ordering can drift from
    /// the other in what it emits or in how it advances `fill_state`.
    pub(super) fn join_fill(
        &mut self,
        exec_id: &str,
        p: PendingFill,
        commission: f64,
        currency: &str,
    ) -> Vec<Event> {
        let fill = FillEvent {
            // Validated at ingress and carried on the entry — see `PendingFill`. Equal to `exec_id`
            // by construction (the entry was stored under it), so the joined fill and the
            // cancel-flush fill cannot disagree about the dedup key.
            trade_id: p.trade_id.clone(),
            order_client_id: p.key,
            venue: vike_model::Venue::Ibkr,
            symbol: Symbol::new(&p.symbol),
            side: p.side,
            last_qty: p.shares,
            last_price: p.price,
            commission,
            commission_asset: vike_model::Asset::from_word(currency),
            liquidity_side: Default::default(),
            timestamp: p.ts,
            mark_price: None,
            position_side: Default::default(),
        };
        // Record the emit BEFORE the partial-vs-final decision: a re-delivered half of this pair
        // must be a no-op on both sides from here on (see the `emitted` field doc).
        self.note_emitted(exec_id.to_string());
        // What the engine is told the commission is, kept so a LATER report for this execution (IB revising it) can be
        // told as a correction. Not for the fill of an order nobody taught (below): it emits nothing.
        if !p.untaught {
            self.note_commission_book(
                exec_id,
                CommissionBook {
                    trade_id: p.trade_id.clone(),
                    key: p.key,
                    symbol: p.symbol.clone(),
                    px: p.price,
                    ts: p.ts,
                    fill_commission: commission,
                    fill_asset: currency.to_string(),
                    told_extra: 0.0,
                    told_asset: String::new(),
                    seq: 0,
                },
            );
        }
        let order_id = p.order_id;
        // A recovered fill (an order that finished while the connection was down) is always a partial and
        // touches no bookkeeping: its `order_id` may even be another order's.
        if !p.recovered
            && let Some(st) = self.fill_state.get_mut(&order_id)
        {
            st.filled += p.shares;
            // The learning ended while this order's last commission was still outstanding: its totals were
            // not settled then (they would have been settled against a `filled` that lacked this fill and
            // this fill counted twice), so they are settled now that nothing of it is unjoined.
            if self.learning == Learning::Done && !self.has_unjoined(order_id) {
                self.settle_order(order_id);
            }
        }
        let final_fill = if p.recovered {
            false
        } else {
            match self.fill_state.get(&order_id) {
                Some(st) => st.filled + LOCAL_VIEW_QUANTITY_TOLERANCE >= st.total,
                None => true, // unknown total → terminal (external/rebound; preserves prior behaviour)
            }
        };
        if final_fill {
            self.ids.forget(order_id);
            self.accepted.remove(p.key);
            self.unacked.remove(&order_id);
            self.fill_state.remove(&order_id);
            self.retire_key(p.key);
            // A cancel that waited for this fill's commission is moot: the order completed.
            self.held_cancels.remove(&order_id);
            self.note_ended(order_id, p.key);
        }
        let held_key = (!p.recovered && !final_fill)
            .then(|| self.held_cancels.get(&order_id).map(|h| h.key))
            .flatten();
        // `[Fill, wrap]`, like every other bridge (`vike_bridge_core::terminal_events`): the bare
        // `Fill` is what reaches `Account::apply_fill` (position, realized PnL, commission), the
        // wrapper only advances the order's FSM. Both carry the same `trade_id` (the IB execution
        // id), the dedup key of both folds.
        // ...except the fill of an order nobody taught this connection (rebound from the venue, `is_untaught`): all of
        // the bookkeeping above ran (its fill tracking, the dedup, the retirement of an order that completed), but
        // no event leaves the bridge for it - nothing for the engine to book or drop by spelling, and no repeat
        // record for a fact the engine already folded. The order's cancel below is not a fill and still goes out.
        let mut out: Vec<Event> = if p.untaught {
            Self::log_untaught_fill(
                &self.text(p.key),
                exec_id,
                p.side,
                p.shares,
                p.price,
                &p.symbol,
            );
            Vec::new()
        } else {
            terminal_events(p.key, fill, p.ts, final_fill)
        };
        // The cancel held back for the commissions of this order's fills goes out behind the last of them.
        if let Some(key) = held_key
            && !self.has_unjoined(order_id)
        {
            out.extend(self.finish_cancel(order_id, key));
        }
        out
    }

    /// Whether a fill of `order_id` (an order of THIS connection, not a recovered one) still waits for its
    /// commission.
    pub(super) fn has_unjoined(&self, order_id: i32) -> bool {
        self.pending.values().any(|pf| !pf.recovered && pf.order_id == order_id)
    }

    /// Remember what the engine was told the commission of `exec_id`'s fill is ([`CommissionBook`]). Bounded like `emitted`,
    /// oldest first: an evicted execution's late report is a no-op again, which is what it was before decision 0238.
    pub(super) fn note_commission_book(&mut self, exec_id: &str, mut book: CommissionBook) {
        if self.commission_book.len() >= MAX_EMITTED_EXECUTION_IDS
            && !self.commission_book.contains_key(exec_id)
        {
            let oldest =
                self.commission_book.iter().min_by_key(|(_, b)| b.seq).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.commission_book.remove(&oldest);
            }
        }
        book.seq = self.commission_book_sequence;
        self.commission_book_sequence += 1;
        self.commission_book.insert(exec_id.to_string(), book);
    }
}
