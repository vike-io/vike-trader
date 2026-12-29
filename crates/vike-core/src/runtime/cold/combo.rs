//! `lower_combo` — one `OrderIntent::Combo` lowered onto the engine apply surface.
//!
//! **`lower_combo` names its account and takes LEG LIMITS on paper only** (wave 6 of the order kinds). It opens with
//! `lower_bracket`'s account step (`OrderCombo::account`, `refuse_unheld_account("combo", ..)` before the ambiguity gate and the
//! mint). A combo whose sender named its id (`OrderCombo::order_client_id`) is placed under it, nothing minted, and an id the node
//! already holds refuses it WHOLE before anything is journaled or sent (`lower_order_list`'s rule and words,
//! `cold/order_list.rs`'s `order_key_in_use` and `refuse_order_id_in_use`). The combo's own ring notes are typed (`core.order.combo.*`, their words start `combo `), and the CLI
//! one-shot matches them by id (an older node's words by that prefix); a reused id's single-submit line and a stopped account's line are the shared ones. A combo priced by its legs (`vike_model::OrderComboLeg::limit`) is sent only to an engine whose `stated_tier()` is `paper`
//! (decision 0201's rule: the seed is no proof), whose book fills it by `vike_model::combo_legs_cross`; on every other engine it is
//! minted, journaled and rejected TERMINAL in the no-combo-venue shape, in words saying no venue row takes a leg limit (no capability
//! axis until a venue does; a venue with no combo keeps its own words). **`OrderIntent::Exercise` mints nothing**: its account
//! resolves the same way, a bare venue of several accounts is refused as ambiguous, and then every venue refuses it in the words of
//! `crates/vike-venues/src/venue_caps.rs`'s `exercise_refusal` (its arms are each roster venue's words; an id off
//! the roster in the core's own words), so the core names no venue. Both per command, never on the fold.
//! An ACCEPTED combo's legs, which `lower_combo` writes into `extra_symbols` with no `AdmitSymbol`, are handed to the host
//! (`CoreConfig::on_combo_legs`, once per combo the gate accepted, with its id and every leg but the engine's own symbol, after the submit; `None` on every replay core), whose
//! closure only queues them: `vike-tradehub` commits each leg to the gatewayhub so the venue's reconcile client reads it, and
//! forgets it there once no live combo and no position needs it. The engine keeps listing the leg either way.
//! Tests: `runtime/tests/apply/combo.rs`.

use super::*;
use vike_model::orders::client_id::{OrderClientIdIntent, OrderClientIdLabels};

impl<C: ExecutionClient> CoreThread<C> {
    /// Lower one [`OrderIntent::Combo`] onto the engine apply surface.
    ///
    /// `venue_supports_combo` is passed IN rather than read here so the static-registry lookup
    /// stays at the call site and this function is a pure function of the answer.
    /// [`vike_model::build_combo`] deliberately leaves `symbol` EMPTY for the venue adapter to
    /// resolve at submit, so a `true` caps row is a PROMISE the adapter really does that step —
    /// the registry keeps every other venue's combo on the terminal-reject path below, the
    /// protection that stops an empty-symbol order reaching a live venue. DERIBIT is the one
    /// `true` row (pinned by `vike_model`'s `combo_support_is_deribit_only`): its `submit_order`
    /// routes a non-empty `combo_legs` through `private/create_combo` + the orientation solve
    /// (`vike_deribit::execution::combo`), proven live by the gated `deribit_combo_smoke` order lifecycle.
    ///
    /// Shape, in order:
    /// 0. **The account the spec names** (`OrderCombo::account`) resolves first, `lower_bracket`'s
    ///    account step: an unheld account is refused by name and nothing is minted.
    /// 1. **Validate, THEN mint ONE order client id for the whole combo** — never one per leg — or take the one
    ///    its sender named (`OrderCombo::order_client_id`), refusing the combo whole, nothing sent,
    ///    when this node already holds that id (`lower_order_list`'s rule). A combo is ONE
    ///    order everywhere downstream (one order client id, one `OrderRecord`, one event stream) because the
    ///    VENUE is the group manager; `build_combo` carries every leg on that single request. An
    ///    invalid (hand-built) spec refuses BEFORE the mint — no order-client-id-sequence gap.
    /// 2. **Write-ahead journal** of the resolved request (`append_minted_submit`), exactly as the
    ///    `Submit`/`Bracket` arms do: the `Command` record for this intent carries the PRE-mint
    ///    `OrderCombo` with no order client id at all, so without this a combo that terminalizes without ever
    ///    filling has no recorded terms for a reader of the journal. Journaled BEFORE the capability
    ///    and risk refusals on purpose — a refused combo is precisely the audit trail worth
    ///    keeping. (The invalid-spec refusal precedes the mint, so there is nothing to journal.)
    /// 3. **Venue capability.** A venue that cannot take a combo gets a SYNTHESIZED TERMINAL
    ///    lifecycle — `OrderSubmitted` then `OrderRejected` — never a silent drop (the emitter-split
    ///    contract: no order may vanish, and a dead venue path must synthesize the terminal
    ///    itself). Registered first so the FSM has an entry for those two events to advance. A combo
    ///    priced by its legs (`OrderComboLeg::limit`) takes the same terminal reject, in its own words, on
    ///    every engine whose stated tier is not `paper`: no venue row takes a leg limit, and only the
    ///    paper book fills one (wave 6 of the order kinds; no capability axis until a venue does).
    /// 4. **Risk.** [`vike_risk::RiskGate::check_combo`] crosses every leg as a synthetic
    ///    single-leg order and ACCUMULATES the admitted legs' commitments, so N legs cannot each
    ///    fit inside the same unchanged free buying power. A veto surfaces as `OrderDenied` — the
    ///    same event a single-order veto produces, captured for `Strategy::on_order_event` exactly
    ///    as `gate_and_register` captures it — and the combo never enters the registry. Ahead of it,
    ///    the spot rule on every leg the combo sells (`Engine::combo_cash_denial`, a plain
    ///    sell's `cash_oversell_denial` per leg) denies the same way, naming the leg.
    /// 5. **Submit.** Admit every leg symbol into the engine's `extra_symbols` scope (leg fills
    ///    carry LEG symbols; without this the bare-`Fill` symbol filter drops them and the Account
    ///    stays flat), then register + hand the request to the client, mirroring
    ///    `Engine::submit_order`'s tail. The venue emits the rest of the lifecycle. Last, the
    ///    host hears the legs (`CoreConfig::on_combo_legs`): the half of an admission the core cannot
    ///    make, telling the venue's reconcile client to read them.
    ///
    /// Returns the order client id when the combo reached the venue AND when it was REFUSED after the mint: the
    /// RiskGate denial (an `OrderDenied`) and the no-combo-venue reject (`venue_supports_combo` false,
    /// or leg limits off paper: `OrderSubmitted` + `OrderRejected`) each name an order that was minted
    /// and journaled, exactly as `lower_submit`'s RiskGate and capability refusals do, so the mount that
    /// built it is attributed the event. The refusals BEFORE the mint (an unheld account, ambiguity, an
    /// invalid spec, a given id already in use) mint nothing and return empty.
    /// Validation runs BEFORE the mint (the `ArmConditional` mint-after-validation rule: a refused spec that
    /// burned an order client id would leave a sequence gap, and a gap is only diagnostic while an id that
    /// exists but names no order stays impossible); the capability and risk refusals mint FIRST
    /// because their refusal events must NAME an order — the same trade-off the single-order path
    /// makes when it mints ahead of the gate.
    ///
    /// COLD PATH: this runs per ORDER, never per market message, so the per-leg context snapshot
    /// and its `Vec` are off the measured p99 core hop. No logging happens on the fold path.
    ///
    /// How often: once per `Combo` intent, in a backtest and live; never for another order.
    pub(crate) fn lower_combo(
        &mut self,
        spec: vike_model::OrderCombo,
        now: i64,
        venue_supports_combo: bool,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        // **THE SPEC NAMES ITS ACCOUNT, resolved BEFORE the ambiguity gate below**: `lower_bracket`'s
        // account step, for its reason (decision 0254: a combo is ONE order on ONE account). An unheld
        // account is refused by name before anything is minted; `account: None` short-circuits, so a
        // spec that names no account keeps the caller's route.
        let route = match spec.account.as_ref() {
            None => route,
            Some(account) => {
                match self.route_for_payload_account(route, spec.venue.word(), account) {
                    Some(resolved) => resolved,
                    None => {
                        self.refuse_unheld_account("combo", spec.venue, account);
                        self.pump_client();
                        return Vec::new();
                    }
                }
            }
        };
        // §4.2 row 1, the risk-INCREASING side of §4.5's law — refused FIRST, ahead of even the
        // spec validation, because a refusal that cannot name a book is not about the spec at all.
        // Empty return, matching every other refusal in this function.
        if let Some(candidates) = self.ambiguous_accounts(route, spec.venue) {
            self.refuse_ambiguous("combo", spec.venue, &candidates);
            self.pump_client();
            return Vec::new();
        }
        let engine_index = self.route_of_venue(route, spec.venue).unwrap_or(0);
        // Validate FIRST, mint SECOND. `OrderCombo` cannot normally be invalid (`validate` runs in
        // both its constructor and its `Deserialize`), so a failure here is a hand-built spec.
        // Refuse loudly, mint nothing, emit nothing: there is no order to name yet — and minting
        // one would burn an order client id into a sequence gap (see the doc above). `pump_client` still runs,
        // for uniformity with every other arm's tail.
        if let Err(refusal) = spec.validate() {
            self.say_note(&NoteCoreOrder::ComboRefused { refusal });
            self.pump_client();
            return Vec::new();
        }
        // A combo whose SENDER named its id (`OrderCombo::order_client_id`: a remote combo, retry-safe)
        // is placed under it, and an id this node already holds refuses the combo WHOLE before
        // anything is journaled or sent, in a single submit's words for a reused id, as
        // `lower_order_list` refuses a list. No id (or an empty one, as a submit's) is minted.
        // its id as text (the core's text stores) and as its key (its request, its events)
        let (order_client_id, key) = match spec.order_client_id.filter(|key| !key.is_empty()) {
            Some(key) => {
                let given = self.name_of_key(key);
                if self.order_key_in_use(engine_index, key) {
                    self.refuse_order_id_in_use(engine_index, key);
                    let venue = spec.venue;
                    self.say_note(&NoteCoreOrder::ComboOrderIdInUse { venue, order: given });
                    self.pump_client();
                    return Vec::new();
                }
                (given, key)
            }
            // ONE id on the routed engine's plan. A combo holds no one position, so its intent is its side
            // read flat (`OL` or `OS`).
            None => {
                let (src, strat) = self.order_client_id_who(route);
                let intent = OrderClientIdIntent::of(spec.side, false, false, 0.0);
                let labels = OrderClientIdLabels::new(src, strat, intent);
                self.mint_plain(engine_index, (src, strat), labels)
            }
        };
        let Ok(mut req) = vike_model::build_combo(&spec, key) else {
            // Unreachable: `validate` passed just above and `build_combo`'s only failure IS
            // `validate` on the same immutable spec. Refuse gracefully anyway — never panic in
            // the fold.
            self.say_note(&NoteCoreOrder::ComboRevalidationFailed);
            self.pump_client();
            return Vec::new();
        };
        req.timestamp = now;
        // numbered as the single-submit arm numbers it (`number_lowered`), its row included; a mint that drew no text
        // (a live core's) by its key, its text rendered once for the reply and the log
        let given = spec.order_client_id.is_some_and(|key| !key.is_empty());
        let combo_slot = Some(if order_client_id.is_empty() {
            self.number_lowered_key_cold(key, engine_index)
        } else {
            self.number_lowered(&order_client_id, key, engine_index, !given)
        });
        let order_client_id = self.named(order_client_id, key);
        self.journal_minted_submit(engine_index, &req, now);
        // Stamp the engine clock BEFORE the gate, mirroring the single-order path (the `Submit`
        // arm stamps ahead of `submit_order`): a denied combo must not leave `now_ms` stale.
        self.engine_mut(engine_index).now_ms = now;

        // A STOPPED account refuses the combo (`refuse_for_stopped_account`), terminal, never sent.
        if self.refuse_for_stopped_account(engine_index, &req, now) {
            self.pump_client();
            return vec![order_client_id];
        }

        // A combo priced by its legs is filled only by a PAPER book (`vike_model::combo_legs_cross`):
        // no venue row takes a leg limit (deribit prices a combo by its net), so on any engine whose
        // STATED tier is not `paper` (the seed is no proof, decision 0201; a replay core rebuilt from a
        // snapshot carries the statement) it takes the no-combo-venue reject below, in its own words.
        let legs_off_paper = venue_supports_combo
            && spec.legs.iter().any(|l| l.limit.is_some())
            && self.engine(engine_index).stated_tier() != Some(vike_model::AccountTier::Paper);
        if !venue_supports_combo || legs_off_paper {
            let venue = spec.venue;
            // the event's `error` says it (its twin, on the ring): no line of its own
            let (log, refusal) = if legs_off_paper {
                (
                    "combo REJECTED: no venue takes a limit per combo leg",
                    crate::runtime::refusals::RefusalCoreOrder::ComboLegLimit { venue }
                        .error_code(),
                )
            } else {
                (
                    "combo REJECTED: venue declares no combo support",
                    crate::runtime::refusals::RefusalCoreOrder::ComboUnsupported { venue }
                        .error_code(),
                )
            };
            // No order may silently vanish. There is no venue client on the other side of this to
            // emit the lifecycle, so synthesize the whole terminal sequence locally. Registered
            // FIRST so the FSM has an entry for `OrderSubmitted` (Initialized -> Submitted) and
            // then `OrderRejected` (-> Rejected) to advance through. Per-ORDER log, off the fold.
            tracing::warn!(target: "vike_core::core", order_client_id = %order_client_id, venue = %spec.venue, "{log}");
            let engine = self.engine_mut(engine_index);
            let mut mo = vike_model::OrderRecord::new(req.clone());
            mo.created_ms = Some(now);
            engine.registry.insert_full_as(key, mo, combo_slot);
            self.publish_synthesized(
                engine_index,
                Event::OrderSubmitted(vike_model::events::OrderSubmitted {
                    order_client_id: key,
                    timestamp: now,
                }),
                None,
            );
            self.publish_synthesized(
                engine_index,
                Event::OrderRejected(OrderRejected {
                    cause: None,
                    order_client_id: key,
                    timestamp: now,
                    error: Some(vike_errors::NestedError::new(refusal)),
                }),
                None,
            );
            self.pump_client();
            // NAMES the rejected order, like `lower_submit`'s capability reject: it was minted,
            // journaled and registered (terminal), and `apply_strategy_intent` attributes only what
            // it is returned.
            return vec![order_client_id];
        }

        // Snapshot each leg's own risk facts BEFORE reaching for the gate: `check_combo` takes
        // `leg_context` by `Fn`, and a closure reading the engine's `account` live would borrow the
        // engine immutably while `gate` is borrowed mutably off that same struct. A `Vec` (not a
        // map) because a combo is 2..~6 legs — the linear probe is cheaper than hashing, and this
        // is a per-order path anyway.
        let mut leg_contexts: Vec<(vike_marketdata::Symbol, vike_risk::RiskContext)> =
            Vec::with_capacity(spec.legs.len());
        {
            let engine = self.engine(engine_index);
            // Equity is an ACCOUNT-level fact — identical for every leg — folded ONCE, and only
            // when the margin knob is armed for at least one leg (`resolved_equity` is
            // O(positions); per-order path, still not free). One-price law: resolver-priced,
            // the SAME `config.price_config` source the snapshot/sampler/watchdog read.
            let armed_any =
                spec.legs.iter().any(|l| engine.gate.limits.initial_margin_for(l.symbol).is_some());
            // The ACCOUNT-aggregate ceiling is a per-ENGINE fact, so whether it is armed is
            // loop-invariant — read once here, beside the equity gate above and for the same
            // reason: the fold it guards is O(positions + live orders), and a deployment that wrote
            // no `max_account_exposure` must pay nothing for a lane it did not turn on. (The FOLD
            // itself is not loop-invariant; it excludes the leg's own symbol, so it runs per leg.)
            let account_ceiling_armed = engine.gate.limits.max_account_exposure.is_some();
            // The open-position limits (RISK-10), likewise a per-ENGINE fact read once: the counts are gathered per
            // leg only when one of them is stated.
            let counts_armed = engine.gate.limits.arms_open_positions();
            // ⚠ `sizing_equity`, not `resolved_equity` — the combo twin of `gate_and_register`'s
            // own line. This is the buying-power basis a combo is ADMITTED against, so
            // `RiskLimits::max_sizing_equity` applies and a lower figure can only refuse sooner.
            // Bit-identical when no ceiling is armed; the margin-CALL sweep keeps the uncapped
            // resolver, and `vike_execution::Engine::sizing_equity`'s doc carries the asymmetry.
            let equity = if armed_any {
                engine.sizing_equity(engine.equity_seed, &self.hot.config.price_config)
            } else {
                0.0
            };
            for leg in &spec.legs {
                // THE gate's margin (`Engine::gate_margin_used`, the single order's too), the
                // open positions and the live un-filled orders, priced PER LEG: a combo has no single
                // order symbol, so a no-override position or order falls back to THE LEG BEING PRICED's
                // rate, which is why this runs per leg rather than once: two legs with different rates
                // price the same no-override position differently, exactly as two naked orders on
                // those symbols would. An unarmed leg (`initial_margin_for` None) gets the single path's unarmed
                // tuple: the buying-power check is off for it and never reads these fields.
                // `check_combo` threads each admitted leg's own margin on top of this baseline itself.
                let (leg_equity, margin_used) = if let Some(leg_initial_margin) =
                    engine.gate.limits.initial_margin_for(leg.symbol)
                {
                    (
                        equity,
                        engine.gate_margin_used(
                            &self.hot.config.price_config,
                            leg_initial_margin,
                            &key,
                        ),
                    )
                } else {
                    (0.0, 0.0)
                };
                // The leg's own position size as a plain order on it is judged (a leg carries no
                // reduce-only flag, so `cover_position_size_of_key` would answer this same figure), reused for
                // the resolver's side-aware quote choice below exactly as the single-order gate does.
                let pos = engine.gate_position_size_of_key(leg.symbol);
                let (quote_rate, quote_stale) = engine.account.quote_leg(leg.symbol, now);
                leg_contexts.push((
                    leg.symbol,
                    vike_risk::RiskContext {
                        position_size: pos,
                        // The leg's notional/exposure REFERENCE shares the resolver with the
                        // per-leg equity/margin folded above (the one-price law, as in
                        // `gate_and_register`): priced through the position's OWN side chain under
                        // `config.price_config`, the SAME basis the snapshot/sampler/watchdog read.
                        // `check_combo` DENIES a leg whose reference is missing, non-finite or <= 0
                        // (`leg <sym>: no-mark`) precisely because a zero reference makes every
                        // price-based limit (notional cap, exposure, buying power) vacuous at once —
                        // a `Missing` resolution maps to 0.0, so that refusal holds.
                        mark_price: engine
                            .resolved_position_price(
                                engine.instrument(leg.symbol),
                                pos,
                                &self.hot.config.price_config,
                            )
                            .unwrap_or(0.0),
                        trading_state: engine.trading_state,
                        now_ms: now,
                        equity: leg_equity,
                        margin_used,
                        // `check_combo` re-derives each leg's own reduce_only from the PROJECTED
                        // book, so the reversing-leg margin credit `gate_and_register` computes has
                        // no single-symbol meaning here. Left 0.0 so the crossing errs strictly
                        // HIGH — the gate's own stance ("a combo must never pass a gate its naked
                        // legs would fail").
                        closing_credit: 0.0,
                        contract_value: engine.account.contract_value_of_key(leg.symbol),
                        // The leg's quote currency, as the single-order gate reads it: the rate the
                        // value carries and whether it has gone stale at this combo's `now`.
                        quote_rate,
                        quote_stale,
                        // The ACCOUNT-aggregate ceiling's other half, per leg — this account's
                        // gross exposure with THIS leg's symbol's POSITION left out, so
                        // `check_combo` can add each leg's own projection back on, plus every live
                        // resting order the account already has out. Folded only when the ceiling
                        // is armed, the same discipline `gate_and_register`'s single-order twin
                        // follows and for the same reason (it is O(positions + orders), and a
                        // deployment that wrote no `max_account_exposure` must pay nothing for it).
                        // ⚠ Per LEG rather than once for the combo: the excluded symbol differs.
                        // `check_combo` threads each admitted leg's own committed notional on top
                        // of this baseline itself, exactly as it does for margin.
                        // ⚠ `key` is the JUDGED order — this combo's own, minted above and not yet
                        // registered, so it excludes nothing today. It is passed
                        // because the producer's contract is "leave out the order being judged",
                        // and a combo that ever became re-judgeable (a modify) would need exactly
                        // this and would have no other place to learn it.
                        // ⚠ Plus the lane-twin partner's book (`Engine::sibling_exposure`, 0.0
                        // for an engine with none), the same term `Engine::risk_context` adds.
                        account_exposure_excl_order: if account_ceiling_armed {
                            engine.resolved_account_exposure_excluding(
                                &leg.symbol,
                                &key,
                                &self.hot.config.price_config,
                            ) + engine.sibling_exposure
                        } else {
                            0.0
                        },
                        // The open-position counts, per LEG: the account's other symbols that hold a slot, this
                        // combo's other committed legs among them (`req`), plus the lane twin partner's, the same
                        // terms `Engine::risk_context` gathers for a single order. `check_combo` adds nothing.
                        open_positions_excl_symbol: if counts_armed {
                            engine
                                .open_positions_excluding(leg.symbol, &key, Some(&req))
                                .saturating_add(engine.sibling_open_positions())
                        } else {
                            vike_risk::RiskOpenPositions::default()
                        },
                    },
                ));
            }
        }

        // Account-level ctx. `check_combo` takes `trading_state` + `now_ms` from HERE and lets them
        // OVERRIDE whatever `leg_context` returns, so a `Reducing`/`Halted` account can never be
        // laundered into `Active` by the per-leg snapshot.
        let ctx = vike_risk::RiskContext {
            trading_state: self.engine(engine_index).trading_state,
            now_ms: now,
            ..Default::default()
        };
        // The spot rule on every leg the combo sells (`Engine::combo_cash_denial`), asked ahead of
        // the gate as `gate_and_register` asks the plain rule, so a refused combo takes no throttle slot.
        let verdict = match self.engine(engine_index).combo_cash_denial(&req) {
            Some(refusal) => vike_risk::RiskVerdict::denied(refusal),
            None => self.engine_mut(engine_index).gate.check_combo(&req, &ctx, |symbol| {
                // Total by contract. A symbol with no snapshot falls back to a default ctx whose
                // mark is 0.0, which `check_combo` DENIES as `no-mark` — the honest answer for a
                // symbol the runtime knows nothing about.
                leg_contexts.iter().find(|(s, _)| *s == symbol).map(|(_, c)| *c).unwrap_or_default()
            }),
        };
        // A replay core's: a verdict priced at the legs' marks is one a replay may give otherwise.
        let engine = self.engine_mut(engine_index);
        if engine.record_market_dependent && engine.gate.last_verdict_read_market_data() {
            engine.market_dependent.push(key);
        }

        let Some(admitted) = verdict.request.filter(|_| verdict.ok) else {
            // a refused verdict always carries its refusal (`RiskVerdict::denied`)
            let unstated = vike_risk::RefusalExecutionRisk::Plain {
                denial: vike_model::RefusalOrderDenial::Unstated,
            };
            let refusal = verdict.refusal.unwrap_or(unstated);
            let denial = refusal.denial();
            // built from the refusal's figures, as the engine's `publish_denial` builds it: no words
            let error = refusal.code();
            // Per-ORDER (not per-tick): a RiskGate veto is fault-adjacent, off the measured hop —
            // the same budget the single-order veto log takes in `gate_and_register`.
            tracing::warn!(
                target: "vike_core::risk",
                order_client_id = %order_client_id,
                reason = %refusal,
                "combo denied by RiskGate"
            );
            // Mirror `gate_and_register`'s veto capture for `Strategy::on_order_event`: a denied
            // combo never enters the registry, so the FSM-apply capture site can't see it — without
            // this a strategy would never learn its combo was vetoed. Routed by (venue, FIRST leg
            // symbol), CONSISTENTLY: the combo's own `req.symbol` is EMPTY by design (`build_combo`
            // leaves it for the adapter to resolve at submit), and the first leg is the spec's
            // defining leg — the mount trading it is the one that armed the combo. Gated on the
            // same mount flag as `applied_fills`.
            {
                let engine = self.engine_mut(engine_index);
                if engine.collect_applied_fills {
                    engine.order_events.push(vike_execution::execution_engine::OrderEventOut {
                        order_core_id: None,
                        // the denied combo's first leg, typed at its door
                        key: vike_model::InstrumentKey {
                            venue: req.venue,
                            symbol: req.combo_legs.first().map(|l| l.symbol).unwrap_or_default(),
                        },
                        order_client_id: key,
                        event: vike_model::OrderEvent {
                            // Stamped at DELIVERY (`dispatch_order_events`) off the order's facts, never
                            // here — one spelling of the rule. A combo is no placing verb's order, so in
                            // practice these stay `None`.
                            order_strategy_id: None,
                            rebalance_strategy_id: None,
                            kind: vike_model::OrderEventKind::Denied {
                                error: vike_errors::NestedError::new(error),
                                denial,
                            },
                        },
                    });
                }
            }
            // A denied combo never enters the registry — mirroring `gate_and_register`, where a
            // vetoed order is published as denied and dropped without registration.
            self.publish_synthesized(
                engine_index,
                Event::OrderDenied(vike_model::events::OrderDenied {
                    order_client_id: key,
                    timestamp: now,
                    denial: Some(denial),
                    error: Some(vike_errors::NestedError::new(error)),
                }),
                Some(&req),
            );
            self.pump_client();
            // NAMES the denied order, like `lower_submit`'s RiskGate refusal: it exists (minted,
            // journaled, an `OrderDenied` published) and `apply_strategy_intent` can only attribute
            // what it is returned.
            return vec![order_client_id];
        };

        // Mirrors `Engine::submit_order`'s tail (register + `client.submit`), open-coded
        // because the crossing above is `check_combo` — calling `submit_order` here would re-run
        // the SINGLE-order `check`, which prices the request off its SIGNED net (negative for a
        // credit structure, so every price-based limit inverts) and would burn a SECOND throttle
        // slot for one order.
        let engine = self.engine_mut(engine_index);
        // ADMIT every leg symbol into this engine's venue-event scope BEFORE the order is on the
        // wire: `Engine::on_event` gates a bare `Event::Fill` on `accepts_symbol_key` (the
        // account-wide-WS scoping filter), and a combo's leg fills arrive carrying LEG symbols —
        // the combo has no symbol of its own. Without this the `OrderFilled` wraps advance the
        // FSM (they route by order client id) while the `Account` never folds the fills and
        // `Strategy::on_fill` never fires — the strategy is blind to its own filled combo.
        // `extra_symbols` (the multi-symbol mechanism) stays the PRIMARY admission
        // because it also lets Funding/PositionLiquidated events on the leg symbols fold — leg
        // positions are REAL positions with real funding, and a fill-only route cannot carry
        // those. `Engine::owns_fill_symbol` ALSO routes a bare fill
        // whose order client id names a registered order and whose symbol is that order's own symbol or one
        // of its `combo_legs` — the safety net for fills, and the ONLY route that classifies the
        // venue's combo-instrument net-price print (deliberately NOT folded — a phantom position;
        // see that fn's doc + the deribit fill probe) — so the two mechanisms are complementary,
        // not alternatives. Replay-safe: the journaled `Command` re-runs this lowering on replay, and
        // `extra_symbols` rides the `EngineSnapshot`.
        let mut joined = false;
        for leg in &admitted.combo_legs {
            if !engine.accepts_symbol_key(leg.symbol) {
                engine.push_extra_symbol(leg.symbol);
                joined = true;
            }
        }
        // a series' moment plan reads whether its engine takes its symbol (`runtime/plans.rs`)
        if joined {
            self.move_plans();
        }
        let engine = self.engine_mut(engine_index);
        let mut mo = vike_model::OrderRecord::new(admitted.clone());
        mo.created_ms = Some(now);
        engine.registry.insert_full_as(key, mo, combo_slot);
        if engine.fence_send().is_err() {
            // The journal could not record it: NOT SENT, ended as `Engine::submit_order` ends a single order.
            self.report_registered(engine_index, key);
            self.publish_synthesized(
                engine_index,
                Event::OrderRejected(OrderRejected {
                    cause: None,
                    order_client_id: key,
                    timestamp: now,
                    error: Some(vike_errors::NestedError::new(
                        vike_execution::execution_engine::RefusalExecutionOrder::JournalCannotWrite
                            .error_code(),
                    )),
                }),
                None,
            );
            return vec![order_client_id];
        }
        let sent = engine.client.submit(&admitted, engine.registry.sessions());
        self.report_registered(engine_index, key);
        if sent.is_ok() {
            // a paper book clocks it by each moment's close from the next intake on (`tell_moment_close`)
            self.cold.combos_lowered = true;
            self.rare |= RARE_INTAKE_WORK;
        }
        if let Err(why) = sent {
            // the client never sent it: NOT SENT, ended as `Engine::submit_order` ends a single order
            self.publish_synthesized(
                engine_index,
                Event::OrderRejected(OrderRejected {
                    cause: None,
                    order_client_id: key,
                    timestamp: now,
                    error: Some(vike_errors::NestedError::new(
                        vike_execution::execution_engine::RefusalExecutionOrder::ClientNotSent {
                            why,
                        }
                        .error_code(),
                    )),
                }),
                None,
            );
        }
        self.pump_client();
        // ...and the HOST hears the legs (`CoreConfig::on_combo_legs`): it tells the venue's reconcile
        // client, which no `AdmitSymbol` told. Every leg of every accepted combo (the host de-duplicates),
        // never a refused one: those pushed nothing above.
        if let Some(tell) = self.hot.config.on_combo_legs.as_ref() {
            let engine = self.engine(engine_index);
            let legs: Vec<String> = admitted
                .combo_legs
                .iter()
                .filter(|leg| leg.symbol != engine.symbol)
                .map(|leg| leg.symbol.to_string())
                .collect();
            if !legs.is_empty() {
                tell(engine.route_key, order_client_id.as_str(), &legs);
            }
        }
        vec![order_client_id]
    }

    /// Tell every book series `id`'s bar opened at `open` reaches (the live moment's route, `tell_paper_bars_closed`'s)
    /// that the bar it hands next closes at that bar's close, its series' width on ([`ExecutionClient::moment_close`]):
    /// a paper book stamps its combo legs' marks by it, so legs on two intervals meet on their bars of one moment
    /// whichever ranks first (decision 0307). A venue client ignores it.
    ///
    /// How often: once per joining bar of a moment's intake on a core a combo was lowered on
    /// (`CoreCold::combos_lowered`, [`Self::moment_intake_work`]); never on any other core.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn tell_moment_close(&mut self, id: usize, open: i64) {
        let close = vike_marketdata::interval::bar_close(open, self.hot.bars[id].bar_ms);
        let (primary, engines) = self.series_route(id);
        let single = if self.rare & RARE_MULTI_ACCOUNT != 0 { None } else { primary };
        for engine_index in single.into_iter().chain(engines) {
            self.engine_mut(engine_index).client.moment_close(close);
        }
    }
}
