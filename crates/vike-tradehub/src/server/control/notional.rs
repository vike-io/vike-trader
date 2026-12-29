//! The NOTIONAL ceiling: an order sized at its engine's contract value and the price the door holds.

use super::*;
use vike_model::orders::client_id::OrderSessionsRead;

/// How long a passed modify's price outlives it here: far over the publisher's 15 ms poll plus the
/// core's coalescing, so the snapshot has caught up by the time it expires.
const RECENT_MODIFY_PRICE_TTL: Duration = Duration::from_secs(5);
/// Entries kept; the oldest is dropped first (the rate bucket already bounds how fast they arrive).
const RECENT_MODIFY_PRICE_CAP: usize = 64;

impl ControlLimits {
    /// Remember the price an allowed `Modify` carries (see [`Self::recent_modify_price`]).
    fn note_modify_price(&mut self, cmd: &CommandWire) {
        let CommandWire::Modify { order_client_id, new_price, new_trigger_price, .. } = cmd else {
            return;
        };
        // The price the modify NAMES, as [`Self::notional_reason`] sizes it: its price, else its trigger.
        let Some(p) = new_price.or(*new_trigger_price) else { return };
        if !p.is_finite() {
            return;
        }
        let now = Instant::now();
        self.recent_modify_price
            .retain(|(_, _, at)| now.duration_since(*at) < RECENT_MODIFY_PRICE_TTL);
        if self.recent_modify_price.len() >= RECENT_MODIFY_PRICE_CAP {
            self.recent_modify_price.remove(0);
        }
        self.recent_modify_price.push((order_client_id.clone(), p, now));
    }

    /// The highest price a recent allowed modify of `order_client_id` carried, if any is still within the TTL.
    fn recent_modify_price(&self, order_client_id: &str) -> Option<f64> {
        let now = Instant::now();
        self.recent_modify_price
            .iter()
            .filter(|(c, _, at)| {
                c == order_client_id && now.duration_since(*at) < RECENT_MODIFY_PRICE_TTL
            })
            .map(|(_, p, _)| *p)
            .max_by(f64::total_cmp)
    }

    /// Vet one command before it reaches the core. `Some(refusal)` ⇒ REFUSE (answered as the refusal
    /// frame, `Response::Refused`); `None` ⇒ allow. The rate token is consumed on EVERY command; the notional
    /// cap applies ONLY to order-INCREASING verbs that carry a price (Submit / Modify / Bracket) —
    /// Cancel/Flatten/MassCancel/MarketExit/SetTradingState are risk-reducing and never size-capped.
    ///
    /// `blocks` is the node's PUBLISHED engine blocks ([`crate::publish::PublisherHandle::engine_blocks`])
    /// — the one thing the notional cap reads from them is the instrument's contract value (kind and
    /// per-unit factor), and the private `notional_reason`'s doc carries the whole argument, including
    /// the empty case: `&[]` is "this surface knows no engine roster" and sizes at the default value
    /// (`Linear`, 1.0).
    ///
    /// `orders` are the rows a `Modify`'s id names, whose OPEN one it sizes, off the same published snapshot
    /// ([`crate::publish::PublisherHandle::orders_named_by`]) — the only way this edge learns
    /// which instrument a bare order client id rests on. Every other verb ignores it, and `&[]` is
    /// "the node does not know that order", which sizes a `Modify` at the default value as it always
    /// did; the same `notional_reason` doc carries the rest.
    pub fn vet(
        &mut self,
        cmd: &CommandWire,
        blocks: &[vike_execution::VenueBlock],
        orders: &[vike_execution::OrderView],
    ) -> Option<HubRefusal> {
        if let Some(refusal) = self.vet_rate() {
            return Some(refusal);
        }
        self.vet_notional(cmd, blocks, orders, None)
    }

    /// [`Self::vet`] WITHOUT its rate token (the caller took one with [`Self::vet_rate`]), and with
    /// `foreign`: the contract value of the symbol a `Submit` names when the addressed engine does not
    /// trade it yet, from the symbol's own facts ([`super::super::symbol_admission::sizing::foreign_contract_value`]).
    /// An engine's published grid lists no row for a symbol it was never told about, so the order would
    /// be sized as `Linear` and an INVERSE foreign symbol (an amount of US dollars) would read as
    /// `qty · price` times too large, refused by a ceiling it is under, and never admitted.
    pub fn vet_notional(
        &mut self,
        cmd: &CommandWire,
        blocks: &[vike_execution::VenueBlock],
        orders: &[vike_execution::OrderView],
        foreign: Option<ContractValue>,
    ) -> Option<HubRefusal> {
        let verdict = self.notional_reason(cmd, blocks, orders, foreign);
        if verdict.is_none() {
            self.note_modify_price(cmd);
        }
        verdict
    }

    /// Whether a notional ceiling is set: only then is a foreign symbol's value worth a lookup here.
    pub(crate) fn has_ceiling(&self) -> bool {
        self.max_notional.is_some()
    }

    /// The NOTIONAL-cap check in isolation — no rate token consumed, `&self`. Shared by the executing
    /// [`Self::vet`] (which consumes a token first) and the read-only [`Self::preview_vet`].
    /// `Some(reason)` ⇒ would refuse; `None` ⇒ passes (no cap set, nothing to size, or within cap).
    ///
    /// ⚠ **THE CONTRACT VALUE IS PART OF THE NOTIONAL, AND IT IS THE CORE'S OWN NUMBER** (decision
    /// 0170). The notional is `ContractValue::order_notional` of the value the addressed engine
    /// published: `|qty| · |price| · |unit|` for a linear contract and `|qty| · |unit|` for an
    /// INVERSE one (deribit's `BTC-PERPETUAL`, whose quantity is already US dollars, so an order of
    /// 10 is worth 10 and the price never enters). This is the SAME function the core's `RiskGate`
    /// and the desktop's order preview call, on the same value, so the door and the gate cannot
    /// disagree about one order. They did: this edge floored the scalar multiplier at 1.0 while the
    /// gate did not, which sized a linear USDC perpetual (lot 0.0001, quantity in BTC) at the gate
    /// 10,000x below the door. That floor is deleted; there is one number. This is the ONLY site
    /// that enforces `policy.order_value_max`: it reaches no `RiskLimits`
    /// (`crates/vike-tradehub-core/src/policy.rs`'s module doc carries why).
    ///
    /// The value is read where the core's own gate reads it — the engine's account grid, as
    /// `vike_execution::VenueBlock::contract_value_of` over the published `blocks` that [`accept_command`]
    /// already carries for the bracket gate. No wire field, no new lookup across the core's thread
    /// boundary, and the grid is immutable after construction, so a published copy cannot be stale
    /// about it. The block is the one whose `route_key` the command addresses (the SAME composer
    /// [`account_refusal`] uses, so `DEFAULT` and an absent account both name the bare-venue book).
    ///
    /// **What it cannot resolve it reads as the default value** (`Linear`, 1.0), the answer
    /// `CoreSnapshot::contract_value_of` gives the desktop and the mount gives an instrument that
    /// reports none: an empty `blocks` (the core has not published yet — [`venue_refusal`]'s UNKNOWN
    /// rule), a venue or account with no block, a label that does not parse (`lower_command` refuses
    /// that one). ⚠ **Not a symbol the engine does not trade that the symbol door REFUSES** (a pair quoted
    /// in another money than the account's with no rate, no converting account, or an unanchored ledger):
    /// the default value would count the pair's quote money (yen for USDJPY) against a ceiling stated in
    /// the account's, so the callers never size it (`foreign_contract_value`'s `Err`): the door's own
    /// refusal is what the operator reads, and what refuses the order.
    ///
    /// **A `Modify` names an order client id and nothing else, so its instrument is read off the
    /// order that id names.** `orders` is the node's published OPEN order for that id
    /// ([`crate::publish::PublisherHandle::orders_named_by`] — the snapshot already carries
    /// every engine's registry with each order's venue, account and symbol), and the value is the
    /// one of the engine that holds it, for that order's symbol: the same two steps the core takes
    /// when it judges the projected order — `Engine::modify_order` reads the resting
    /// request out of the engine's registry, and the risk context it builds reads that request's
    /// symbol in the engine's account grid. The id is matched on OPEN orders only (a terminal order
    /// is one the core ignores a modify of).
    ///
    /// **The order this snapshot does not know is sized at the default value, exactly as a `Modify`
    /// was before this edge could resolve one — declared, not a claim that the value does not
    /// apply.** The snapshot is built by a coalesced publish, so an order client id placed moments ago may not
    /// be in it yet; an id that never existed, one already terminal, a bracket exit still HELD off
    /// the venue (those sit in `held_exits`, not in `orders`) and a surface that passes `&[]` all
    /// land there. The core's own `RiskGate` judges the projected order with the real value whenever
    /// the modify reaches an engine, and it is the enforcing gate regardless; this edge is
    /// defense-in-depth.
    ///
    /// **An INVERSE contract needs no price to be sized**, so a priceless (market) `Submit` on one
    /// is sized here too, by its quantity alone; a priceless order on a linear contract still has
    /// nothing to size at this edge and is the core's to judge. A stop or take-profit `Submit` is not
    /// priceless: it is sized at its trigger price when it names no price of its own. A MARKET `Submit`
    /// that names a price IS priceless (`OrderRequestWire::limit_price`): the venue fills it at the market, so the core
    /// sizes it at the mark like any other (`RiskGate::check_inner`), and this edge does not size it
    /// at the number it names. A `trigger_price` on one still sizes it: the core's gate reads it so, and
    /// a frozen fixture pins that (`fixtures/r5/risk.json`). ⚠ This function sizes what the FRAME
    /// carries; a market order is judged at the price this node holds by [`Self::market_reason`], the
    /// step every surface runs after this one.
    ///
    /// ⚠ **A non-finite size or price is REFUSED, not compared.** `NaN > max` is false, so a NaN
    /// notional used to read as "within the ceiling" — the same "cannot evaluate" reading the
    /// priceless-modify arm below exists to delete. A zero or negative qty is NOT this site's: a
    /// negative one is sized by its magnitude (pinned) and both are refused by the core `RiskGate`'s
    /// `non-positive-size` lane before any venue client sees them. The TCP wire cannot carry a
    /// non-finite number into this function (JSON has none), so this is the guard for a caller
    /// that builds a [`CommandWire`] in process.
    fn notional_reason(
        &self,
        cmd: &CommandWire,
        blocks: &[vike_execution::VenueBlock],
        orders: &[vike_execution::OrderView],
        foreign: Option<ContractValue>,
    ) -> Option<HubRefusal> {
        let max = self.max_notional?;
        // The table a Modify's id is looked up in to find the published row it names (`open_order_named`).
        let sessions = self.order_sessions();
        // NOTIONAL IS A MAGNITUDE — `vike_model::order_notional` is the workspace definition and it
        // takes `.abs()` of every factor. This site used to abs the QTY only, so a NEGATIVE price
        // yielded a negative notional, `n > max` could never trip, and the ceiling was bypassed by a
        // sign alone. (The core `RiskGate` never had this bug: it routes through `order_notional`.)
        //
        // The arms below produce the three FACTORS, `(qty, price, value)`, and the one site
        // after the match prices them — so the finite check and the comparison cannot be
        // skipped by an arm that sizes itself.
        let sized: Option<(f64, f64, ContractValue)> = match cmd {
            // A CLOSE is never sized, at any arm below: a check here must not stop one ([`order_closes`]), and the
            // inverse arm, which needs no price, would refuse the desktop's ClosePosition of a big short.
            CommandWire::Submit(r) if order_closes(r, blocks) => None,
            CommandWire::Submit(r) => {
                // A symbol the engine does not trade yet has no row in its published grid; its own
                // facts' value (`foreign`) stands in, so an inverse foreign symbol is sized like one.
                let value = foreign.unwrap_or_else(|| {
                    book_value(&r.venue, r.account.as_deref(), &r.symbol, blocks)
                });
                // A stop or take-profit names its TRIGGER and no price: it is sized at the trigger,
                // the reference price the core's `RiskGate` gives it (`price.or(trigger_price)`), so
                // the door and the gate judge one number. A limit order (and a stop-limit) is sized
                // at its price as before; only an order with NEITHER (a market order) is unsized, and
                // a price named on a market order is no price (`OrderRequestWire::limit_price`): the
                // venue fills it at the market, so sizing it at the number it names let `qty 10, price
                // 1` through.
                match (r.own_price(), value.kind) {
                    (Some(p), _) => Some((r.qty, p, value)),
                    // an inverse notional does not contain the price: size it by the quantity
                    (None, NotionalKind::Inverse) => Some((r.qty, 0.0, value)),
                    (None, NotionalKind::Linear) => None,
                }
            }
            // The order keeps closing whatever it is re-priced to, while the position covers its new size.
            CommandWire::Modify { order_client_id, new_qty: Some(q), .. }
                if modify_closes(order_client_id, *q, orders, sessions, blocks) =>
            {
                None
            }
            // The value is the one of the order this order client id names, read off the published OPEN
            // order (the doc above); an order the snapshot does not hold is the default, the
            // arithmetic this arm used before it could resolve one. A modify that names a TRIGGER and no
            // price is sized at the trigger, as a stop is (`OrderRequestWire::own_price`).
            CommandWire::Modify {
                order_client_id, new_qty: Some(q), new_price: Some(p), ..
            }
            | CommandWire::Modify {
                order_client_id,
                new_qty: Some(q),
                new_price: None,
                new_trigger_price: Some(p),
            } => {
                // A resting MARKET order is worth what the market says, as the core's `gate_modify`
                // reads it: [`Self::market_reason`], not the number this names.
                open_market_order(order_client_id, orders, sessions)
                    .is_none()
                    .then(|| (*q, *p, order_value(order_client_id, orders, sessions, blocks)))
            }
            // ⚠ A qty-RAISING modify that names NO price is sized at the STANDING order's price
            // (the venue keeps the resting price), read off the published open order. This shape
            // used to fall into `_ => None` — "no price to size, therefore fine" — which let
            // `/modify <order client id> qty=<huge>` walk past the node's one order-size ceiling completely:
            // place a small in-cap order, then modify it up. When the snapshot has no price to give
            // (a market/stop order, an order client id it does not know yet) it is UNCHECKABLE and REFUSED
            // rather than waved through: "I cannot evaluate this ceiling" must never render as
            // "the ceiling passed". The operator's fix then is to name the price. The core
            // `RiskGate` DOES resolve the resting terms and is the enforcing gate regardless —
            // this is the defense-in-depth edge, failing CLOSED.
            CommandWire::Modify {
                order_client_id,
                new_qty: Some(q),
                new_price: None,
                new_trigger_price: None,
            } => {
                //
                // ⚠ The snapshot price can be STALE (a price modify moments ago, the publish
                // coalesced, the venue not yet answered), so the size is checked at the HIGHEST of
                // it, the price of a modify the order view says is still IN FLIGHT whichever surface
                // sent it (`OrderView::pending_price`), and any price an allowed modify of this order client id
                // carried through THIS surface in the last [`RECENT_MODIFY_PRICE_TTL`]. A standing price
                // that is zero, negative or non-finite is "no price": notional 0 would let any size
                // pass, and so is a pending one.
                //
                // A number left on a resting MARKET order is no standing price: the venue fills it at the
                // market, and the core sizes it at the mark.
                let open = open_order_named(orders, sessions, order_client_id)
                    .filter(|o| o.order_type != OrderType::Market);
                if let Some(p) = open.and_then(|o| o.price).filter(|p| p.is_finite() && *p > 0.0) {
                    let pending =
                        open.and_then(|o| o.pending_price).filter(|p| p.is_finite() && *p > 0.0);
                    let p = pending.map_or(p, |r| p.max(r));
                    let p = self.recent_modify_price(order_client_id).map_or(p, |r| p.max(r));
                    Some((*q, p, order_value(order_client_id, orders, sessions, blocks)))
                } else {
                    return Some(RefusalTradehubLimit::ModifyUnpriced { qty: *q, max }.into());
                }
            }
            // ⚠ A PRICE-only modify is sized at the RESTING quantity and the price it names (a trigger when it names
            // no price, as a stop is sized): D3 of 2026-11-24, the door's half of what the client's guardrail measures
            // (`vike_client::addressed`'s `with_resting_terms`). It fell into the no-size list below, so re-pricing a
            // resting buy from 100 to 10,000 raised its notional 100x with nothing before the core to see it. A
            // resting MARKET order is worth what the market says (a price it names is no price), a modify that keeps a
            // close is never sized ([`modify_closes`]), and an order the snapshot does not hold is the core
            // `RiskGate`'s to judge, as a qty modify of one is sized at the default value above.
            CommandWire::Modify {
                order_client_id,
                new_qty: None,
                new_price,
                new_trigger_price,
            } if new_price.or(*new_trigger_price).is_some() => {
                open_order_named(orders, sessions, order_client_id)
                    .filter(|o| o.order_type != OrderType::Market)
                    .filter(|o| !modify_closes(order_client_id, o.qty, orders, sessions, blocks))
                    .and_then(|o| {
                        let price = new_price.or(*new_trigger_price)?;
                        Some((o.qty, price, order_value(order_client_id, orders, sessions, blocks)))
                    })
            }
            // VETTING DECISION (split-plane B4): the notional cap does NOT apply to `UpdateParams`.
            // A params update is not an order — it carries no qty×price to size, and the policy key
            // this ceiling enforces (`order_value_max`) is defined over ONE ORDER's
            // notional. This is not the priceless-modify hole above wearing a new verb: that shape
            // names a CONCRETE projected order this arm merely cannot price, whereas a re-tune
            // names none — every order a re-tuned strategy later emits still passes the core
            // `RiskGate` and the mount's mandatory live risk budget (`ProfileRisk`), which are the
            // enforcing gates for strategy-originated size. The rate token in `vet` DOES apply
            // (consumed for every command — a flood of re-tunes is still a flood).
            CommandWire::UpdateParams { .. } => None,
            // VETTING DECISION (split-plane B5): the mount verbs are not orders either — a mount
            // request carries no qty×price to size, and every order the mounted strategy later
            // emits passes the core `RiskGate` + the mount's live risk budget, the enforcing gates
            // for strategy-originated size (the `UpdateParams` argument verbatim). The unmount is
            // risk-REDUCING (it cancels the mount's resting orders). The rate token in `vet` still
            // applies to both.
            CommandWire::MountStrategy { .. } | CommandWire::UnmountStrategy { .. } => None,
            // VETTING DECISION (operator reconcile verb): a confirm carries no qty x price - it
            // folds what the held divergence proposed, and the book it reaches is the one the
            // divergence names. The rate token in `vet` still applies.
            CommandWire::ReconcileConfirm { .. } => None,
            // VETTING DECISION (operator cancel of a held row): it carries no qty x price and sends a
            // single cancel; the rate token in `vet` still applies.
            CommandWire::ReconcileCancel { .. } => None,
            // VETTING DECISION (operator per-venue resume): it carries no qty x price, and it only
            // releases a halt the link dead-man itself set; the rate token in `vet` still applies.
            CommandWire::ResumeVenue { .. } => None,
            // VETTING DECISION (account-scoped trading state): carries no qty x price, and it is the
            // node-wide `SetTradingState`'s narrower twin (risk-REDUCING or a resume, never sized).
            CommandWire::SetAccountTradingState { .. } => None,
            // VETTING DECISION (the give-back of an admitted symbol, decision 0205): carries no qty x price and
            // opens nothing (it frees a slot and writes nothing at the venue); the rate token in `vet` applies.
            CommandWire::UnadmitSymbol { .. } => None,
            // VETTING DECISION (the un-latch of a mount's budget, decision 0239): carries no qty x price and
            // places nothing (it lets a mount that is flat and quiet trade again, and every order the mount
            // then emits passes the core `RiskGate` and its re-armed budget); the rate token in `vet` applies.
            CommandWire::UnlatchMount { .. } => None,
            // VETTING DECISION (the resume of a mount its not-active policy stopped, decision 0305): no qty x price, it
            // places nothing; every order the mount then sends is judged by its status and the core's gate.
            CommandWire::ResumeMount { .. } => None,
            // VETTING DECISION (split-plane REQ-7): the notional cap does NOT apply to
            // `SetSetting` — a settings write is not an order and carries no qty×price to size,
            // and the one policy key this ceiling enforces (`order_value_max`) is defined
            // over ONE ORDER's notional (the `UpdateParams` argument verbatim). Note the
            // direction that DOES matter is already closed elsewhere: a settings write that
            // RAISES the ceiling itself lands restart-to-apply — this running node's
            // `ControlLimits` keeps its boot-time cap regardless — and passes the loader's bounds
            // first. (It used to face a typed confirm at the acceptance arm as well; that ceremony
            // is deleted for every key, `docs/decisions/0086` point 7.) The rate token in `vet`
            // still applies (a flood of writes is still a flood).
            CommandWire::SetSetting { .. } => None,
            // THE BRACKET: three orders of ONE size, and every priced leg is capped as a `Submit`
            // at that price would be — the entry when it is a limit, the take-profit, and the
            // stop-loss at its trigger (a stop `Submit` is sized at its trigger too). A MARKET entry is unpriced like a market `Submit`, but its exits
            // are not. The refusal NAMES the leg, which the shared sentence below cannot: the
            // breaching legs are filtered BEFORE the largest is picked, so a NaN leg (which
            // `n > max` never selects) cannot hide a finite leg that does breach. ⚠ That also
            // means a NON-FINITE bracket is not refused HERE — the finite check after this match
            // is the Submit/Modify arms', and a bracket's own is `check_bracket` (which names the
            // field), run right after this gate by `accept_command` and the Preview.
            //
            // The value is the bracket's engine's: [`bracket_refusal`] admits a bracket only
            // to the ONE engine it names (the bare venue id when it names no account), which is
            // the block read here, by the same account text a `Submit` is sized by.
            CommandWire::Bracket(b) => {
                let value = book_value(&b.venue, b.account.as_deref(), &b.symbol, blocks);
                let breach = [
                    ("entry", b.entry_price),
                    ("stop-loss", Some(b.stop_loss)),
                    ("take-profit", Some(b.take_profit)),
                ]
                .into_iter()
                .filter_map(|(leg, px)| px.map(|p| (leg, value.order_notional(b.qty, p))))
                .filter(|(_, n)| *n > vike_model::cap_on_step(max, max, 0.0))
                .max_by(|x, y| x.1.total_cmp(&y.1));
                if let Some((leg, notional)) = breach {
                    let note = value_note(value);
                    return Some(
                        RefusalTradehubLimit::BracketLegOverCeiling { notional, leg, max, note }
                            .into(),
                    );
                }
                None
            }
            // THE ORDER LIST, the bracket's rule leg by leg: every leg that names a price of its own is capped as a
            // `Submit` at it would be (a limit at its price, a trigger kind at its trigger), and the refusal names
            // the leg. A MARKET leg is unpriced here; its entry is sized at the held price by `market_reason`. A
            // non-finite value is `order_list_refusal`'s, run after this gate, which names the field. An EXIT list
            // (every leg reduce-only and covered by the position, [`order_list_closes`]) is a close: never sized.
            CommandWire::OrderList(l) if order_list_closes(l, blocks) => None,
            CommandWire::OrderList(l) => {
                let value = book_value(&l.venue, l.account.as_deref(), &l.symbol, blocks);
                let breach = l
                    .legs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, leg)| {
                        let market = leg.order_type.trim().eq_ignore_ascii_case("market");
                        let own = if market { None } else { leg.price }.or(leg.trigger_price);
                        own.map(|p| (i, value.order_notional(leg.qty, p)))
                    })
                    .filter(|(_, n)| *n > vike_model::cap_on_step(max, max, 0.0))
                    .max_by(|x, y| x.1.total_cmp(&y.1));
                if let Some((leg, notional)) = breach {
                    let note = value_note(value);
                    return Some(
                        RefusalTradehubLimit::OrderListLegOverCeiling { notional, leg, max, note }
                            .into(),
                    );
                }
                None
            }
            // THE COMBO, the order list's rule leg by leg: a leg that names its own limit is capped as a `Submit` of
            // `|ratio| × qty` of its instrument at that limit would be, valued as that instrument on the combo's
            // engine, and the refusal names the leg. A combo priced by its NET, or at market, names no price per leg
            // (its signed net is never a size, `vike_model::OrderCombo::net_limit`'s doc), so its legs are sized at the
            // prices this node holds by `market_reason`. A non-finite value is `combo_refusal`'s, run after this gate.
            CommandWire::Combo(c) => {
                let breach = c
                    .legs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, leg)| {
                        let value = book_value(&c.venue, c.account.as_deref(), &leg.symbol, blocks);
                        let qty = leg.qty(c.qty);
                        leg.limit.map(|p| (i, value, value.order_notional(qty, p)))
                    })
                    .filter(|(_, _, n)| *n > vike_model::cap_on_step(max, max, 0.0))
                    .max_by(|x, y| x.2.total_cmp(&y.2));
                if let Some((leg, value, notional)) = breach {
                    let note = value_note(value);
                    return Some(
                        RefusalTradehubLimit::ComboLegOverCeiling { notional, leg, max, note }
                            .into(),
                    );
                }
                None
            }
            // NO WILDCARD. A `_ => None` here is how a new order verb would reach this node
            // UNCAPPED without anyone deciding so — it is exactly how a bracket sat unsized while
            // its arm refused it — so a new variant must be classified on this list. These carry
            // nothing to size, and the core `RiskGate` stays the floor.
            // A modify that names nothing to change: no size (the clients refuse one at parse).
            CommandWire::Cancel(_)
            | CommandWire::Modify { new_qty: None, .. }
            | CommandWire::MassCancel { .. }
            | CommandWire::Flatten { .. }
            | CommandWire::MarketExit { .. }
            | CommandWire::SetTradingState(_) => None,
        };
        let (qty, price, value) = sized?;
        self.ceiling_reason(qty, price, value)
    }

    /// The ONE comparison with the ceiling: `(qty, price, value)` are the three factors of one order.
    fn ceiling_reason(&self, qty: f64, price: f64, value: ContractValue) -> Option<HubRefusal> {
        let max = self.max_notional?;
        // ⚠ BEFORE the comparison, because a comparison cannot answer this: `NaN > max` is
        // false. An INFINITE factor would mostly be refused by the cap anyway (`inf > max`),
        // except `inf · 0` is NaN — so the check is on the FACTORS, not the product. The value's
        // unit is a factor too: there is no floor under it any more (one number with the core's
        // gate), so a published unit that is not a finite POSITIVE number is refused as well,
        // never compared: `0` would size every order at nothing and pass any size, a negative one
        // is a sign error. (The mount folds such a value to 1.0 before it is published; this is
        // the door's own fail-closed answer for a roster that was built some other way.)
        if !(qty.is_finite()
            && price.is_finite()
            && value.per_unit.is_finite()
            && value.per_unit > 0.0)
        {
            return Some(RefusalTradehubLimit::NotionalNotFinite { qty, price, max }.into());
        }
        let notional = value.order_notional(qty, price);
        // past the ceiling by the float dust of its own product is AT the ceiling (decision 0346); a policy ceiling
        // states no lot. The client's two checks read the same call.
        if notional > vike_model::cap_on_step(max, max, 0.0) {
            // Names the SETTING, not a variable: the ceiling is `policy.order_value_max`
            // on the node (settings unification, Phase 5) and telling the caller
            // to export something would send them looking for a knob that no longer exists.
            // The value clause is EMPTY at the default value (`Linear`, 1.0), so every sentence
            // that existed before the node counted a value reads byte-identically.
            let note = value_note(value);
            return Some(RefusalTradehubLimit::OverCeiling { notional, max, note }.into());
        }
        None
    }

    /// **A MARKET order against the ceiling, at the price this node holds for its symbol.**
    /// `policy.order_value_max` reaches no `RiskLimits`, so an order this edge does not size meets
    /// that row nowhere, and a market order's frame carries nothing to size it with. So it is read here:
    /// an opening market `Submit`, a bracket with a MARKET entry and a qty-raising `Modify` of a resting
    /// market order, sized at the price [`SymbolAdmitter::price`] holds (a READ that starts nothing; `waited`
    /// is the price the door just held the order for), through [`priced_for_sizing`], as a live lane twin's
    /// always was. A close is never sized ([`order_closes`]): it must not be held up.
    ///
    /// **No price here invents none.** A committing surface with a source has held the order for its first price
    /// by now, or refused it (`crates/vike-tradehub/src/server/symbol_admission/price_wait.rs`'s `own_first_price`). With nothing
    /// to read (a Preview, a surface with no source, the symbol of a strategy mount whose feed the tap does not see)
    /// only a number the order itself names can bind it, so a market order that states a price is judged no more
    /// loosely than when this edge sized it at that number.
    pub(crate) fn market_reason(
        &self,
        cmd: &CommandWire,
        blocks: &[vike_execution::VenueBlock],
        orders: &[vike_execution::OrderView],
        foreign: Option<ContractValue>,
        facts: Option<&dyn SymbolAdmitter>,
        waited: Option<f64>,
    ) -> Option<HubRefusal> {
        self.max_notional?;
        let held = |route_key: Option<AccountRef>, symbol: &str| {
            waited
                .or_else(|| facts?.price(route_key?, symbol, false).ok().flatten())
                .filter(|p| p.is_finite() && *p > 0.0)
        };
        if let CommandWire::Modify {
            order_client_id,
            new_qty: Some(q),
            new_price: Some(named),
            ..
        } = cmd
        {
            let sessions = self.order_sessions();
            let order = open_market_order(order_client_id, orders, sessions)?;
            if modify_closes(order_client_id, *q, orders, sessions, blocks) {
                return None;
            }
            let px = held(order_account(order), &order.symbol).unwrap_or(*named);
            return self.ceiling_reason(
                *q,
                px,
                order_value(order_client_id, orders, sessions, blocks),
            );
        }
        // A COMBO priced by its net, or at market, names no price per leg: each leg is sized as a `Submit` of
        // `|ratio| × qty` at the price this node holds for its instrument, the order list's market legs' rule, the
        // first leg over the ceiling named. A leg with no price held is not sized here (no price here invents none;
        // the core's `RiskGate::check_combo` crosses every leg). One priced by its legs was sized by `notional_reason`.
        if let CommandWire::Combo(c) = cmd {
            if c.legs.iter().any(|leg| leg.limit.is_some()) {
                return None;
            }
            let label = match c.account.as_deref() {
                None => vike_model::accounts::account_keys::AccountLabel::Default,
                Some(text) => vike_model::accounts::account_keys::parse_wire_account(text).ok()?,
            };
            // A venue no build knows prices nothing here.
            let key = account_of(&c.venue, label)?;
            // The source's price per leg, never `waited`: that is the price of the one symbol a plan held for.
            return c.legs.iter().enumerate().find_map(|(i, leg)| {
                let px = facts?
                    .price(key, &leg.symbol, false)
                    .ok()
                    .flatten()
                    .filter(|p| p.is_finite() && *p > 0.0)?;
                let value = book_value(&c.venue, c.account.as_deref(), &leg.symbol, blocks);
                self.ceiling_reason(leg.qty(c.qty), px, value).map(|why| {
                    HubRefusal::from(RefusalTradehubLimit::ComboLegAtHeldPrice {
                        leg: i,
                        why: why.text,
                    })
                })
            });
        }
        let (key, _, symbol) = market_order_to_size(cmd, blocks)?;
        let named = match cmd {
            CommandWire::Submit(req) => req.price,
            _ => None,
        };
        let px = held(key, symbol).or(named)?;
        self.notional_reason(&priced_for_sizing(cmd, px)?, blocks, orders, foreign)
    }

    /// The DRY-RUN verdict for the Preview verb: the same edge policy [`Self::vet`] enforces, but
    /// WITHOUT consuming a rate token — a preview is read-only and must not drain the command budget,
    /// nor be rate-limited into uselessness. Of THIS limiter's two policies only the deterministic
    /// notional cap is evaluated; the transient rate limiter is deliberately not assessed.
    /// `Some(reason)` ⇒ would refuse; `None` ⇒ would pass. ⚠ It is the first of a preview's steps, not
    /// the whole preview (`crates/vike-tradehub/src/server/preview.rs`'s `preview_verdict`).
    ///
    /// `blocks` and `orders` are [`Self::vet`]'s, and a preview must hand them the SAME roster and
    /// the SAME named order the real command would meet — a preview that sized at 1.0 where the
    /// send sizes with the instrument's multiplier would report as accepted a command that is then
    /// refused.
    pub fn preview_vet(
        &self,
        cmd: &CommandWire,
        blocks: &[vike_execution::VenueBlock],
        orders: &[vike_execution::OrderView],
    ) -> Option<HubRefusal> {
        self.notional_reason(cmd, blocks, orders, None)
    }

    /// [`Self::preview_vet`] with the foreign symbol's value ([`Self::vet_notional`]'s `foreign`), so
    /// a preview sizes an inverse foreign symbol as the send will.
    pub fn preview_vet_foreign(
        &self,
        cmd: &CommandWire,
        blocks: &[vike_execution::VenueBlock],
        orders: &[vike_execution::OrderView],
        foreign: Option<ContractValue>,
    ) -> Option<HubRefusal> {
        self.notional_reason(cmd, blocks, orders, foreign)
    }
}

/// What one unit of quantity is worth on the engine a command addresses, for the instrument it
/// names — read off the published `blocks`, and **the default value (`Linear`, 1.0) when it cannot
/// be resolved** (`notional_reason`'s doc has the argument and the list of what "cannot" covers).
///
/// `account` is the WIRE spelling: absent and `DEFAULT` both name the bare-venue book and a label
/// names `venue#LABEL`, read as the key [`account_refusal`] and the core's own routing read (the venue and the
/// label, `account_of`) — never by suffixing text here. The symbol is the ORDER's, looked up in
/// that engine's grid exactly as the core `RiskGate` does (`Account::contract_value_of` on the
/// request's symbol), so a symbol the grid does not list falls to the engine's default, `Linear`
/// 1.0 for every engine `vike_tradehub_core::make_engine` builds.
fn book_value(
    venue: &str,
    account: Option<&str>,
    symbol: &str,
    blocks: &[vike_execution::VenueBlock],
) -> ContractValue {
    use vike_model::accounts::account_keys::{AccountLabel, parse_wire_account};
    // A label that does not parse is `lower_command`'s refusal, not a reason to guess a book here.
    let label = match account.map(parse_wire_account).transpose() {
        Ok(label) => label.unwrap_or(AccountLabel::Default),
        Err(_) => return ContractValue::default(),
    };
    label_value(venue, &label, symbol, blocks)
}

/// The OPEN order `order_client_id` names, when it is a MARKET order: its price is no price
/// ([`ControlLimits::market_reason`]).
fn open_market_order<'a>(
    order_client_id: &str,
    orders: &'a [vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
) -> Option<&'a vike_execution::OrderView> {
    open_order_named(orders, sessions, order_client_id)
        .filter(|o| o.order_type == OrderType::Market)
}

/// The value of the instrument the OPEN order `order_client_id` rests on — the engine that holds it (its venue
/// and account, as the published order says them) and its symbol, resolved by [`label_value`]
/// exactly as [`book_value`] resolves a `Submit`'s — and **the default value when the published
/// `orders` hold no open order of that id** (`notional_reason`'s doc has the list of what that
/// covers, and why it is the arithmetic a `Modify` always had).
///
/// Open means NOT terminal, the question `vike_execution::CoreSnapshot::open_order` asks of the same
/// rows: a terminal order is one the core ignores a modify of, so it lends this edge nothing.
fn order_value(
    order_client_id: &str,
    orders: &[vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
    blocks: &[vike_execution::VenueBlock],
) -> ContractValue {
    let Some(order) = open_order_named(orders, sessions, order_client_id) else {
        return ContractValue::default();
    };
    let key = order_account(order);
    blocks
        .iter()
        .find(|b| Some(b.route_key) == key)
        .map_or_else(ContractValue::default, |b| b.contract_value_of(&order.symbol))
}

/// The value of `symbol` on the engine whose routing key is `venue`'s `label` account, read off
/// the published `blocks` — the ONE lookup behind [`book_value`] (a frame names the book) and
/// [`order_value`] (a resting order names it), so the two cannot answer differently about which
/// block is which. **The default value when no published block carries that key.** There is no
/// floor under it: the door and the core's `RiskGate` call one function on one value (decision 0170).
fn label_value(
    venue: &str,
    label: &vike_model::accounts::account_keys::AccountLabel,
    symbol: &str,
    blocks: &[vike_execution::VenueBlock],
) -> ContractValue {
    let Some(key) = account_of(venue, *label) else { return ContractValue::default() };
    blocks
        .iter()
        .find(|b| b.route_key == key)
        .map_or_else(ContractValue::default, |b| b.contract_value_of(symbol))
}

/// The clause that tells an operator why a refused notional is not `qty × price` — EMPTY at the
/// default value (`Linear`, 1.0), so every refusal sentence that existed before this edge counted a
/// value reads byte-identically (tests and runbooks key off those words).
fn value_note(value: ContractValue) -> String {
    match value.kind {
        NotionalKind::Linear if value.per_unit == 1.0 => String::new(),
        NotionalKind::Linear => format!(
            " (the notional counts this instrument's contract multiplier {})",
            value.per_unit
        ),
        NotionalKind::Inverse => format!(
            " (an inverse contract: the notional is the quantity times {}, the price does not enter)",
            value.per_unit
        ),
    }
}
