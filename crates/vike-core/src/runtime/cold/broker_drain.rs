//! COLD: the broker drain past its fast path: the general drain (`drain_buffered_general`) and a submission's late
//! judges (`drain_submission_late`), every refusal (`deny_intent`, `deny_legs_as`, `submission_terms_refusal`), the
//! leverage cap (`leverage_refusal_on`, `leverage_resting`), the account rules of `[risk]` (`account_rules_share`,
//! `open_risk_held`, the drawdown peaks), the journaled and told lowerings (`apply_strategy_intent`,
//! `lower_told_submit`) and the lookups of a mount by its order, fill or strategy (`mount_for_order`,
//! `mount_of_fill`, `mount_by_strategy_code`). The role's contract and its shared types:
//! `crates/vike-core/src/runtime/strategy_drive/broker_drain.rs`; the backtest path:
//! `crates/vike-core/src/runtime/hot/broker_drain.rs`.

use crate::runtime::cold::broker_slot::share_row;
use crate::runtime::denial_streaks::DenialStage;
use crate::runtime::hot::broker_drain::{
    intent_names_an_account, judged_whole, quiet_past_submissions,
};
use crate::runtime::refusals::{DrainRefusal, RefusalCoreDrain};
#[cfg(test)]
use crate::runtime::strategy_drive::broker_drain::DRAINED_PLAIN;
use crate::runtime::strategy_drive::broker_drain::{
    DrainAt, OpeningHold, lower_drained_submission,
};
use vike_risk::{MountLeverageLeg, OrderShape, RefusalExecutionRisk};
// The verb tables the drain reads per buffered verb, as constants (decision 0311): the trading status of each and
// whether it opens whatever its legs do.
use vike_model::{OrderIntentKind, OrderIntentStatus, OrderStrategyId};

use super::*;

/// One leg of `side` · `qty` at its own `price` (`None`: a market order): a single order as the leverage
/// judge reads it.
///
/// How often: once per submission or arm a capped mount's late judges or general drain put to the leverage cap
/// (`MountBudget::max_leverage`); never for a mount whose budget states no cap.
fn one_leg(side: i32, qty: f64, price: Option<f64>) -> [MountLeverageLeg; 1] {
    [MountLeverageLeg { side, quantity: qty, price, ..Default::default() }]
}

/// The order `r` with `left` of it to fill as the leverage cap counts it: its request's terms through the one
/// valuation (`vike_risk::mount_leverage_resting_leg`), links empty.
///
/// How often: once per resting order the leverage cap's gather or a modify's unit counts; never for a mount whose
/// budget states no cap.
fn resting_leg(r: &OrderRequest, left: f64) -> MountLeverageLeg {
    let discretion = r.attributes.and_then(|a| a.discretionary_amount);
    vike_risk::mount_leverage_resting_leg(r.side, left, (r.price, r.trigger_price), discretion)
}

/// One RESTING order of a mount as its LEVERAGE cap reads it ([`CoreThread::mount_resting_orders`]): its number (where
/// the core numbered it) and key, the engine it rests on, its request, what of it is still to fill, whether the core
/// holds it (a held OTO child, an order held for its release, an emulated parent's unsent remainder) rather than a
/// venue's book, and whether its cancel is already out (`PendingCancel`).
#[derive(Clone, Copy)]
struct MountResting<'a> {
    id: Option<OrderCoreId>,
    key: OrderIdKey,
    engine: usize,
    request: &'a OrderRequest,
    left: f64,
    core_held: bool,
    ending: bool,
}

/// The `Denied` legs a refused submission is heard under (`CoreThread::deny_legs_as`'s `ids`): its id's, for an order
/// a placing verb made (decision 0313: every refusal of one is heard), and none for an inherent verb's, which minted no
/// id and is heard by the ring alone, as the simulator hears none of an inherent verb's order. Cold: a refusal's.
///
/// How often: once per submission the drain refuses.
#[cold]
pub(in crate::runtime) fn place_heard(id: Option<OrderStrategyId>) -> Vec<OrderStrategyId> {
    id.into_iter().collect()
}

/// Which orders an account rule cut ([`CoreThread::tell_orders_resized`]): the strategy hears each under its id.
#[derive(Clone, Copy)]
enum ResizedOrders {
    /// The orders the drain's lowering just minted, leg by leg (`CoreHot::last_lowered`).
    Lowered,
    /// One order the core already holds (a modify's).
    Held(OrderCoreId),
    /// No order: an arm mints none, so its note and its count alone.
    None,
}

/// One OPENING piece of a verb the account rules judge ([`CoreThread::account_rules_share`]): the symbol it trades (as
/// sent), its side and opening quantity, its own price (`None`: a market order, judged at the mark), the level of the
/// stop it carries itself (a bracket's stop loss, a list's stop child), and the linked set it is an alternative in (an
/// OCO pair of entries, numbered from 1; `0` none).
#[derive(Clone, Copy)]
struct AccountRulePiece {
    symbol: vike_marketdata::Symbol,
    side: i32,
    quantity: f64,
    price: Option<f64>,
    stop: Option<f64>,
    set: usize,
}

/// Why a strategy's order list is refused WHOLE at the drain, or `None`: the first leg whose lifetime
/// or terms the submit lane's two rules refuse (`vike_model::lifetime_refusal`, judged at `now`, then
/// `vike_model::order_terms_refusal`), named by its index; else links `vike_model::build_order_list`
/// cannot resolve, by its refusal (`vike_model::order_list_build_refusal`: its checks, nothing built). A leg carries no expiry, release or offset, so a `gtd` leg is refused
/// here; a trailing leg is judged with its trail (`vike_model::OrderListLeg::trail`, its activation the
/// trigger).
///
/// A list whose legs NAME their own order client ids is refused first, before anything is minted: the core mints every
/// strategy order's id so the strategy's code travels on it, and an id the strategy chose would carry none, so a late
/// fill on it could not name its strategy (an operator's list keeps its retry-safe named ids; it never reaches here).
///
/// How often: once per order list a strategy buffered (the general drain's list lane).
fn order_list_refusal(
    spec: &vike_model::OrderList,
    now: i64,
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
) -> Option<RefusalCoreDrain> {
    if spec.legs.iter().any(|l| l.order_client_id.is_some()) {
        return Some(RefusalCoreDrain::ListNamesLegIds);
    }
    let leg = spec.legs.iter().enumerate().find_map(|(leg, l)| {
        vike_model::lifetime_refusal(&l.order_type, l.time_in_force, None, None, now)
            .or_else(|| {
                vike_model::order_terms_refusal(
                    &l.order_type,
                    l.price,
                    l.trigger_price,
                    l.trail,
                    None,
                    None,
                    None,
                )
            })
            .map(|refusal| RefusalCoreDrain::ListLeg { leg, refusal })
    });
    // the order client ids are the runtime's to mint; placeholders suffice to judge the links
    leg.or_else(|| {
        let ids = vec![OrderIdKey::EMPTY; spec.legs.len()];
        let refusal = vike_model::order_list_build_refusal(spec, &ids, sessions).err()?;
        Some(RefusalCoreDrain::ListBroken { refusal })
    })
}

/// Why a strategy's release cannot be held, or `None`: its price condition NAMES a venue (decision
/// 0267's 2.13). The simulator names an instrument by its symbol alone, so a backtest could not read it;
/// a strategy reads another venue through its own reference leg.
///
/// How often: once per buffered order that is not plain, inside [`submission_terms_refusal`]'s rules.
fn strategy_release_venue_refusal(
    release: Option<vike_model::OrderRelease>,
) -> Option<RefusalCoreDrain> {
    let c = release?.price?;
    let venue = c.venue?;
    Some(RefusalCoreDrain::ReleaseNamesVenue { venue, symbol: c.symbol })
}

/// Why a strategy's buffered submission is refused for its lifetime or its terms, or `None`: the rules
/// `CoreThread::drain_submission` applies to an order that is not plain, in their order
/// (`vike_model::lifetime_refusal` judged at `now`, [`strategy_release_venue_refusal`],
/// `vike_model::order_terms_refusal`, `vike_model::display_refusal`, `vike_model::attributes_refusal`,
/// `vike_model::stop_adjust_refusal`).
///
/// How often: once per buffered order that is not plain (`BufferedSubmit::plain`: a trigger, trailing or pegged
/// kind, a lifetime but `gtc`, an expiry, a release, a visible size, an attribute, an adjustment, a limit at a price
/// that is no number, a market-to-limit kind); never for a plain order in a release build (a debug build's assertion
/// asks it of each plain one too), so never on the per-message fold.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn submission_terms_refusal(
    s: &BufferedSubmit,
    t: &BufferedSubmitTerms,
    now: i64,
) -> Option<DrainRefusal> {
    vike_model::lifetime_refusal(&s.order_type, s.time_in_force, t.gtd_expiry, t.release, now)
        .map(|why| DrainRefusal::terms(&why))
        .or_else(|| {
            let why = strategy_release_venue_refusal(t.release)?;
            Some(DrainRefusal::of(vike_model::RefusalOrderDenial::BrokenTerms, &why))
        })
        .or_else(|| {
            vike_model::order_terms_refusal(
                &s.order_type,
                s.price,
                s.trigger,
                t.trail,
                t.limit_offset,
                t.peg.as_ref(),
                t.trail_percent,
            )
            .or_else(|| vike_model::display_refusal(&s.order_type, s.qty, t.display_quantity))
            .or_else(|| {
                vike_model::attributes_refusal(
                    &s.order_type,
                    s.time_in_force,
                    t.attributes.as_ref(),
                )
            })
            .or_else(|| {
                vike_model::stop_adjust_refusal(&s.order_type, s.side, s.trigger, t.adjust.as_ref())
            })
            .map(|why| DrainRefusal::terms(&why))
        })
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Make ONE refused intent OBSERVABLE — the denial [`Self::resolve_intent_key`]'s `None`
    /// stands for, emitted through the EXISTING `RiskGate`-veto mechanism rather than a second one
    /// of its own.
    ///
    /// An opted-in mount that names a symbol it never declared gets no order, and a silent refusal (no callback,
    /// no bus event, no line on the operator's recent-events ring) is a silent drop. So this mirrors
    /// `Engine::gate_and_register`'s veto path VERBATIM, both halves:
    ///
    /// 1. an [`vike_execution::execution_engine::OrderEventOut`] carrying
    ///    `OrderEventKind::Denied { error, denial }`, pushed onto the routing engine's buffer whatever that engine
    ///    collects (a drain refusal is always a mount's), delivered by [`Self::dispatch_order_events`];
    /// 2. an [`vike_model::events::Event::OrderDenied`] published to that engine, which the bus's
    ///    delivery log turns into a recent-events line at `drain_delivered` — the same way an
    ///    operator sees a `RiskGate` veto. Like a vetoed order, the refusal was never registered,
    ///    so the fold counts it into `events_dropped_order_unknown` exactly as a denied order is.
    ///
    /// The id comes from [`Self::mint_refusal_id`], NOT the order client id generator — see that method.
    /// [`Self::set_mount_of_refusal`] files it under the refusing mount purely so `dispatch_order_events` routes
    /// the denial back to the mount that asked, precisely, rather than falling back to the first
    /// mount on a `(venue, symbol)` pair (the requested symbol matches no mount by construction —
    /// it is the undeclared one). No fill can ever carry a refusal id: nothing was submitted.
    ///
    /// `ids` are the `Denied` legs the mount hears, each under the id its placing verb returned (none for a verb that
    /// minted none: [`place_heard`]), so a strategy that keeps its orders by id (the order language) hears which order
    /// ended.
    ///
    /// How often: once per buffered verb that names a symbol its mount does not trade.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn deny_undeclared_symbol(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        (requested, ids): (Option<vike_marketdata::Symbol>, Vec<OrderStrategyId>),
        mount_symbol: &str,
        now: i64,
    ) {
        // the refusal names the symbol as the strategy wrote it: its key
        let requested = requested.unwrap_or_default();
        let why = if self.rare & RARE_MOUNT_MULTI != 0
            && !self.hot.mount_symbols[mount_index].is_empty()
        {
            let declared = self.hot.mount_symbols[mount_index]
                .iter()
                .map(|l| l.name.as_str())
                .collect::<Vec<_>>()
                .join(",");
            // the mount's own symbol, not the drain's: on a leg's dispatch the drain is the leg
            let own =
                self.hot.mounts[mount_index].as_ref().map_or(mount_symbol, |m| m.symbol.as_str());
            let (mount, own) = (mount_index, own.to_string());
            RefusalCoreDrain::UndeclaredSymbol { requested, mount, venue, own, declared }
        } else {
            RefusalCoreDrain::OtherSymbol { own: mount_symbol.to_string(), requested }
        };
        // Its WARN is the drain's lane's (`deny_legs_as`, through the mount's denial log), and the ring
        // line carries the richer text (requested + mount + full declared set).
        let refusal = DrainRefusal::of(vike_model::RefusalOrderDenial::UndeclaredSymbol, &why);
        self.deny_legs_as(mount_index, venue, requested, ids, refusal, now);
    }

    /// Refuse ONE buffered intent in words, before anything is minted or journaled: the lane
    /// [`Self::deny_undeclared_symbol`] documents (a `Denied` the refusing mount hears under a
    /// [`Self::mint_refusal_id`] id, and an `OrderDenied` on the operator's ring), shared by every drain
    /// refusal that has a reason to say. `id` is the id the refused verb's order took (decision 0313), carried ahead of
    /// delivery on the event (the refusal id names no order of the strategy's), so a strategy keeping its orders by id
    /// hears which order never happened. `refusal` is WHICH refusal it is, its words and its error, from one typed value:
    /// its denial's catalog id rides the `OrderDenied` and the strategy hears it typed (`OrderEventKind::Denied`'s
    /// `denial`, decision 0305), so none is heard as text alone.
    ///
    /// How often: once per verb past the submissions the general drain refuses in words (a bracket, a list, a combo, an
    /// arm), and per rebalance refusal.
    #[cold]
    pub(crate) fn deny_intent(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        id: Option<OrderStrategyId>,
        refusal: DrainRefusal,
        now: i64,
    ) {
        let ids = id.into_iter().collect();
        self.deny_legs_as(mount_index, venue, symbol, ids, refusal, now);
    }

    /// [`Self::deny_intent`] for ONE refusal of a verb with several orders (an order list refused whole by the
    /// trading status, decision 0305): one refusal id and one `OrderDenied` on the bus carrying its denial and its error
    /// (decision 0319), and one `Denied` per entry of `ids` (none for a verb that minted no id: an
    /// inherent verb's order is heard by no
    /// order event, as on the simulator), each with the rebalance a child of one is placed by beside it
    /// ([`CoreCold::placing_rebalance`]). Every drain refusal is said here, through the mount's denial log
    /// (`denial_streaks.rs`'s `log_strategy_denial`, the drain's stage): in full once per key and window, then counted
    /// into one summary line.
    ///
    /// How often: once per verb of a strategy the drain refuses (every refusal but the strategy's own).
    #[cold]
    pub(crate) fn deny_legs_as(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        ids: Vec<OrderStrategyId>,
        refusal: DrainRefusal,
        now: i64,
    ) {
        let (denial, reason, error) = refusal.into_parts();
        let refusal = (denial, reason.as_str(), error.as_ref());
        self.deny_legs_as_parts(mount_index, venue, symbol, ids, refusal, now);
    }

    /// [`Self::deny_legs_as`]'s body, the refusal's parts LENT: its denial, its words (empty beside an error) and its
    /// error, read where it lies. The error is copied only into the one `vike_errors::NestedError::new`, which takes
    /// its code by value. A strategy's refusal of its own order (`vike_model::OrderBroker::deny`) comes here straight
    /// from the buffered order's terms it waits in (`BufferedSubmitTerms::refused`), so it is written once, by the verb.
    ///
    /// What the strategy hears and the fact share ONE handle of the refusal's error, interned once: a second intern of
    /// the same code answers the same handle, for one more lock and lookup of the process's error table.
    ///
    /// How often: once per verb of a strategy the drain refuses, in a backtest and live; never for an order that is
    /// not refused.
    #[cold]
    pub(in crate::runtime) fn deny_legs_as_parts(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        ids: Vec<OrderStrategyId>,
        (denial, reason, error): (
            vike_model::RefusalOrderDenial,
            &str,
            Option<&vike_errors::ErrorCode>,
        ),
        now: i64,
    ) {
        // what the strategy hears: the refusal's error, else its denial's own (SPEC_NO_TEXT §2.1)
        let heard = vike_errors::NestedError::new(match error {
            Some(error) => *error,
            None => denial.error_code(),
        });
        let (refused_order_client_id, refused_key) = self.mint_refusal_id();
        // the log names the lane where no words travel beside an error
        let words: &dyn std::fmt::Display = if reason.is_empty() { &denial } else { &reason };
        self.log_strategy_denial(
            (mount_index, false, DenialStage::Drain),
            Some(denial),
            (&refused_order_client_id, error, words),
            now,
        );
        // The book of the LEG the refused verb names (`leg_engine`: a leg named by its account, that account's;
        // else the mount's route), the engine the intent itself would have taken had it not been refused.
        let engine_index = self.leg_engine(mount_index, symbol, venue);
        // numbered with no question by name: its events are routed, and its `OrderDenied` folds, by the number
        let refused =
            self.set_mount_of_refusal((&refused_order_client_id, refused_key), mount_index);
        let denied = vike_model::events::OrderDenied {
            order_client_id: refused_key,
            timestamp: now,
            denial: Some(denial),
            // `heard` is this error's handle whenever the refusal carries one
            error: error.map(|_| heard),
        };
        self.note_denied(engine_index, &denied, Some((venue, symbol)));
        // Pushed whatever the engine collects: a drain refusal is always a mount's, so its mount hears it even on a
        // book no mount trades by its own symbol (a runtime mount's leg on another account of a foreign venue).
        let rebalance = *self.cold.placing_rebalance;
        let engine = self.engine_mut(engine_index);
        for id in ids {
            engine.order_events.push(vike_execution::execution_engine::OrderEventOut {
                order_core_id: Some(refused),
                key: vike_model::InstrumentKey { venue, symbol },
                order_client_id: denied.order_client_id,
                event: vike_model::OrderEvent {
                    // The ids are stamped at DELIVERY (`deliver_order_event`) from the order's facts, which a
                    // refusal id has none of, and an id already on the event is kept.
                    order_strategy_id: Some(id),
                    rebalance_strategy_id: rebalance,
                    kind: vike_model::OrderEventKind::Denied { error: heard, denial },
                },
            });
        }
        self.publish_to_numbered(
            engine_index,
            &mut Some(Event::OrderDenied(denied)),
            Some(refused),
        );
        self.hot.dirty = true;
    }

    /// **A modify whose id names no order the core holds** ([`Self::modify_names_no_order`]: the id names no order of
    /// the mount (never placed, refused, ended), or its order is in no registry, held by nothing of the core's and owed
    /// by no restore): the mount hears `ModifyDenied` under the id with [`vike_model::RefusalOrderDenial::NoSuchOrder`]
    /// (decision 0305 verdict 7), so no modify vanishes (decision 0303; bybit#DEMO 2026-11-25, a maker
    /// re-pricing a bid that had filled while the node was down). The simulator answers its unknown id alike
    /// (`vike_simulator`'s `OrderBrokerSimulator::modify`). Routed by a refusal id the mount owns; a non-terminal
    /// event never queues that entry for the prune, so it is queued here. Nothing is journaled: the modify reaches
    /// nothing a replay rebuilds. Cold: a refusal.
    ///
    /// How often: once per strategy modify whose id names no order the core holds.
    #[cold]
    fn deny_modify_of_no_order(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: &str,
        order: OrderStrategyId,
        now: i64,
    ) {
        let denial = vike_model::RefusalOrderDenial::NoSuchOrder;
        self.deny_modify_by_id(mount_index, venue, symbol, order, denial, now);
    }

    /// The mount hears `ModifyDenied` under the id `order` in `denial`'s words, routed by a refusal id it owns (a
    /// modify that reached no order: [`Self::deny_modify_of_no_order`]; a rebalance's or its child's,
    /// `crates/vike-core/src/runtime/cold/rebalance.rs`'s module doc). Nothing is journaled and nothing reaches an engine.
    /// Cold: a refusal.
    ///
    /// How often: once per strategy modify refused under its id (no such order, a rebalance's).
    #[cold]
    pub(crate) fn deny_modify_by_id(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: &str,
        order: OrderStrategyId,
        denial: vike_model::RefusalOrderDenial,
        now: i64,
    ) {
        let error = vike_errors::NestedError::new(denial.error_code());
        let (refusal_id, refusal_key) = self.mint_refusal_id();
        self.log_strategy_denial(
            (mount_index, true, DenialStage::Drain),
            Some(denial),
            (&refusal_id, Some(&error.written()), &denial),
            now,
        );
        let engine_index = self.route_of_venue(EngineRoute::Mount(mount_index), venue).unwrap_or(0);
        let refused = self.set_mount_of_refusal((&refusal_id, refusal_key), mount_index);
        self.hot.order_client_id_terminal.push_back_undelivered((refused, self.hot.engine.now_ms));
        let refusal_id = refusal_key;
        self.engine_mut(engine_index).order_events.push(
            vike_execution::execution_engine::OrderEventOut {
                order_core_id: Some(refused),
                key: vike_model::InstrumentKey::new(venue, symbol),
                order_client_id: refusal_id,
                event: vike_model::OrderEvent {
                    order_strategy_id: Some(order),
                    rebalance_strategy_id: None,
                    kind: vike_model::OrderEventKind::ModifyDenied { error, denial },
                },
            },
        );
        self.hot.dirty = true;
    }

    /// Whether the order keyed `key` still works: its engine's registry holds it live and not
    /// `PendingCancel`, or it is an emulated parent still worked (`emulated.rs`: in no registry).
    ///
    /// How often: once per order a rebalance step asks about.
    pub(crate) fn order_works(&self, key: OrderIdKey) -> bool {
        let engine_index = self.engine_of_order_key(key).unwrap_or(0);
        let live = self.engine(engine_index).registry.get(&key).is_some_and(|mo| {
            mo.status.is_live() && mo.status != vike_model::OrderStatus::PendingCancel
        });
        live || self.emulated_parent_of_key(key).is_some()
    }

    /// The key of the row of mount `mount_index` an order on `at` (its venue and symbol as sent, on engine
    /// `engine_index`) books into, `dispatch_applied_fills`' choice: `None` the mount's own row. Typed: the row's
    /// route by the venue's value, its account by `mount_row_account_key`, the own row by handles; no text read.
    ///
    /// How often: once per row of a verb the leverage cap judges, per resting order its gather places, per
    /// [`Self::mount_row_held`] and per row of a declared slot's view rows resolved (`view_rows_now`, the row its legs'
    /// reads name); never for a mount whose budget states no cap, runs no rebalance and declared no leg.
    pub(in crate::runtime) fn leverage_row_key(
        &self,
        mount_index: usize,
        engine_index: usize,
        at: vike_model::InstrumentKey,
    ) -> LeverageRowKey {
        let row_engine =
            self.route_of_venue(EngineRoute::Mount(mount_index), at.venue).unwrap_or(0);
        let account = self.mount_row_account_key(row_engine, at.venue, engine_index);
        if account.is_none() && self.fill_row_is_own(mount_index, at.venue, at.symbol) {
            None
        } else {
            Some((at, account))
        }
    }

    /// What mount `mount_index` holds on its row `key` ([`Self::leverage_row_key`]); nothing on a row it never
    /// traded. The row a strategy's broker reads (`share_row`, the one finder): a leg row by its typed key
    /// (`vike_execution::MountAttributionRow::key`) and its account, compared as values, no text read.
    ///
    /// How often: once per [`Self::mount_row_held`] (a rebalance step) and per modify a capped mount's leverage cap
    /// judges.
    fn leverage_row_held(&self, mount_index: usize, key: &LeverageRowKey) -> f64 {
        share_row(&self.hot.mount_attribution[mount_index], key).map_or(0.0, |row| row.size)
    }

    /// [`Self::leverage_refusal_on`] for one verb on `venue`: its `legs`, each row of it a leg the strategy names
    /// (`(name, (from, to))`, the name its key, the range of `legs` there; several names are ONE combo), on the engine
    /// and under the symbol each is sent with (`leg_engine`, `leg_order_target`). Nothing allocated.
    ///
    /// How often: once per opening verb of a mount whose budget caps its leverage (the late judges, the general drain's
    /// lanes); never for a mount whose budget states no cap.
    fn leverage_hold(
        &self,
        mount_index: usize,
        venue: vike_model::Venue,
        names: &[(vike_marketdata::Symbol, (usize, usize))],
        legs: &[MountLeverageLeg],
    ) -> Option<RefusalExecutionRisk> {
        let row = |i: usize| {
            let (name, range) = names[i];
            let (symbol, _) = self.leg_order_target(mount_index, name);
            let engine_index = self.leg_engine(mount_index, name, venue);
            (engine_index, vike_model::InstrumentKey { venue, symbol }, range)
        };
        self.leverage_refusal_on(mount_index, (names.len(), &row), legs, &[])
    }

    /// Why mount `mount_index`'s LEVERAGE cap (`vike_model::MountBudget::max_leverage`) refuses ONE verb, or
    /// `None`: the verb's `legs` on each instrument it trades (`verb`: how many rows it trades, and at each
    /// `(engine, instrument as sent, (from, to) range of legs)`; several are ONE combo), through the ONE judge
    /// (`vike_risk::judge_mount_leverage_in`) the backtest asks too: against the mount's OWN ledger rows
    /// (`MountAttribution`: its own row and every leg, each at its engine's resolver mark and contract value), never the
    /// account's positions, WITH every order of the mount still resting on them ([`Self::leverage_resting`], decision
    /// 0249's amendment of 2026-12-19), the orders `own` names (the verb's own unit: a modify's order and its list, a
    /// released order) left out. The drain journals and places each verb before it judges the next, so a callback's
    /// earlier verbs rest by then and are summed in its drain's order. An order's row is the one its fill would book
    /// into (`dispatch_applied_fills`' choice), and an instrument the ledger holds no row of yet gets one at its resolver
    /// mark. Against the mount's own engine's SIZING equity (decision 0048). Asked by the drain ([`Self::leverage_hold`],
    /// [`Self::modify_leverage_hold`]) and, for an order the core holds for its release, at the release (`release_due`).
    /// ALLOCATION-FREE once warm
    /// (the owner's rule, no allocation per order): every buffer is `CoreCold::leverage_scratch`'s, emptied and refilled.
    ///
    /// How often: once per verb a capped mount's leverage cap judges (an opening order, list, combo or modify) and once
    /// per order the core held for its release, at the release; never for a mount whose budget states no cap.
    #[inline(never)]
    pub(crate) fn leverage_refusal_on(
        &self,
        mount_index: usize,
        (verb_rows, verb): (usize, &dyn Fn(usize) -> LeverageVerbRow),
        legs: &[MountLeverageLeg],
        own: &[OrderCoreId],
    ) -> Option<RefusalExecutionRisk> {
        let cap = self.cold.mount_budget[mount_index].and_then(|b| b.max_leverage)?;
        let config = &self.hot.config.price_config;
        let mut scratch = self.cold.leverage_scratch.borrow_mut();
        let s = &mut *scratch;
        s.reset();
        let attr = &self.hot.mount_attribution[mount_index];
        let own_engine = self.mount_engine(mount_index);
        // every row priced and valued by its typed key (the own row's `mount_vs`, a leg's `MountAttributionRow::key`)
        let at = self.cold.mount_vs[mount_index];
        self.push_leverage_row(s, own_engine, at, None, (attr.size, attr.average_price));
        for l in &attr.legs {
            let leg_engine = self.mount_row_engine(mount_index, l.key.venue, l.account.as_ref());
            let held = (l.attr.size, l.attr.average_price);
            self.push_leverage_row(s, leg_engine, l.key, Some((l.key, l.account)), held);
        }
        for i in 0..verb_rows {
            let (engine_index, at, range) = verb(i);
            let key = self.leverage_row_key(mount_index, engine_index, at);
            if !s.rows.iter().any(|r| r.key == key) {
                // a declared leg never traded: its row at its mark, never at the order's price
                self.push_leverage_row(s, engine_index, at, key, (0.0, 0.0));
            }
            let value = self.engine(engine_index).account.contract_value_of_key(at.symbol);
            s.verb.push((key, value, range));
        }
        self.leverage_resting(mount_index, own, s);
        let equity = self.engine(own_engine).sizing_equity(self.seed_of(own_engine), config);
        let LeverageScratch { rows, verb, judge, .. } = s;
        let row = |i: usize| {
            let (key, value, (from, to)) = &verb[i];
            (key, *value, &legs[*from..*to])
        };
        vike_risk::judge_mount_leverage_in(Some(cap), equity, rows, (verb.len(), &row), judge)
    }

    /// A row of a mount's book onto `s` for instrument `at` on engine `engine_index`, keyed `key`, holding `size`
    /// entered at `average_price`: at that engine's resolver mark and contract value, nothing resting yet. Its index.
    ///
    /// How often: a few times per verb the leverage cap judges: once per row of the mount's book it reads.
    fn push_leverage_row(
        &self,
        s: &mut LeverageScratch,
        engine_index: usize,
        at: vike_model::InstrumentKey,
        key: LeverageRowKey,
        held: (f64, f64),
    ) -> usize {
        let e = self.engine(engine_index);
        let price = e.resolved_position_price(at, held.0, &self.hot.config.price_config);
        s.push_row(key, held, price, e.account.contract_value_of_key(at.symbol))
    }

    /// The index in `s` of the row of mount `mount_index` an order on `at` (on engine `engine_index`) books into,
    /// pushed at its mark when the mount has none ([`Self::leverage_row_key`]).
    ///
    /// How often: once per resting order the leverage cap's gather places on a row.
    fn leverage_row_index(
        &self,
        s: &mut LeverageScratch,
        mount_index: usize,
        engine_index: usize,
        at: vike_model::InstrumentKey,
    ) -> usize {
        let key = self.leverage_row_key(mount_index, engine_index, at);
        match s.rows.iter().position(|r| r.key == key) {
            Some(n) => n,
            None => self.push_leverage_row(s, engine_index, at, key, (0.0, 0.0)),
        }
    }

    /// **Mount `mount_index`'s RESTING orders onto the rows of `s`** (its set R, decision 0249's amendment of
    /// 2026-12-19), each on the row its fill would book into (a row it holds nothing of added at its mark), what is
    /// still to fill at its own price ([`resting_leg`]), linked by index within its row as its list links it (an OTO
    /// child to an earlier parent, OCO and OUO siblings; a child whose parent is not here counts alone, the careful side,
    /// [`Self::resting_links`]). The sources are R1's (`Self::open_risk_held`), the mount's own only
    /// ([`Self::mount_resting_orders`], walked in place, nothing collected), plus the core's arms it armed, at their
    /// triggers (a trailing one at its level now, none yet at the mark), and each leg of a resting combo on its own row.
    /// Left out: the orders `own` names; an order whose cancel is out (`PendingCancel`, or a cancel of ours the venue
    /// has not answered yet: the owner's В4) with its held children; and what the callback being drained frees first
    /// ([`CoreCold::leverage_freed`], В2): the orders it cancels with their held children, under a mass cancel every
    /// order of the mount on its own engine and its core-held ones on its own instrument, and an order a size-only
    /// decrease shrinks counted at its new size. Typed throughout: numbers and keys, no text read. Into `s`'s buffers,
    /// nothing allocated once warm. Cold: [`Self::leverage_refusal_on`]'s.
    ///
    /// How often: once per verb the leverage cap judges ([`Self::leverage_refusal_on`]).
    fn leverage_resting(&self, mount_index: usize, own: &[OrderCoreId], s: &mut LeverageScratch) {
        let freed = &self.cold.leverage_freed;
        let freed = (freed.mount == Some(mount_index)).then_some(freed);
        let (own_engine, own_at) =
            (self.mount_engine(mount_index), self.cold.mount_vs[mount_index]);
        self.mount_resting_orders(mount_index, |o| {
            let r = o.request;
            if o.id.is_some_and(|id| own.contains(&id)) {
                return;
            }
            let parent_gone = r.parent_order_id.is_some_and(|p| s.gone.contains(&p));
            let mut left = o.left;
            if let Some(freed) = freed {
                // what a mount's mass cancel reaches (`lower_mass_cancel`): its engine's book, its own instrument's
                // core-held orders
                let at = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
                let reached = if o.core_held { at == own_at } else { o.engine == own_engine };
                if (freed.mass && reached) || freed.cancelled.contains(&o.key) {
                    s.gone.push(o.key);
                    return;
                }
                if let Some(&(_, size)) = freed.shrunk.iter().find(|(k, _)| *k == o.key) {
                    left = left.min(size);
                }
            }
            if o.ending || parent_gone {
                s.gone.push(o.key);
                return;
            }
            if left.is_nan() || left <= 0.0 {
                return;
            }
            if r.combo_legs.is_empty() {
                let at = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
                let n = self.leverage_row_index(s, mount_index, o.engine, at);
                let k = s.push_resting(n, &resting_leg(r, left));
                let from = s.link_keys.len();
                s.link_keys.extend_from_slice(&r.linked_order_ids);
                s.placed.push(RestingPlaced {
                    row: n,
                    leg: k,
                    id: o.id,
                    keys: [Some(o.key), None],
                    parent: r.parent_order_id,
                    linked: (from, s.link_keys.len()),
                });
                return;
            }
            // a resting combo: each leg on its own row, as its verb was judged (`leverage_hold`)
            for g in &r.combo_legs {
                let (symbol, _) = self.leg_order_target(mount_index, g.symbol);
                let at = vike_model::InstrumentKey { venue: r.venue, symbol };
                let n = self.leverage_row_index(s, mount_index, o.engine, at);
                let (side, quantity) = (g.side(r.side), g.qty(left));
                let leg =
                    vike_risk::mount_leverage_resting_leg(side, quantity, (g.limit, None), None);
                s.push_resting(n, &leg);
            }
        });
        // the core's arms the mount armed, at their triggers; an OCO sibling names a list leg's arm by the order's key
        // it was armed under (`OrderEmulationArmRoute::named`)
        for (instrument, book) in &self.cold.emulated.order_emulation_arms {
            for (arm, armed) in book.iter() {
                let Some(route) = self.cold.emulated.cond_engine.get(arm) else { continue };
                if route.mount != Some(mount_index) {
                    continue;
                }
                if let Some(freed) = freed {
                    let named = |k: &OrderIdKey| *k == arm || route.named == Some(*k);
                    if (freed.mass && *instrument == own_at) || freed.cancelled.iter().any(named) {
                        continue;
                    }
                }
                let o = &armed.order;
                if o.size.is_nan() || o.size <= 0.0 {
                    continue;
                }
                let level = match (o.price, o.extreme, o.trail) {
                    (_, Some(extreme), Some(trail)) => Some(extreme + f64::from(o.side) * trail),
                    (level, ..) => level,
                };
                let n = self.leverage_row_index(s, mount_index, route.engine, *instrument);
                let leg =
                    vike_risk::mount_leverage_resting_leg(o.side, o.size, (None, level), None);
                let k = s.push_resting(n, &leg);
                let none = (s.link_keys.len(), s.link_keys.len());
                let keys = [Some(arm), route.named];
                s.placed.push(RestingPlaced {
                    row: n,
                    leg: k,
                    id: None,
                    keys,
                    parent: None,
                    linked: none,
                });
            }
        }
        // the links, by index within each row
        let LeverageScratch { rows, placed, link_keys, .. } = s;
        for p in placed.iter() {
            let leg = &mut rows[p.row].resting[p.leg];
            let parent = self.resting_links(p, placed, link_keys, &mut leg.linked);
            leg.parent = parent.filter(|&q| q < p.leg);
        }
    }

    /// The links of `p` among the `placed` orders of its row, as indexes of their legs into `linked` (emptied first):
    /// its OCO and OUO siblings, and its OTO parent, returned. Read off what its request keeps (a held child; an arm's
    /// sibling names it by the key it was armed under; `link_keys` holds the keys) and off the core's contingency book
    /// by its number (a leg the core sent: `strip_contingency_links` took them off its request), borrowed: nothing
    /// allocated. Cold: the leverage cap's.
    ///
    /// How often: once per resting order the leverage cap's gather or a modify's unit links.
    fn resting_links(
        &self,
        p: &RestingPlaced,
        placed: &[RestingPlaced],
        link_keys: &[OrderIdKey],
        linked: &mut Vec<usize>,
    ) -> Option<usize> {
        let among = || placed.iter().filter(|q| q.row == p.row);
        let by_key = |key: OrderIdKey| among().find(|q| q.keys.contains(&Some(key))).map(|q| q.leg);
        let by_id = |id: OrderCoreId| among().find(|q| q.id == Some(id)).map(|q| q.leg);
        let booked = p.id.filter(|_| self.rare & RARE_CONTINGENCY != 0);
        let book = &self.cold.contingency;
        let parent = p
            .parent
            .and_then(by_key)
            .or_else(|| booked.and_then(|id| book.parent_of(id)).and_then(by_id));
        linked.clear();
        for &key in &link_keys[p.linked.0..p.linked.1] {
            if let Some(leg) = by_key(key).filter(|leg| !linked.contains(leg)) {
                linked.push(leg);
            }
        }
        if let Some(id) = booked {
            // its siblings: the legs it links but its own children (`ContingencyCoreBook::siblings_of`'s rule)
            for &sibling in book.linked_of(id) {
                if book.parent_of(sibling) == Some(id) {
                    continue;
                }
                if let Some(leg) = by_id(sibling).filter(|leg| !linked.contains(leg)) {
                    linked.push(leg);
                }
            }
        }
        parent
    }

    /// **Every resting order of mount `mount_index`**, handed to `f` in one walk: each engine's live registry orders the
    /// mount minted (an emulated parent's live child is its parent's mount's), then the OTO children the core holds for
    /// their parents' fills, the orders it holds for their release and each emulated parent's UNSENT remainder (its
    /// live child is in a registry, handed there). Ownership by the order's number (`CoreOrders::mount`), else, for an
    /// order no core numbered, by its key: no text read. An order whose cancel is out (`PendingCancel`, or a cancel of
    /// ours unanswered, `vike_execution::Engine::unanswered_commands`) comes too, marked `ending`. Cold:
    /// the leverage cap's gather ([`Self::leverage_resting`]) and a modify's unit ([`Self::leverage_unit`]).
    ///
    /// How often: once per verb the leverage cap judges and per modify a capped mount's cap judges.
    fn mount_resting_orders<'a>(&'a self, mount_index: usize, mut f: impl FnMut(MountResting<'a>)) {
        let owns = |id: OrderCoreId| {
            let parent =
                || self.cold.emulated.child_of.get(id).and_then(|&p| self.hot.orders.mount(p));
            self.hot.orders.mount(id).or_else(parent) == Some(mount_index)
        };
        for engine_index in 0..=self.hot.extra_engines.len() {
            let engine = self.engine(engine_index);
            // its cancel is out: the venue says `PendingCancel`, or our cancel left and is unanswered (a local cancel
            // moves no status, `vike_model::OrderRecord::resolve_pending_cancel`'s doc)
            let cancel_out = |key: OrderIdKey| {
                engine.unanswered_commands().any(|(k, command, _)| {
                    k == key && command == vike_execution::UnansweredCommand::Cancel
                })
            };
            for (number, key, mo) in engine.registry.live_numbered() {
                let id = number.or_else(|| self.hot.orders.id_on_key(engine_index, key));
                if !id.is_some_and(owns) {
                    continue;
                }
                let request = &mo.request;
                f(MountResting {
                    id,
                    key,
                    engine: engine_index,
                    request,
                    left: request.qty - mo.filled_qty,
                    core_held: false,
                    ending: mo.status == vike_model::OrderStatus::PendingCancel || cancel_out(key),
                });
            }
        }
        let own_engine = self.mount_engine(mount_index);
        for (id, request) in self.cold.held_orders.iter() {
            if owns(id) {
                let engine = self.hot.orders.get(id).and_then(|f| f.engine).unwrap_or(own_engine);
                let key = request.order_client_id;
                let (left, core_held, ending) = (request.qty, true, false);
                f(MountResting { id: Some(id), key, engine, request, left, core_held, ending });
            }
        }
        for (id, held) in self.cold.held_releases.iter() {
            let Some(engine) = self.engine_index_for_route_key(held.route_key) else { continue };
            if owns(id) {
                let request = &held.request;
                let key = request.order_client_id;
                let (left, core_held, ending) = (request.qty, true, false);
                f(MountResting { id: Some(id), key, engine, request, left, core_held, ending });
            }
        }
        let mount = self.hot.mount_ids.slot(mount_index);
        for (id, parent) in self.cold.emulated.working.iter() {
            let Some(engine) = self.engine_index_for_route_key(parent.route_key) else { continue };
            if owns(id) || parent.mount_id == Some(mount) {
                let child = if parent.child.is_some() {
                    (parent.child_qty - parent.child_filled).max(0.0)
                } else {
                    0.0
                };
                let request = &parent.request;
                let key = request.order_client_id;
                let left = request.qty - parent.filled - child;
                let (core_held, ending) = (true, false);
                f(MountResting { id: Some(id), key, engine, request, left, core_held, ending });
            }
        }
    }

    /// Whether mount `mount_index` holds a resting order of its own: one [`Self::mount_resting_orders`] walks, an armed
    /// conditional of its, or an order a restart put back that no reconcile pass judged yet
    /// ([`CoreCold::restored_orders`]). What keeps a live mount from its warm start (`warm_start.rs`, decision 0195's
    /// item 11: a warm bar's cancel or move of a real order cannot be refused in a way the strategy hears).
    ///
    /// How often: once per live mount's warm start; never on a history core.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn mount_holds_resting(&self, mount_index: usize) -> bool {
        let mut holds = false;
        self.mount_resting_orders(mount_index, |_| holds = true);
        let mount = self.hot.mount_ids.slot(mount_index);
        holds
            || self.cold.emulated.cond_engine.values().any(|arm| arm.mount == Some(mount_index))
            || self.cold.restored_orders.values().any(|(order, _)| order.mount_id == mount)
    }

    /// What mount `mount_index` holds of `at` (as sent, on engine `engine_index`): its own ledger row the
    /// leverage judge reads ([`Self::leverage_row_held`] at [`Self::leverage_row_key`]), the position a rebalance plans
    /// from (`crates/vike-core/src/runtime/cold/rebalance.rs`) and the share an opening hold judges a reduce against
    /// (`opens_on_mount`). Cold: a rebalance step, a held order.
    ///
    /// How often: once per row a rebalance step plans from and per order an opening hold judges.
    pub(crate) fn mount_row_held(
        &self,
        mount_index: usize,
        engine_index: usize,
        at: vike_model::InstrumentKey,
    ) -> f64 {
        let key = self.leverage_row_key(mount_index, engine_index, at);
        self.leverage_row_held(mount_index, &key)
    }

    /// The GROSS notional of every row of mount `mount_index`'s own ledger, each at its engine's resolver mark (else its
    /// average) and contract value: the rows [`Self::leverage_refusal_on`] judges an order against, as
    /// `vike_risk::judge_mount_leverage` values the ones the order does not trade. What a rebalance's
    /// leverage budget adds its increases to (`vike_execution::rebalance`'s C2). Cold: a rebalance step.
    ///
    /// How often: once per rebalance step of a mount with a leverage budget.
    pub(crate) fn mount_gross_notional(&self, mount_index: usize) -> f64 {
        let config = &self.hot.config.price_config;
        let gross =
            |engine_index: usize, at: vike_model::InstrumentKey, (size, average): (f64, f64)| {
                if size == 0.0 {
                    return 0.0;
                }
                let e = self.engine(engine_index);
                let price = e
                    .resolved_position_price(at, size, config)
                    .filter(|p| p.is_finite() && *p > 0.0)
                    .unwrap_or(average);
                e.account.contract_value_of_key(at.symbol).gross_notional(size, price)
            };
        let attr = &self.hot.mount_attribution[mount_index];
        let own = gross(
            self.mount_engine(mount_index),
            self.cold.mount_vs[mount_index],
            (attr.size, attr.average_price),
        );
        let legs = attr.legs.iter().map(|l| {
            let engine_index = self.mount_row_engine(mount_index, l.key.venue, l.account.as_ref());
            gross(engine_index, l.key, (l.attr.size, l.attr.average_price))
        });
        vike_math::summation::compensated_sum(std::iter::once(own).chain(legs))
    }

    /// Why mount `mount_index`'s LEVERAGE cap refuses a modify of its order `filed` to `new_qty` at `new_price` /
    /// `new_trigger`, or `None`: the WHOLE unit the order rests in at its new terms ([`Self::leverage_unit`] through
    /// `vike_risk::mount_leverage_modify_unit`, decision 0249's amendment of 2026-12-19), beside every other resting
    /// order of the mount, the unit left out of them. So a top-up is judged on all it will rest, never its growth
    /// beside an uncounted rest, and an exit grown in steps meets the cap as soon as it reaches past the mount's
    /// row; a size-only decrease passes, and so does a repriced reduce-only exit its row or its own list covers.
    /// An order neither held nor live passes. By the order's number and key: no text read. The unit is built in
    /// `CoreCold::leverage_verb`: nothing allocated once warm.
    ///
    /// How often: once per strategy modify of a mount whose budget caps its leverage (the general drain's modify lane).
    fn modify_leverage_hold(
        &self,
        mount_index: usize,
        filed: OrderCoreId,
        terms: (Option<f64>, Option<f64>, Option<f64>),
    ) -> Option<RefusalExecutionRisk> {
        let key = self.key_of_leg(filed);
        let engine_index = self.engine_of_order_key(key).unwrap_or(0);
        let (r, left) = match self.cold.held_orders.get(filed) {
            Some(held) => (held, held.qty),
            None => {
                let registry = &self.engine(engine_index).registry;
                let order = registry.get(&key).filter(|mo| mo.status.is_live())?;
                (&order.request, order.request.qty - order.filled_qty)
            }
        };
        let order = vike_risk::MountLeverageModified {
            side: r.side,
            left,
            kind: Some(r.order_type.clone()),
            limit: r.price,
            trigger: r.trigger_price,
            discretion: r.attributes.and_then(|a| a.discretionary_amount),
            reduce_only: r.reduce_only,
        };
        let at = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
        let row = self.leverage_row_key(mount_index, engine_index, at);
        let held_row = self.leverage_row_held(mount_index, &row);
        let mut unit = self.cold.leverage_verb.borrow_mut();
        let place = self.leverage_unit(mount_index, filed, r, left, &mut unit);
        if !vike_risk::mount_leverage_modify_unit(&order, terms, held_row, &mut unit.legs, place) {
            return None;
        }
        let legs = (0, unit.legs.len());
        let verb = |_: usize| (engine_index, at, legs);
        self.leverage_refusal_on(mount_index, (1, &verb), &unit.legs, &unit.own)
    }

    /// **Why the restart window refuses a modify of order `filed` to `new_qty`**, or `None` (decision 0246's amendment
    /// of 2026-12-20, the owner's В3): while its account owes its first reconcile pass, a modify that GROWS what the
    /// order still rests, past what closes the position ([`Self::closes_in_wait`]), is refused `awaiting-first-balance`;
    /// a shrink and a price or trigger move go, and so does an order neither held nor live.
    ///
    /// How often: once per strategy modify (the general drain's modify lane): one bit read, the judgement only while
    /// its account owes its first reconcile pass.
    pub(super) fn wait_refuses_modify(
        &self,
        filed: OrderCoreId,
        new_qty: Option<f64>,
    ) -> Option<vike_model::RefusalOrderDenial> {
        if self.rare & RARE_FIRST_PASS_OWED == 0 {
            return None;
        }
        let grows = self.modify_grows_open_in_wait(filed, new_qty?);
        grows.then_some(vike_model::RefusalOrderDenial::AwaitingFirstBalance)
    }

    /// [`Self::wait_refuses_modify`]'s judgement, out of line.
    ///
    /// How often: once per strategy modify while its account owes its first reconcile pass.
    #[cold]
    #[inline(never)]
    fn modify_grows_open_in_wait(&self, filed: OrderCoreId, qty: f64) -> bool {
        let key = self.key_of_leg(filed);
        let engine_index = self.engine_of_order_key(key).unwrap_or(0);
        if !self.first_pass_owed(engine_index) {
            return false;
        }
        let (r, left) = match self.cold.held_orders.get(filed) {
            Some(held) => (held, held.qty),
            None => {
                let registry = &self.engine(engine_index).registry;
                let Some(order) = registry.get(&key).filter(|mo| mo.status.is_live()) else {
                    return false;
                };
                (&order.request, order.request.qty - order.filled_qty)
            }
        };
        qty > left
            && !self.closes_in_wait(engine_index, r.symbol, (r.side, qty, r.reduce_only), &key)
    }

    /// **Whether a modify names a RESTORED order no reconcile pass has adopted yet while its account owes that pass**
    /// (`restored_orders`, by the key `filed` was filed under; no registry and nothing of the core's holds it): the
    /// modify reaches no order and was lost, so the restart window refuses it by name (the owner's В3). An entry that
    /// names no venue is judged by the window alone.
    ///
    /// How often: once per strategy modify (the general drain's modify lane): one bit read, the judgement only while
    /// its account owes its first reconcile pass.
    pub(super) fn modify_of_unadopted_restore(&self, filed: OrderCoreId) -> bool {
        self.rare & RARE_FIRST_PASS_OWED != 0 && self.unadopted_restore_waits(filed)
    }

    /// [`Self::modify_of_unadopted_restore`]'s judgement, out of line. The entry's book is its account's, the venue's
    /// default account's for an entry that names none, as the restore reads it (`runtime/cold/order_events.rs`'s
    /// `restored_engine_or_placeholder`), but without that rule's fallback to the mount's routing: an account-less entry
    /// on a venue that runs no default account names no engine here, so the window does not refuse its modify by name.
    ///
    /// How often: once per strategy modify while its account owes its first reconcile pass.
    #[cold]
    #[inline(never)]
    fn unadopted_restore_waits(&self, filed: OrderCoreId) -> bool {
        let key = self.key_of_leg(filed);
        // a mounted slot's entry not judged yet (a modify names an order of its mount)
        let Some((entry, _)) =
            self.cold.restored_orders.get(key).filter(|_| self.restored_holds_key(key))
        else {
            return false;
        };
        let (engine_index, head) = self.order_to_act_on(key);
        if self.core_holds_key(key) || self.engine(engine_index).registry.contains_key(&head) {
            return false;
        }
        entry.venue.is_none_or(|venue| {
            let route = mount_account(venue, entry.account);
            self.engine_index_for_route_key(route).is_some_and(|i| self.first_pass_owed(i))
        })
    }

    /// **The unit a modify of order `filed` is judged as** (`r` its request, `left` of it to fill), into `v` (emptied
    /// first): its legs, the numbers of its orders (`own`, which the judge leaves out of the mount's resting orders), and
    /// the index of `filed` among them, returned. The unit is every order of the mount still resting or held that its
    /// list ties to it (an OTO parent or child, an OCO or OUO sibling, a leg of the same `OrderRequest::order_list_id`,
    /// a leg the contingency book links, and so on from each), itself included, in walk order with their links by
    /// index ([`Self::resting_links`]), so a list's legs stay alternatives and a held child counts where its parent
    /// filled; an order no list ties is its own unit. Typed: numbers and keys; nothing allocated once `v` is warm.
    ///
    /// How often: once per modify a capped mount's leverage cap judges.
    fn leverage_unit(
        &self,
        mount_index: usize,
        filed: OrderCoreId,
        r: &OrderRequest,
        left: f64,
        v: &mut LeverageVerb,
    ) -> usize {
        v.reset();
        self.mount_resting_orders(mount_index, |o| {
            if o.id.is_none() || o.ending || !o.request.combo_legs.is_empty() {
                return;
            }
            let r = o.request;
            let from = v.link_keys.len();
            v.link_keys.extend_from_slice(&r.linked_order_ids);
            let link = RestingPlaced {
                row: 0,
                leg: v.candidates.len(),
                id: o.id,
                keys: [Some(o.key), None],
                parent: r.parent_order_id,
                linked: (from, v.link_keys.len()),
            };
            let leg = resting_leg(r, o.left);
            let terms = (leg.side, leg.quantity, leg.price);
            v.candidates.push(UnitCandidate { link, list: r.order_list_id, terms });
        });
        let Some(start) = v.candidates.iter().position(|c| c.link.id == Some(filed)) else {
            let leg = resting_leg(r, left);
            v.push((leg.side, leg.quantity, leg.price), None, &[]);
            v.own.push(filed);
            return 0;
        };
        // the orders its list ties to it: one walk outward over the ties, each order once; a leg the core sent is tied
        // by the contingency book (its request's links were stripped, `strip_contingency_links`)
        let LeverageVerb {
            legs, pool, own, candidates, link_keys, member, frontier, placed, ..
        } = v;
        let book = &self.cold.contingency;
        let booked = |a: &RestingPlaced, b: &RestingPlaced| {
            let (Some(i), Some(j)) = (a.id, b.id) else { return false };
            !book.is_empty() && (book.parent_of(i) == Some(j) || book.linked_of(i).contains(&j))
        };
        let names = |a: &RestingPlaced, key: Option<OrderIdKey>| {
            key.is_some_and(|k| {
                a.parent == Some(k) || link_keys[a.linked.0..a.linked.1].contains(&k)
            })
        };
        let tied = |i: usize, j: usize| {
            let (x, y): (&UnitCandidate, &UnitCandidate) = (&candidates[i], &candidates[j]);
            let (a, b) = (&x.link, &y.link);
            (x.list.is_some() && x.list == y.list)
                || names(a, b.keys[0])
                || names(b, a.keys[0])
                || booked(a, b)
                || booked(b, a)
        };
        member.clear();
        member.resize(candidates.len(), false);
        member[start] = true;
        frontier.clear();
        frontier.push(start);
        while let Some(i) = frontier.pop() {
            for (j, joined) in member.iter_mut().enumerate() {
                if !*joined && tied(i, j) {
                    *joined = true;
                    frontier.push(j);
                }
            }
        }
        // the unit's legs in walk order, each with its link record re-indexed to its place in the unit
        let mut place = 0;
        for (&UnitCandidate { link, terms, .. }, _) in
            candidates.iter().zip(member.iter()).filter(|(_, m)| **m)
        {
            if link.id == Some(filed) {
                place = placed.len();
            }
            let leg = pool.push(legs, terms, None, &[]);
            placed.push(RestingPlaced { leg, ..link });
            own.extend(link.id);
        }
        for p in placed.iter() {
            let leg = &mut legs[p.leg];
            let parent = self.resting_links(p, placed, link_keys, &mut leg.linked);
            leg.parent = parent.filter(|&q| q < p.leg);
        }
        place
    }

    /// [`Self::held_until_release`] of an order that carries a release.
    ///
    /// How often: once per buffered submission that carries a release (a timed or priced verb).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn held_until_release_of(
        &self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: vike_marketdata::Symbol,
        release: vike_model::OrderRelease,
    ) -> bool {
        let request = OrderRequest { venue, release: Some(release), ..Default::default() };
        let engine_index = self.leg_engine(mount_index, name, venue);
        !self.release_held_by_venue(Some(engine_index), &request)
    }

    /// How many rows this thread's drains took down the PLAIN fork ([`Self::drain_submission_alone`]) since the last
    /// ask (`DRAINED_PLAIN`, read and reset): a white-box test's read.
    ///
    /// How often: in tests alone (not compiled otherwise).
    #[cfg(test)]
    pub(crate) fn drained_plain(&self) -> usize {
        DRAINED_PLAIN.take()
    }

    /// The box the GENERAL drain writes a submission's request into when the core holds no spare one
    /// (`CoreHot::spare_request`, the box the last request sent came back in): a default request, every field of it
    /// written over by `lower_drained_submission!`. `#[inline(never)]`: with these defaults in its own line
    /// `drain_buffered_general` set one of their constants up ahead of its submission loop and loaded the opening hold
    /// back once more, up to 4 instructions a drain that makes no box: out of line `sampled-core 100000 exits` runs
    /// 0.63 instructions a bar under main, where it ran 0.25 to 0.30 over. The fast drain and the late judges' arm keep
    /// theirs in line: this call there cost `rules` and `group` 3 instructions a drain (perf, the latency box, 2026-12-25).
    ///
    /// How often: once per submission the general drain lowers while the core holds no spare box: a core's first, and
    /// the next after one whose request its lowering kept, or refused before an engine saw it (`arms`: 2,783 times in
    /// 100,000 bars); never after an order an engine took or refused.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn spare_request_new() -> Box<OrderRequest> {
        Box::default()
    }

    /// [`Self::drain_submission`]'s last judges, for a mount whose budget caps its leverage, an account that states an
    /// account rule of `[risk]` or a core where some mount still warms (`DrainAt::late`). The warmup first and the cap
    /// next, out of line behind their two bits ([`Self::drain_submission_held_late`]). The warmup
    /// ([`Self::warming_hold`]: an opening order on a coin its strategy is still warming on is refused by name, as an
    /// opening hold refuses it). The cap: an order past it is refused by name (an
    /// order the core holds for its release is judged AT the release, `release_due`, against the mount's book then, as
    /// the simulator's `release_held` judges it). Then the account rules: an opening order's opening part cut to what
    /// the account's open risk and the mount's drawdown leave, or refused, before the mint and the journal, so the
    /// journal carries the order as it leaves (a reduce-only order is never cut). Then lowered as the general drain
    /// lowers it, and the strategy hears a cut under the order's id. Cold: a mount with neither never reaches it. A core
    /// where some book asked for the in-bar facts drains every submission here too (`RARE_DRAINS_LATE`): an order whose
    /// terms carry them (`BufferedSubmitTerms::in_bar_facts`, only a broker whose book asked writes them) is lowered on
    /// the told lane ([`Self::lower_told_submit`]), so no other core's drain asks.
    ///
    /// `PLAIN` and `REDUCE_ONLY` are its caller's ([`Self::drain_submission`]'s: the fast path's PLAIN row, reduce-only
    /// where the second says so). Such a row's kind fields are written as constants (`lower_drained_submission!`'s
    /// `$plain`), the account rules read its reduce-only flag off `REDUCE_ONLY` and no trigger (it has none), and,
    /// carrying no in-bar fact, it is lowered by the plain lowering, the copy the fast path's own lowering takes on the
    /// same core ([`Self::apply_journaled_strategy_intent`]'s `PLAIN`, which says why it is entered there and not
    /// through [`Self::lower_drained_submit`]): the dispatcher's arm for a submit is `lower_submit` and nothing else,
    /// and no judge here changes what that lowering reads (a cut moves the quantity alone). A PLAIN row that carries a
    /// fact keeps the told lane; every row that is not PLAIN keeps the general lowering.
    ///
    /// How often: once per buffered submission of a mount whose budget caps its leverage, or of any mount on a core
    /// whose account states an account rule or whose book asked for the in-bar facts (`RARE_DRAINS_LATE`); never for an
    /// order of a mount and a core with none of them.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn drain_submission_late<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        s: BufferedSubmit,
        held: bool,
        mount_index: usize,
        ven: vike_model::Venue,
        symbol_name: vike_marketdata::Symbol,
        now: i64,
    ) {
        // the warmup and the cap behind their two bits in one test, out of line: a core late for its account rules
        // alone reads no row of either here
        if self.rare & (RARE_MOUNT_WARMING | RARE_MOUNT_LEVERAGE_CAP) != 0
            && self.drain_submission_held_late(&s, held, mount_index, ven, symbol_name, now)
        {
            return;
        }
        let t = BufferedSubmitTerms::of(s.terms.as_deref());
        let asked = s.qty;
        let mut sent = asked;
        // a PLAIN row's flag is the fork's word and it names no trigger (`Self::drain_submission` asserts both)
        let reduce_only = if PLAIN { REDUCE_ONLY } else { s.reduce_only };
        if self.hot.config.account_rules.is_some() && !reduce_only {
            let order = (s.side, s.qty, if PLAIN { s.price } else { s.price.or(s.trigger) });
            match self.account_rules_order(mount_index, ven, symbol_name, order, None) {
                Ok(cut) => sent = cut,
                Err(why) => {
                    let refusal = DrainRefusal::risk(&why);
                    self.deny_legs_as(
                        mount_index,
                        ven,
                        symbol_name,
                        place_heard(s.id),
                        refusal,
                        now,
                    );
                    return;
                }
            }
        }
        lower_drained_submission!(
            self,
            s,
            t,
            sent,
            mount_index,
            ven,
            symbol_name,
            now,
            PLAIN,
            REDUCE_ONLY,
            self.hot.spare_request.take().unwrap_or_default(),
            |req, owned| {
                // read off the row's own terms, not `t`: a PLAIN row reads no other term, so its `t` is never formed
                let facts = s.terms.as_deref().and_then(|terms| terms.in_bar_facts(mount_index));
                if let Some(facts) = facts {
                    self.lower_told_submit(req, now, mount_index, owned.as_slice(), facts);
                } else if PLAIN {
                    self.apply_journaled_strategy_intent::<true, REDUCE_ONLY>(
                        OrderIntent::Submit(req),
                        now,
                        mount_index,
                        OrderCancelIntent::Unspecified,
                        owned.as_slice(),
                    );
                } else {
                    self.apply_strategy_intent_with_cancel_intent(
                        OrderIntent::Submit(req),
                        now,
                        mount_index,
                        OrderCancelIntent::Unspecified,
                        owned.as_slice(),
                    );
                }
            }
        );
        // an order an account rule cut: its note, its count, and the strategy hears it under the order's id
        if sent.to_bits() != asked.to_bits() {
            self.tell_orders_resized(mount_index, &[(asked, sent)], ResizedOrders::Lowered, now);
        }
    }

    /// [`Self::drain_submission_late`]'s first two judges, in their order, `true` where one refused the order (heard
    /// under its id): the warmup ([`Self::warming_hold`]: an OPENING order on a leg still warming, as an opening hold
    /// refuses it), then the leverage cap of a mount whose budget states one (an order the core holds for its release is
    /// judged at the release, `release_due`).
    ///
    /// How often: once per late submission while some mount still warms (`RARE_MOUNT_WARMING`) or some budget caps its
    /// leverage (`RARE_MOUNT_LEVERAGE_CAP`); never on a core with neither.
    #[cold]
    #[inline(never)]
    fn drain_submission_held_late(
        &mut self,
        s: &BufferedSubmit,
        held: bool,
        mount_index: usize,
        ven: vike_model::Venue,
        symbol_name: vike_marketdata::Symbol,
        now: i64,
    ) -> bool {
        if let Some(why) = self.warming_hold(mount_index, symbol_name)
            && (const { OrderIntentKind::Submit.opens_whatever_its_legs() }
                || self.opens_on_mount(mount_index, ven, symbol_name, s.side, s.qty))
        {
            let refusal = DrainRefusal::of(vike_model::RefusalOrderDenial::WarmingUp, &why);
            self.deny_legs_as(mount_index, ven, symbol_name, place_heard(s.id), refusal, now);
            return true;
        }
        if !held && self.mount_capped(mount_index) {
            let t = BufferedSubmitTerms::of(s.terms.as_deref());
            let discretion = t.attributes.and_then(|a| a.discretionary_amount);
            let price = vike_risk::mount_leverage_price(s.side, (s.price, s.trigger), discretion);
            let legs = one_leg(s.side, s.qty, price);
            if let Some(why) = self.leverage_hold(mount_index, ven, &[(symbol_name, (0, 1))], &legs)
            {
                let refusal = DrainRefusal::risk(&why);
                self.deny_legs_as(mount_index, ven, symbol_name, place_heard(s.id), refusal, now);
                return true;
            }
        }
        false
    }

    /// **The told lane**: a drained submit lowered as [`Self::apply_strategy_intent_with_cancel_intent`] lowers it (a
    /// journaling core's write-ahead first), with `facts` (`BufferedSubmitTerms::in_bar_facts`) held for the lowering
    /// (`CoreCold::told_facts`), which tells them to the book of the engine it routes to right before the submit
    /// (`lower_submit`'s `TOLD`). Cold.
    ///
    /// How often: once per drained submission whose terms carry the in-bar facts (only a broker whose book asked for
    /// them writes them).
    #[cold]
    #[inline(never)]
    fn lower_told_submit(
        &mut self,
        req: Box<OrderRequest>,
        now: i64,
        mount_index: usize,
        owned: &[(OrderStrategyId, &str)],
        facts: vike_model::InBarOrderFacts,
    ) {
        self.cold.told_facts = Some(facts);
        let intent = OrderIntent::Submit(req);
        if self.rare & RARE_JOURNAL != 0 {
            self.journal_strategy_intent_then(intent, now, mount_index, |core, intent| {
                core.lower_told_intent(intent, now, mount_index, owned)
            });
        } else {
            let mut marks = crate::runtime::denial_streaks::DenialMarks(self);
            marks.lower_told_intent(intent, now, mount_index, owned);
        }
        self.cold.told_facts = None;
    }

    /// [`Self::lower_strategy_intent`] of a told submit: the dispatcher's submit arm with the told lowering
    /// (`lower_submit::<false, true>`) in its place.
    ///
    /// How often: once per told submit ([`Self::lower_told_submit`]).
    fn lower_told_intent(
        &mut self,
        intent: OrderIntent,
        now: i64,
        mount_index: usize,
        owned: &[(OrderStrategyId, &str)],
    ) -> Vec<OrderClientId> {
        let route = self.strategy_route(mount_index, &intent);
        let names_account = intent_names_an_account(&intent);
        let OrderIntent::Submit(req) = intent else { return Vec::new() };
        self.lower_strategy_with(mount_index, owned, names_account, |core| {
            core.lower_submit::<false, true>(req, now, route)
        })
    }

    /// **The general drain** ([`Self::drain_broker_buffered`]'s, after its opening): a hook that buffered several
    /// submissions, or anything past them. Every lane, in its order. `#[cold]`: its call stays out of the fast path's
    /// line.
    ///
    /// How often: once per drain whose hook buffered two submissions or more, or anything past them (a bracket, an
    /// order list, a combo, a modify, a cancel, an emulation arm, a mass cancel): a portfolio's or a maker's step;
    /// never for a hook that placed one order alone.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn drain_buffered_general(
        &mut self,
        ctx: &mut LiveBrokerState,
        at: DrainAt,
    ) {
        let DrainAt { mount_index, venue, symbol, now, hold, .. } = at;
        let capped = self.mount_capped(mount_index);
        // The account rules of `[risk]` (`CoreConfig::account_rules`): one read; each judge is out of line.
        let ruled = self.hot.config.account_rules.is_some();
        // A capped mount's LEVERAGE cap counts its resting orders: what this callback cancels, mass-cancels or shrinks
        // counts as done before any of its opening verbs is judged (the owner's В2), its lanes applied in their order
        // as ever; what a drain this one nests in noted is put back at the end.
        let outer_freed = if capped && !quiet_past_submissions(ctx) {
            Some(self.note_leverage_freed(ctx, mount_index))
        } else {
            None
        };
        for s in ctx.submissions.drain(..) {
            self.drain_submission::<false, false, false>(s, at);
        }
        // A step that buffered orders alone (a plain `place`, most that buffer anything) has no other lane to walk:
        // what the lanes below would leave is `dirty`, and no empty one builds and drops its drain. Asked after the
        // submissions, though nothing they lower buffers into `ctx` (a hook they reach runs on a broker of its own).
        if quiet_past_submissions(ctx) {
            self.hot.dirty = true;
            return;
        }
        for b in ctx.brackets.drain(..) {
            let Some(vike_model::InstrumentKey { venue: ven, symbol: symbol_name }) =
                self.resolve_intent_key(mount_index, b.symbol, symbol, venue)
            else {
                self.deny_undeclared_symbol(
                    mount_index,
                    venue,
                    (b.symbol, Vec::new()),
                    symbol.as_str(),
                    now,
                );
                continue;
            };
            if let Some(stale) = hold
                && (const { OrderIntentKind::Bracket.opens_whatever_its_legs() }
                    || self.opens_on_mount(mount_index, ven, symbol_name, b.side, b.qty))
            {
                let refusal = self.opening_hold_refusal(mount_index, stale);
                self.deny_intent(mount_index, ven, symbol_name, None, refusal, now);
                continue;
            }
            // The trading status judges the bracket WHOLE, its entry and its two exits, as the list it is.
            let entry = OrderShape::Order { side: b.side, qty: b.qty, reduce_only: false };
            let exit_shape = OrderShape::Order { side: -b.side, qty: b.qty, reduce_only: true };
            let shapes = [entry, exit_shape, exit_shape].map(|shape| (shape, symbol_name));
            let whole = const { judged_whole(OrderIntentKind::Bracket) };
            if let Some(denial) = self.status_denial(mount_index, ven, symbol_name, &shapes, whole)
            {
                self.deny_status(mount_index, ven, symbol_name, Vec::new(), denial, now);
                continue;
            }
            // The warmup of its coin (`Self::warming_hold`), as a submission's late judges ask it.
            if let Some(why) = self.warming_hold(mount_index, symbol_name)
                && (const { OrderIntentKind::Bracket.opens_whatever_its_legs() }
                    || self.opens_on_mount(mount_index, ven, symbol_name, b.side, b.qty))
            {
                let refusal = DrainRefusal::of(vike_model::RefusalOrderDenial::WarmingUp, &why);
                self.deny_intent(mount_index, ven, symbol_name, None, refusal, now);
                continue;
            }
            // A bracket is judged as the list it lowers to: its entry, and its two reduce-only exits OCO
            // under it (`vike_model::build_bracket`), covered by the entry and the row; its legs in the cap's reused
            // buffer (`CoreCold::leverage_verb`).
            let refused = if capped {
                let mut v = self.cold.leverage_verb.borrow_mut();
                v.reset();
                v.push((b.side, b.qty, b.entry_price), None, &[]);
                v.push((-b.side, b.qty, Some(b.stop_loss)), Some(0), &[2]);
                v.push((-b.side, b.qty, Some(b.take_profit)), Some(0), &[1]);
                self.leverage_hold(mount_index, ven, &[(symbol_name, (0, 3))], &v.legs)
            } else {
                None
            };
            if let Some(why) = refused {
                let refusal = DrainRefusal::risk(&why);
                self.deny_intent(mount_index, ven, symbol_name, None, refusal, now);
                continue;
            }
            // The account rules, last: the bracket's entry judged with its stop loss as its stop, and its one size (the
            // entry's and both exits') cut together.
            let mut qty = b.qty;
            if ruled {
                let entry = (b.side, b.qty, b.entry_price);
                match self.account_rules_order(
                    mount_index,
                    ven,
                    symbol_name,
                    entry,
                    Some(b.stop_loss),
                ) {
                    Ok(cut) => qty = cut,
                    Err(why) => {
                        let refusal = DrainRefusal::risk(&why);
                        self.deny_intent(mount_index, ven, symbol_name, None, refusal, now);
                        continue;
                    }
                }
            }
            let (symbol, account) = self.leg_order_target(mount_index, symbol_name);
            let spec = OrderBracket {
                venue: ven,
                symbol,
                side: b.side,
                qty,
                entry_price: b.entry_price,
                stop_loss: b.stop_loss,
                take_profit: b.take_profit,
                account,
                order_client_id: None,
            };
            self.apply_strategy_intent(OrderIntent::Bracket(Box::new(spec)), now, mount_index);
            if ruled && qty.to_bits() != b.qty.to_bits() {
                self.tell_orders_resized(
                    mount_index,
                    &[(b.qty, qty); 3],
                    ResizedOrders::Lowered,
                    now,
                );
            }
        }
        // An order list lowers as ONE intent on the symbol it names, resolved by the submissions' one rule
        // (a list naming none, every list but `place_group`'s: the drain series on a mount with no legs,
        // the mount's own on one with legs); refused WHOLE in words (`order_list_refusal`)
        // before anything is minted or journaled. An undeclared symbol is refused as a submission's is,
        // each leg of a `place_group` hearing its id; every refusal below is heard so, one `Denied` per leg id.
        for l in ctx.order_lists.drain(..) {
            let Some(vike_model::InstrumentKey { venue: ven, symbol: symbol_name }) =
                self.resolve_intent_key(mount_index, l.symbol, symbol, venue)
            else {
                let refused = (l.symbol, l.ids.clone());
                self.deny_undeclared_symbol(mount_index, venue, refused, symbol.as_str(), now);
                continue;
            };
            // A list opens when any leg does (a ladder's entry); an exit pair of covered reduces passes.
            if let Some(stale) = hold
                && (const { OrderIntentKind::OrderList.opens_whatever_its_legs() }
                    || l.legs.as_ref().is_ok_and(|legs| {
                        legs.iter().any(|g| {
                            self.opens_on_mount(mount_index, ven, symbol_name, g.side, g.qty)
                        })
                    }))
            {
                let refusal = self.opening_hold_refusal(mount_index, stale);
                let ids = l.ids.clone();
                self.deny_legs_as(mount_index, ven, symbol_name, ids, refusal, now);
                continue;
            }
            let (list_symbol, account) = self.leg_order_target(mount_index, symbol_name);
            let spec = l.legs.map_err(|refusal| RefusalCoreDrain::ListBroken { refusal });
            let spec = spec.and_then(|legs| {
                let spec = vike_model::OrderList { venue: ven, symbol: list_symbol, legs, account };
                order_list_refusal(&spec, now, self.hot.engine.registry.sessions())
                    .map_or(Ok(spec), Err)
            });
            match spec {
                Ok(mut spec) => {
                    // The trading status judges the list WHOLE (decision 0305): one leg it refuses refuses every
                    // leg, under one refusal id, each hearing it under its id; no leg is minted.
                    let refused = {
                        let shapes: Vec<(OrderShape, vike_marketdata::Symbol)> = spec
                            .legs
                            .iter()
                            .map(|g| {
                                let (side, qty, reduce_only) = (g.side, g.qty, g.reduce_only);
                                (OrderShape::Order { side, qty, reduce_only }, symbol_name)
                            })
                            .collect();
                        let whole = const { judged_whole(OrderIntentKind::OrderList) };
                        self.status_denial(mount_index, ven, symbol_name, &shapes, whole)
                    };
                    if let Some(denial) = refused {
                        let ids = l.ids.clone();
                        self.deny_status(mount_index, ven, symbol_name, ids, denial, now);
                        continue;
                    }
                    // The warmup of its coin (`Self::warming_hold`): a list any leg of which opens waits, each leg
                    // hearing it under its id.
                    if let Some(why) = self.warming_hold(mount_index, symbol_name)
                        && (const { OrderIntentKind::OrderList.opens_whatever_its_legs() }
                            || spec.legs.iter().any(|g| {
                                self.opens_on_mount(mount_index, ven, symbol_name, g.side, g.qty)
                            }))
                    {
                        let refusal =
                            DrainRefusal::of(vike_model::RefusalOrderDenial::WarmingUp, &why);
                        let ids = l.ids.clone();
                        self.deny_legs_as(mount_index, ven, symbol_name, ids, refusal, now);
                        continue;
                    }
                    // The cap, last, judges the list WHOLE, here and now, as the simulator's `judge_group`
                    // does: every leg at its own price, linked (OCO/OUO) legs as alternatives, a held OTO child
                    // (`OrderListLeg::parent`) counting where its parent filled, since the core releases it
                    // later (`drive_contingency_on_fill`) with no judge. Refused, each leg hears it under its id. Its
                    // legs in the cap's reused buffer (`CoreCold::leverage_verb`).
                    let capped_by = if capped {
                        let mut v = self.cold.leverage_verb.borrow_mut();
                        v.reset();
                        for g in &spec.legs {
                            v.push(
                                (g.side, g.qty, g.price.or(g.trigger_price)),
                                g.parent,
                                &g.linked,
                            );
                        }
                        let legs = (0, v.legs.len());
                        self.leverage_hold(mount_index, ven, &[(symbol_name, legs)], &v.legs)
                    } else {
                        None
                    };
                    if let Some(why) = capped_by {
                        // one refusal per leg id; ONE for a list of an inherent verb, which minted none
                        let ids: Vec<Option<OrderStrategyId>> = if l.ids.is_empty() {
                            vec![None]
                        } else {
                            l.ids.iter().copied().map(Some).collect()
                        };
                        for id in ids {
                            let refusal = DrainRefusal::risk(&why);
                            self.deny_intent(mount_index, ven, symbol_name, id, refusal, now);
                        }
                        continue;
                    }
                    // The account rules, last: every leg cut by one share in one step (an OTO entry with its stop
                    // child as its stop, an OCO pair of entries by its larger leg), or the list refused whole.
                    let mut resized = Vec::new();
                    if ruled {
                        match self.account_rules_list(mount_index, ven, symbol_name, &mut spec.legs)
                        {
                            Ok(cut) => resized = cut,
                            Err(why) => {
                                let (ids, refusal) = (l.ids.clone(), DrainRefusal::risk(&why));
                                self.deny_legs_as(mount_index, ven, symbol_name, ids, refusal, now);
                                continue;
                            }
                        }
                    }
                    // Each leg's id and label ride into its ownership record (`own_order_client_id`), in leg order,
                    // which files the order client id minted for the leg under its id (`vike_model::OrderBroker::
                    // place_group` minted them in a row); a list of an inherent verb carries none.
                    let owned: Vec<(OrderStrategyId, &str)> =
                        l.ids.iter().copied().zip(l.labels.iter().map(String::as_str)).collect();
                    self.apply_strategy_intent_with_cancel_intent(
                        OrderIntent::OrderList(Box::new(spec)),
                        now,
                        mount_index,
                        OrderCancelIntent::Unspecified,
                        &owned,
                    );
                    if !resized.is_empty() {
                        self.tell_orders_resized(
                            mount_index,
                            &resized,
                            ResizedOrders::Lowered,
                            now,
                        );
                    }
                }
                Err(why) => {
                    let ids = l.ids.clone();
                    let refusal =
                        DrainRefusal::of(vike_model::RefusalOrderDenial::BrokenList, &why);
                    self.deny_legs_as(mount_index, ven, symbol_name, ids, refusal, now);
                }
            }
        }
        // A combo lowers as ONE intent on the mount's venue, routed by the mount (its one account: no account on
        // the spec, the bracket's way); refused WHOLE in the model's words before anything is minted or journaled.
        for c in ctx.combos.drain(..) {
            // the drain series' symbol, which the rule always admits (the mount's own or a declared leg's)
            let ven = self
                .resolve_intent_key(mount_index, Some(symbol), symbol, venue)
                .map_or(venue, |k| k.venue);
            // A combo counts as OPENING whatever its legs do (`OrderIntentKind::opens_whatever_its_legs`, the owner's
            // A9 of 2026-11-29: the door's and the simulator's one rule), so the hold refuses it whole: no combo of
            // reducing legs passes a stale input or a stopped mount.
            if let Some(stale) = hold
                && (const { OrderIntentKind::Combo.opens_whatever_its_legs() }
                    || c.legs.iter().any(|g| {
                        let (side, qty) = (g.side(c.side), g.qty(c.qty));
                        self.opens_on_mount(mount_index, ven, g.symbol, side, qty)
                    }))
            {
                let refusal = self.opening_hold_refusal(mount_index, stale);
                self.deny_intent(mount_index, ven, symbol, None, refusal, now);
                continue;
            }
            let spec = vike_model::OrderCombo {
                venue: ven,
                side: c.side,
                qty: c.qty,
                legs: c.legs,
                net_limit: c.net_limit,
                time_in_force: vike_model::TimeInForce::default(),
                account: None,
                // the runtime mints a strategy's combo id, as every strategy-minted order's
                order_client_id: None,
            };
            match spec.validate() {
                Ok(()) => {
                    // The trading status judges the combo WHOLE: `Halted` refuses it, and each leg is judged by
                    // its direction, the gate's own rule for a combo leg under `Reducing` (which the mount's
                    // latch needs here: no gate behind the drain sees it).
                    // A combo's legs name their symbols interned (`vike_model::OrderComboLeg::symbol`), each its key;
                    // the cap below reads them from these shapes.
                    let mut shapes = vec![(OrderShape::Combo, symbol)];
                    shapes.extend(spec.legs.iter().map(|g| {
                        let (side, qty) = (g.side(spec.side), g.qty(spec.qty));
                        let shape = OrderShape::Order { side, qty, reduce_only: false };
                        (shape, g.symbol)
                    }));
                    let whole = const { judged_whole(OrderIntentKind::Combo) };
                    if let Some(denial) =
                        self.status_denial(mount_index, ven, symbol, &shapes, whole)
                    {
                        self.deny_status(mount_index, ven, symbol, Vec::new(), denial, now);
                        continue;
                    }
                    // The warmup of each leg's coin (`Self::warming_hold`): a combo opens whatever its legs do, so one
                    // leg on a coin still warming holds it whole.
                    let warming = shapes[1..]
                        .iter()
                        .find_map(|&(_, name)| self.warming_hold(mount_index, name));
                    if let Some(why) = warming
                        && (const { OrderIntentKind::Combo.opens_whatever_its_legs() }
                            || spec.legs.iter().any(|g| {
                                let (side, qty) = (g.side(spec.side), g.qty(spec.qty));
                                self.opens_on_mount(mount_index, ven, g.symbol, side, qty)
                            }))
                    {
                        let refusal =
                            DrainRefusal::of(vike_model::RefusalOrderDenial::WarmingUp, &why);
                        self.deny_intent(mount_index, ven, symbol, None, refusal, now);
                        continue;
                    }
                    // The cap, last: the combo as ONE unit, all its legs or none, each on its own row,
                    // as the simulator's `judge_combo` judges it; its legs, one row each, in the cap's reused buffer
                    // (`CoreCold::leverage_verb`).
                    let capped_by = if capped {
                        let mut v = self.cold.leverage_verb.borrow_mut();
                        v.reset();
                        for (k, (g, &(_, name))) in spec.legs.iter().zip(&shapes[1..]).enumerate() {
                            v.push((g.side(spec.side), g.qty(spec.qty), g.limit), None, &[]);
                            v.names.push((name, (k, k + 1)));
                        }
                        let v = &*v;
                        self.leverage_hold(mount_index, ven, &v.names, &v.legs)
                    } else {
                        None
                    };
                    if let Some(why) = capped_by {
                        let refusal = DrainRefusal::risk(&why);
                        self.deny_intent(mount_index, ven, symbol, None, refusal, now);
                        continue;
                    }
                    // The account rules, last: a combo is never cut (its legs move together on their ratios), only
                    // refused when a rule would cut it.
                    if ruled && let Some(why) = self.account_rules_combo(mount_index, ven, &spec) {
                        let refusal = DrainRefusal::risk(&why);
                        self.deny_intent(mount_index, ven, symbol, None, refusal, now);
                        continue;
                    }
                    self.apply_strategy_intent(
                        OrderIntent::Combo(Box::new(spec)),
                        now,
                        mount_index,
                    );
                }
                Err(why) => {
                    let refusal = DrainRefusal::combo(&why);
                    self.deny_intent(mount_index, ven, symbol, None, refusal, now);
                }
            }
        }
        for a in ctx.modifications.drain(..) {
            // a rebalance and its CHILDREN belong to its law (the owner's ruling of 2026-11-30): refused by their id,
            // their terms kept, while the rebalance is in flight (`rebalance.rs`; one read while none is worked)
            if self.rare & RARE_WORKS_ORDERS != 0
                && !self.cold.rebalances.is_empty()
                && self.rebalance_names(mount_index, a.order)
            {
                let denial = vike_model::RefusalOrderDenial::RebalanceChild;
                self.deny_modify_by_id(mount_index, venue, symbol.as_str(), a.order, denial, now);
                continue;
            }
            // the order the id names: by `(mount, id)`, two numbers (`order_facts.rs`'s id index)
            let filed = self.hot.orders.id_order(mount_index, a.order);
            // a history core's plain order is modified by its number (`hot/numbered.rs`), past the latch and the
            // cap, which judge it by text below
            let latched = const {
                matches!(OrderIntentKind::Modify.status_judged(), OrderIntentStatus::LatchOnly)
            } && self.latch_refuses_modify(mount_index).is_some();
            if !latched
                && !capped
                && !ruled
                && filed.is_some_and(|order| {
                    self.modify_by_number(order, (a.new_qty, a.new_price, a.new_trigger_price), now)
                })
            {
                continue;
            }
            let named = filed
                .and_then(|filed| Some((filed, self.hot.orders.name(filed)?)))
                .filter(|(filed, _)| !self.modify_names_no_order(self.key_of_leg(*filed)));
            let Some((filed, order_client_id)) = named.map(|(filed, id)| (filed, id.into_owned()))
            else {
                self.deny_modify_of_no_order(mount_index, venue, symbol.as_str(), a.order, now);
                continue;
            };
            // The mount's budget latch, which no gate behind the drain sees, refuses every modify, and the restart
            // window one that grows its order past a close or names a restored order no pass adopted yet
            // ([`Self::wait_refuses_modify`]); the order keeps its terms, the ring says why and the mount's denial
            // log says it once a key and window (`OrderIntentKind::status_judged`'s `LatchOnly`).
            let latch =
                self.latch_refuses_modify(mount_index).filter(|_| {
                    const {
                        matches!(
                            OrderIntentKind::Modify.status_judged(),
                            OrderIntentStatus::LatchOnly
                        )
                    }
                });
            // a restored order no pass adopted yet is in no table the tell below finds: heard by the modify's id
            if latch.is_none() && self.modify_of_unadopted_restore(filed) {
                let denial = vike_model::RefusalOrderDenial::AwaitingFirstBalance;
                self.deny_modify_by_id(mount_index, venue, symbol.as_str(), a.order, denial, now);
                continue;
            }
            if let Some(denial) = latch.or_else(|| self.wait_refuses_modify(filed, a.new_qty)) {
                let (order, refusal) =
                    (order_client_id.clone(), RefusalExecutionRisk::Plain { denial });
                self.say_strategy_drive(NoteCoreStrategyDrive::ModifyRefused { order, refusal });
                let error = vike_errors::NestedError::new(denial.error_code());
                self.log_strategy_denial(
                    (mount_index, true, DenialStage::Drain),
                    Some(denial),
                    (&order_client_id, Some(&error.written()), &denial),
                    now,
                );
                // ...and the mount hears `ModifyDenied` (decision 0305, verdict 7)
                let kind = vike_model::OrderEventKind::ModifyDenied { error, denial };
                self.tell_modify_refused(self.key_of_leg(filed), kind);
                continue;
            }
            // The cap judges the modify as its whole unit at its new terms beside the mount's other resting orders
            // (`Self::modify_leverage_hold`), so no top-up and no exit grown in steps ratchets past it; refused,
            // the order keeps its terms, the ring says why (the simulator's seam modify records it in `dropped`)
            // and the mount hears `ModifyDenied`.
            let terms = (a.new_qty, a.new_price, a.new_trigger_price);
            if capped && let Some(why) = self.modify_leverage_hold(mount_index, filed, terms) {
                // the cap's own error, figures and all, as the drain tells a submit it refuses
                // (`DrainRefusal::risk`); the simulator's seam modify sends the same
                let (denial, error) = (why.denial(), vike_errors::NestedError::new(why.code()));
                let order = order_client_id.clone();
                self.say_strategy_drive(NoteCoreStrategyDrive::ModifyRefused {
                    order,
                    refusal: why,
                });
                let kind = vike_model::OrderEventKind::ModifyDenied { error, denial };
                self.tell_modify_refused(self.key_of_leg(filed), kind);
                continue;
            }
            // The account rules judge a modify that GROWS an opening order by the open-risk ceiling alone (the drawdown
            // cut is for new orders): its growth cut to the room left, or refused with the order kept as it was.
            let mut new_qty = a.new_qty;
            if ruled && let Some(asked) = a.new_qty {
                match self.account_rules_modify(mount_index, filed, asked) {
                    Ok(cut) => new_qty = Some(cut),
                    Err(why) => {
                        let (denial, error) =
                            (why.denial(), vike_errors::NestedError::new(why.code()));
                        let order = order_client_id.clone();
                        self.say_strategy_drive(NoteCoreStrategyDrive::ModifyRefused {
                            order,
                            refusal: why,
                        });
                        let kind = vike_model::OrderEventKind::ModifyDenied { error, denial };
                        self.tell_modify_refused(self.key_of_leg(filed), kind);
                        continue;
                    }
                }
            }
            self.apply_strategy_intent(
                OrderIntent::Modify {
                    order_client_id: self.key_of_leg(filed),
                    new_qty,
                    new_price: a.new_price,
                    new_trigger_price: a.new_trigger_price,
                },
                now,
                mount_index,
            );
            if let (Some(asked), Some(sent)) = (a.new_qty, new_qty)
                && ruled
                && sent.to_bits() != asked.to_bits()
            {
                self.tell_orders_resized(
                    mount_index,
                    &[(asked, sent)],
                    ResizedOrders::Held(filed),
                    now,
                );
            }
        }
        for order in ctx.cancels.drain(..) {
            // the strategy's cancel of its REBALANCE's own id, or of one of its children's, ends it (`rebalance.rs`):
            // one read while none is worked
            if self.rare & RARE_WORKS_ORDERS != 0
                && !self.cold.rebalances.is_empty()
                && self.cancel_ends_rebalance(mount_index, order)
            {
                continue;
            }
            // the order the id names (an ended one names none: a no-op); a history core's plain order is cancelled by
            // its number (`hot/numbered.rs`), ROUTINE as below
            let filed = self.hot.orders.id_order(mount_index, order);
            if filed.is_some_and(|o| self.cancel_by_number(o, OrderCancelIntent::Routine)) {
                continue;
            }
            if let Some(o) = filed.filter(|&o| self.hot.orders.get(o).is_some()) {
                // ROUTINE, and this is the ONE site in the runtime where that is genuinely known:
                // `OrderBroker::cancel` pulls ONE of a strategy's own quotes, which is
                // ladder churn by construction — a maker suppressing a side, or the cancel half of
                // a requote it is about to re-place. A venue metering its cancels may hold this
                // back under pressure (it comes back as a NON-terminal cancel-reject and the
                // strategy re-offers on its next tick), which is exactly the churn a flatten
                // reserve is protected FROM.
                //
                // ⚠ `LiveBrokerState::mass_cancel()` is NOT classified with it, further down: "pull ALL my
                // quotes" is the adverse-selection hammer, it is not retried on a shed, and it
                // stays at the flatten-safe default.
                self.apply_strategy_intent_with_cancel_intent(
                    OrderIntent::Cancel(self.key_of_leg(o)),
                    now,
                    mount_index,
                    OrderCancelIntent::Routine,
                    &[],
                );
            }
        }
        for c in ctx.order_emulation_arms.drain(..) {
            let Some(vike_model::InstrumentKey { venue: cond_ven, symbol: cond_symbol }) =
                self.resolve_intent_key(mount_index, c.symbol, symbol, venue)
            else {
                self.deny_undeclared_symbol(
                    mount_index,
                    venue,
                    (c.symbol, Vec::new()),
                    symbol.as_str(),
                    now,
                );
                continue;
            };
            // A leg named by its account arms on that account and fires there (decision 0293).
            let (arm_symbol, account) = self.leg_order_target(mount_index, cond_symbol);
            if let Some(stale) = hold
                && (const { OrderIntentKind::ArmConditional.opens_whatever_its_legs() }
                    || self.opens_on_mount(mount_index, cond_ven, cond_symbol, c.side, c.qty))
            {
                let refusal = self.opening_hold_refusal(mount_index, stale);
                self.deny_intent(mount_index, cond_ven, cond_symbol, None, refusal, now);
                continue;
            }
            // A trailing arm (`submit_trailing`, `submit_trailing_limit`) is judged by the doors' terms rule: a
            // trail not above zero (or no finite number) or a negative offset is refused in the rule's words
            // (`denied_orders`, the ring; an arm minted no id, so no order event), before anything is armed or
            // journaled.
            if c.trail.is_some() {
                let kind = if c.limit_offset.is_some() {
                    vike_model::OrderType::TrailingLimit
                } else {
                    vike_model::OrderType::Trailing
                };
                if let Some(why) = vike_model::order_terms_refusal(
                    &kind,
                    None,
                    None,
                    c.trail,
                    c.limit_offset,
                    None,
                    None,
                ) {
                    let refusal = DrainRefusal::terms(&why);
                    self.deny_intent(mount_index, cond_ven, cond_symbol, None, refusal, now);
                    continue;
                }
            }
            // The trading status: the gate judges an arm at its fire, so here only what that gate cannot see
            // (an account with no running engine, the mount's latch).
            let shape = OrderShape::Order { side: c.side, qty: c.qty, reduce_only: false };
            let legs = [(shape, cond_symbol)];
            let whole = const { judged_whole(OrderIntentKind::ArmConditional) };
            if let Some(denial) =
                self.status_denial(mount_index, cond_ven, cond_symbol, &legs, whole)
            {
                self.deny_status(mount_index, cond_ven, cond_symbol, Vec::new(), denial, now);
                continue;
            }
            // The warmup of its coin (`Self::warming_hold`), judged at the arm as the account rules are.
            if let Some(why) = self.warming_hold(mount_index, cond_symbol)
                && (const { OrderIntentKind::ArmConditional.opens_whatever_its_legs() }
                    || self.opens_on_mount(mount_index, cond_ven, cond_symbol, c.side, c.qty))
            {
                let refusal = DrainRefusal::of(vike_model::RefusalOrderDenial::WarmingUp, &why);
                self.deny_intent(mount_index, cond_ven, cond_symbol, None, refusal, now);
                continue;
            }
            // The cap, last.
            let legs = one_leg(c.side, c.qty, c.price);
            let row = [(cond_symbol, (0, 1))];
            if capped && let Some(why) = self.leverage_hold(mount_index, cond_ven, &row, &legs) {
                let refusal = DrainRefusal::risk(&why);
                self.deny_intent(mount_index, cond_ven, cond_symbol, None, refusal, now);
                continue;
            }
            // The account rules, after it: judged once, at the arm, on what it would open where it fires; its fire is
            // not judged again (the owner's В13).
            let mut qty = c.qty;
            if ruled {
                let arm = (c.side, c.qty, c.price);
                match self.account_rules_order(mount_index, cond_ven, cond_symbol, arm, None) {
                    Ok(cut) => qty = cut,
                    Err(why) => {
                        let refusal = DrainRefusal::risk(&why);
                        self.deny_intent(mount_index, cond_ven, cond_symbol, None, refusal, now);
                        continue;
                    }
                }
                if qty.to_bits() != c.qty.to_bits() {
                    // an arm mints no order and no id: the note and the count say it
                    self.tell_orders_resized(
                        mount_index,
                        &[(c.qty, qty)],
                        ResizedOrders::None,
                        now,
                    );
                }
            }
            // `LiveBrokerState::submit_trailing_limit`'s offset makes the arm a trailing-limit, stated in
            // its `kind_terms` (the legacy fields `None`); every other verb arms a stop or trailing stop
            // on the legacy fields.
            let kind_terms = c.limit_offset.map(|offset| {
                Box::new(vike_model::ConditionalKindTerms {
                    kind: vike_model::OrderType::TrailingLimit,
                    price: None,
                    trail: c.trail,
                    extreme: None,
                    limit: None,
                    limit_offset: Some(offset),
                    activation: None,
                    trail_percent: None,
                    adjust: None,
                })
            });
            let legacy = kind_terms.is_none();
            self.apply_strategy_intent(
                OrderIntent::ArmConditional(ConditionalIntent {
                    venue: cond_ven,
                    symbol: arm_symbol,
                    side: c.side,
                    qty,
                    price: c.price.filter(|_| legacy),
                    trail: c.trail.filter(|_| legacy),
                    // strategies arm on the default (Last) lane: the strategy's order seam
                    // exposes no trigger-source verb
                    trigger_by: None,
                    kind_terms,
                    account,
                }),
                now,
                mount_index,
            );
        }
        if *ctx.mass_cancel {
            // ⚠ The MOUNT's series, NEVER the drain's (the drain series is the dispatching one: a leg's
            // bar, the fill's or the order's pair).
            //
            // `LiveBrokerState::mass_cancel` is documented as "cancel ALL of THIS ENGINE's live orders", and
            // `cold/exit.rs`'s `(Some(v), symbol_name)` arm makes the VENUE load-bearing: it resolves that
            // venue's engine and calls `Engine::mass_cancel_with_intent` on the whole
            // thing, using the symbol only to scope held exits and conditional books (on this
            // `EngineRoute::Mount` lane; an OPERATOR's named symbol also narrows the registry
            // cancel, `lower_mass_cancel`). So the venue stamped here decides which book gets pulled.
            //
            // `drain_broker`'s `venue`/`symbol` are the DRAIN SERIES, which its own doc says are not
            // the mount's: the fill and order-event lanes dispatch the FILL's `(venue, symbol)`. A
            // maker that calls `mass_cancel()` from inside `on_fill` — the canonical use, pulling
            // quotes on adverse selection — would pull quotes on whichever venue the fill arrived
            // from: on a cross-venue mount routinely the HEDGE venue, its own quotes left live at the
            // maker venue while an unrelated book was cleared.
            //
            // A single-symbol mount's drain series IS its own on every lane (`resolve_intent_key`
            // admits no other symbol for it). The `map_or` fallback covers a
            // transiently-taken mount slot, which no call site can reach.
            let (mc_venue, mc_symbol) = self.hot.mounts[mount_index]
                .as_ref()
                .map_or((venue, symbol.as_str()), |m| (m.venue, m.symbol.as_str()));
            self.apply_strategy_intent(
                OrderIntent::MassCancel {
                    venue: Some(mc_venue),
                    symbol: Some(mc_symbol.into()),
                    account: None,
                },
                now,
                mount_index,
            );
        }
        if let Some(outer) = outer_freed {
            // this drain's, kept with its room for the next (`note_leverage_freed`)
            self.cold.leverage_freed_spare =
                std::mem::replace(&mut self.cold.leverage_freed, outer);
        }
        self.hot.dirty = true;
    }

    /// **What the callback `ctx` frees of mount `mount_index`'s resting orders** before its opening verbs meet the
    /// leverage cap (the owner's В2), noted in [`CoreCold::leverage_freed`] for [`Self::leverage_resting`]: the order
    /// each cancel names (its held children go with it there), a mass cancel, and the order each size-only modify
    /// names with its new size (a grow shrinks nothing: the gather takes the smaller). A modify that names a price is
    /// judged itself and may be refused, so it frees nothing ahead. By the mount's ids, typed. Hands back what was
    /// noted before, for the caller to put back. Cold: a capped mount's general drain that buffered past its submissions.
    ///
    /// How often: once per general drain of a capped mount whose hook buffered a cancel, a modify or a mass cancel.
    #[cold]
    #[inline(never)]
    fn note_leverage_freed(&mut self, ctx: &LiveBrokerState, mount_index: usize) -> LeverageFreed {
        // the last drain's, emptied, its room kept: nothing allocated once warm
        let mut freed = std::mem::take(&mut self.cold.leverage_freed_spare);
        freed.cancelled.clear();
        freed.shrunk.clear();
        (freed.mount, freed.mass) = (Some(mount_index), *ctx.mass_cancel);
        for &id in ctx.cancels.iter() {
            if let Some(order) = self.hot.orders.id_order(mount_index, id) {
                freed.cancelled.push(self.key_of_leg(order));
            }
        }
        for a in ctx.modifications.iter() {
            let (Some(size), None, None) = (a.new_qty, a.new_price, a.new_trigger_price) else {
                continue;
            };
            if let Some(order) = self.hot.orders.id_order(mount_index, a.order) {
                freed.shrunk.push((self.key_of_leg(order), size));
            }
        }
        std::mem::replace(&mut self.cold.leverage_freed, freed)
    }

    /// A mount's id counter was written by something other than its own bar-step broker: every step broker takes its
    /// slot's again before its next step ([`CoreHot::mount_trading_gen`]).
    ///
    /// How often: once per lent hook broker whose return minted an id while its slot's step broker was out or not made
    /// yet, and once per other writer of a mount's id counter (a rebalance, a mount's re-tune); never per bar.
    #[inline]
    pub(crate) fn order_ids_moved(&mut self) {
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
    }

    /// Journal a mounted strategy's ALREADY-RESOLVED order intent write-ahead of `apply_intent`
    /// ([`Self::journal_strategy_intent_then`], portfolio-observer PR-5 T2) — the `drain_broker` boundary's twin of
    /// `dispatch()`'s `Command` gate: same idiom, journal BEFORE the fold that mints order client ids; a core with no
    /// journal writes nothing ahead. `intent` is journaled AFTER the
    /// id→order client id resolution `drain_broker`'s modify/cancel call sites already did, so replay never
    /// needs the strategy's ids — it re-applies the same resolved `OrderIntent` a
    /// `Command::Order` `Command` would carry. `journaled_since_snap` is bumped there too — the SAME
    /// field `dispatch()`'s tail cadence check reads — so a strategy-heavy session still
    /// feeds the `snapshot_every` cadence; the actual `write_snap` call fires at the next journaled
    /// (Event/Command/Watchdog) dispatch, since `drain_broker` itself runs from within a
    /// BarClose/Quote/Trade/Book fold that is not in that `journaled` match arm — the counter is
    /// not lost, just possibly observed one dispatch later.
    ///
    /// ⚠ Visible to the runtime's white-box tests only: lowering through here SKIPS `drain_broker`'s
    /// readiness, latch and undeclared-symbol gates, so no production caller outside the drain
    /// may use it.
    ///
    /// How often: once per verb past the submissions the general drain lowers (a bracket, a combo, a modify, an arm, a
    /// mass cancel), and in the white-box tests.
    pub(in crate::runtime) fn apply_strategy_intent(
        &mut self,
        intent: OrderIntent,
        now: i64,
        mount_index: usize,
    ) -> Vec<OrderClientId> {
        self.apply_strategy_intent_with_cancel_intent(
            intent,
            now,
            mount_index,
            OrderCancelIntent::Unspecified,
            &[],
        )
    }

    /// [`Self::apply_strategy_intent`], classifying every cancel it lowers (see [`OrderCancelIntent`]).
    /// The classification reaches the venue and is journaled NOWHERE — see
    /// [`Self::apply_intent_with_cancel_intent`] for why it rides beside the [`OrderIntent`] rather
    /// than inside it, and why that keeps the write-ahead record's shape unchanged.
    ///
    /// A core with no journal (a history run's) writes nothing ahead and holds no denial candidate, so the lowering
    /// is the whole of it, entered straight from the caller; a journaling core's write-ahead is
    /// [`Self::apply_journaled_strategy_intent`], out of line.
    ///
    /// How often: once per verb the general drain lowers and per submission that is not PLAIN the late judges lower;
    /// never for a submission the fast path lowers.
    #[inline]
    pub(crate) fn apply_strategy_intent_with_cancel_intent(
        &mut self,
        intent: OrderIntent,
        now: i64,
        mount_index: usize,
        cancel_intent: OrderCancelIntent,
        owned: &[(OrderStrategyId, &str)],
    ) -> Vec<OrderClientId> {
        if self.rare & RARE_JOURNAL != 0 {
            return self.apply_journaled_strategy_intent::<false, false>(
                intent,
                now,
                mount_index,
                cancel_intent,
                owned,
            );
        }
        // The drain's typed names (and the denial markers, which nothing sets without a journal) are cleared however
        // the lowering ends, a panic's unwind included (`denial_streaks.rs`'s `DenialMarks`).
        let mut marks = crate::runtime::denial_streaks::DenialMarks(self);
        marks.lower_strategy_intent(intent, now, mount_index, cancel_intent, owned)
    }

    /// [`Self::apply_strategy_intent_with_cancel_intent`] on a core that journals: the write-ahead `StrategySubmit`
    /// (a submit of a key the gate denied before held until its verdict), then the lowering.
    ///
    /// `PLAIN`: a fast path's PLAIN submit. [`Self::lower_drained_submit`]'s on a core that journals, and the late
    /// judges' ([`Self::drain_submission_late`]) on any core: entered here, out of line, so that
    /// `lower_drained_submit` keeps its one caller and stays in line there (called from the late judges too, it cost
    /// every fast-path order 18 instructions: `market` +1.80 a bar, `core` +0.93; perf, the latency box, 2026-12-25). The
    /// write-ahead is the same, and none where nothing journals ([`Self::journal_strategy_intent_then`] asks); the
    /// lowering is the dispatcher's submit arm with the plain lowering (`lower_submit_as`'s `PLAIN`) in its place, as
    /// [`Self::lower_told_intent`] puts the told one there: the copy `lower_drained_submit` takes on the same core,
    /// `DRAINED` where nothing journals. `REDUCE_ONLY`: the PLAIN submit's reduce-only flag, its caller's word (`false`
    /// with `PLAIN` off), handed to that lowering.
    ///
    /// How often: once per strategy lowering on a core that journals (a live node), and once per PLAIN submission the
    /// late judges lower on any core; never on a history core's fast path.
    #[inline(never)]
    pub(in crate::runtime) fn apply_journaled_strategy_intent<
        const PLAIN: bool,
        const REDUCE_ONLY: bool,
    >(
        &mut self,
        intent: OrderIntent,
        now: i64,
        mount_index: usize,
        cancel_intent: OrderCancelIntent,
        owned: &[(OrderStrategyId, &str)],
    ) -> Vec<OrderClientId> {
        self.journal_strategy_intent_then(intent, now, mount_index, |core, intent| {
            if PLAIN {
                let route = core.strategy_route(mount_index, &intent);
                let names_account = intent_names_an_account(&intent);
                let OrderIntent::Submit(req) = intent else { return Vec::new() };
                core.lower_strategy_with(mount_index, owned, names_account, |core| {
                    // the late judges' row on a core that journals nothing: drained as the fast path's is
                    if core.rare & RARE_JOURNAL == 0 {
                        core.lower_submit_as::<true, false, true, REDUCE_ONLY>(req, now, route)
                    } else {
                        core.lower_submit_as::<false, false, true, REDUCE_ONLY>(req, now, route)
                    }
                })
            } else {
                core.lower_strategy_intent(intent, now, mount_index, cancel_intent, owned)
            }
        })
    }

    /// [`Self::apply_journaled_strategy_intent`]'s body, `lower` the lowering after the write-ahead: that one's
    /// [`Self::lower_strategy_intent`], or the told lane's (`lower_told_submit`).
    ///
    /// How often: once per strategy lowering on a core that journals (a live node) and per told submit.
    #[inline]
    fn journal_strategy_intent_then(
        &mut self,
        intent: OrderIntent,
        now: i64,
        mount_index: usize,
        lower: impl FnOnce(&mut Self, OrderIntent) -> Vec<OrderClientId>,
    ) -> Vec<OrderClientId> {
        // A `Modify` the core will act on in no way is lowered and NOT journaled (`Self::modify_is_inert`, decision
        // 0127 amended 2026-11-19): a replay re-applying it would change nothing. Every other intent is journaled.
        let journaled = self.rare & RARE_JOURNAL != 0 && !self.journal_skips(&intent, mount_index);
        // The engine this mount lowers onto, named on the record so a replay can lower it onto the same
        // one (`Command::OrderOn`); `None` on a core the payload's venue can tell apart (and no journal).
        let rk = if journaled {
            let engine_index = match self.strategy_route(mount_index, &intent) {
                EngineRoute::Engine(i) => i,
                _ => self.mount_engine(mount_index),
            };
            self.journal_replay_route_key(engine_index)
        } else {
            None
        };
        // The denial markers `begin_denial_candidate` sets are cleared however this lowering ends, a panic's unwind
        // included (`denial_streaks.rs`'s `DenialMarks`).
        let mut marks = crate::runtime::denial_streaks::DenialMarks(self);
        let core = &mut *marks;
        if journaled {
            // A submit of a key the gate denied before is HELD until its verdict (`denial_streaks.rs`).
            core.begin_denial_candidate(mount_index, &intent);
        }
        if journaled && let Some(journal) = core.cold.journal.get_mut() {
            let mid = core.hot.mount_ids.slot(mount_index);
            // a HELD record counts toward the cadence when it is framed (`frame_held_submits`), never when dropped
            let held = journal.deferred_submits().is_some();
            journal.append_strategy_submit(now, mid, &intent, rk).expect("journal append");
            core.cold.journaled_since_snap += u64::from(!held);
        }
        let order_client_ids = lower(core, intent);
        if journaled {
            core.end_denial_candidate();
        }
        order_client_ids
    }

    /// Whether [`Self::apply_strategy_intent_with_cancel_intent`] leaves `intent` out of the journal: an inert
    /// `Modify` (`Self::modify_is_inert`), or a mass-cancel of a mount whose account did not start, which acts on
    /// nothing (`cold/exit.rs`'s `lower_mass_cancel`: the placeholder holds no order, and no core-held one is
    /// cleared). A white-box test's `journal_every_modify` keeps every Modify, which is the journal before the
    /// 2026-11-19 amendment, for the equivalence proof.
    ///
    /// How often: once per strategy lowering on a core that journals (a live node); never on a history core.
    fn journal_skips(&self, intent: &OrderIntent, mount_index: usize) -> bool {
        if matches!(intent, OrderIntent::MassCancel { .. })
            && self.is_placeholder(self.mount_engine(mount_index))
        {
            return true;
        }
        #[cfg(test)]
        if self.cold.journal_every_modify {
            return false;
        }
        self.modify_is_inert(intent)
    }

    /// [`Self::apply_strategy_intent_with_cancel_intent`] WITHOUT its write-ahead `StrategySubmit`: the
    /// lowering and the attribution alone. For an order a replay places off records it already re-applies
    /// (a cancel-then-new replacement: the Modify, or the replacement's own `MintedSubmit`; `apply/modify.rs`), where
    /// a re-applied record of its own would place it twice; the mint's `MintedSubmit` journals it.
    ///
    /// `owned` is what each order the lowering mints is owned under, in mint order (decision 0313): the id its placing
    /// verb returned and its label, one for a place, one per leg for a `place_group`, none for anything else. A single
    /// one is [`CoreHot::placing_id`] for the lowering, so an arm it becomes files what it later fires under it.
    ///
    /// How often: once per verb the general drain lowers on a core with no journal, per lowering a journaling core
    /// writes ahead of, and per cancel-then-new replacement and emulated step.
    pub(crate) fn lower_strategy_intent(
        &mut self,
        intent: OrderIntent,
        now: i64,
        mount_index: usize,
        cancel_intent: OrderCancelIntent,
        owned: &[(OrderStrategyId, &str)],
    ) -> Vec<OrderClientId> {
        // ⚠ ROUTED BY THE MOUNT, not by the intent's venue string. This is the one choke point every
        // strategy-minted intent lowers through, so it is the one place the mount's declared
        // ACCOUNT can be turned into an engine — and turning it into one HERE is what makes a
        // misroute unwritable rather than merely untested: there is no venue string anywhere
        // downstream that could name the wrong account, because the account never becomes a string.
        // `EngineRoute::Mount` still defers to the payload for a leg declared on a FOREIGN venue;
        // see that enum. A leg on ANOTHER account of the mount's own venue lowers onto that account's
        // engine ([`Self::strategy_route`], decision 0293).
        let route = self.strategy_route(mount_index, &intent);
        let names_account = intent_names_an_account(&intent);
        self.lower_strategy_with(mount_index, owned, names_account, |core| {
            core.apply_intent_routed(intent, now, cancel_intent, route)
        })
    }

    /// [`Self::lower_strategy_with`]'s filing of what mount `mount_index`'s lowering placed ([`CoreHot::last_lowered`]),
    /// by number, under a `fill = "close"` bar step's hold of that mount ([`CoreCold::closing_ids`]; the caller tested
    /// [`RARE_CLOSING_IDS`]).
    ///
    /// How often: once per strategy lowering while a `fill = "close"` bar step holds its mount (`RARE_CLOSING_IDS`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn file_closing_ids(&mut self, mount_index: usize) {
        if let Some((closing, ids)) = self.cold.closing_ids.get_mut()
            && *closing == mount_index
        {
            ids.extend(self.hot.last_lowered.iter().flatten());
        }
    }

    /// The mount that MINTED the order numbered `order` — the EXACT strategy-callback routing key for a fill or an
    /// order event (multi-mount correctness, bug B).
    ///
    /// The order's mount (`CoreOrders::mount`) is filed at [`Self::lower_strategy_with`], the one choke point where a
    /// mount's buffered intent lowers into `apply_intent`, so it records precisely which
    /// mount owns each server-minted order client id. A FIRST-MATCH scan over
    /// `(venue, symbol)` is no routing key once two mounts share a symbol: only
    /// the first would receive `on_fill`/`on_order_event`, and the second would never hear about
    /// its own orders.
    ///
    /// `None` means "no mount minted this order client id" — a manual operator ticket, a margin-call
    /// liquidation, a reconcile-synthesised or adopted order, a settlement — or that the minting mount
    /// is gone (unmounted: its order's facts outlive the slot) or its slot is transiently taken
    /// (mid another hook dispatch, which no call site reaches). Callers then deliver to NO mount
    /// (decision 0116: an event no mount caused is not a strategy's to answer); there is no
    /// `(venue, symbol)` fallback and no sole-mount exception.
    /// By the order's number: no order id's text is read.
    ///
    /// How often: once per restored order and per contingency release, and in a debug build's assertion per order
    /// event; never per order event in a release build.
    #[inline]
    pub(crate) fn mount_for_order(&self, order: Option<OrderCoreId>) -> Option<usize> {
        let index = self.hot.orders.mount(order?)?;
        self.hot.mounts.get(index).and_then(|slot| slot.as_ref()).map(|_| index)
    }

    /// **The mount that minted a FILL's order**, a tombstone's included: its order's facts (`CoreOrders::mount`), else,
    /// for an order whose entry was retired (`ORDER_CLIENT_ID_PRUNE_LINGER_MS` after its terminal) or that ended before this
    /// process started, the one LIVE mount whose `Mount::order_client_id_code` its v2 strategy id names, when the id is
    /// OURS: the rule the boot restore books such an order's late tail fill by (`crates/vike-core/src/replay/boot/from_snapshot.rs`'s
    /// `restore_from`, through `crates/vike-core/src/replay/refold.rs`'s `mount_by_code`). The fill lane's one lookup
    /// ([`Self::dispatch_applied_fills`]), so its ledger and its delivery read one answer. A late fill is the one late
    /// word that matters: the FSM drops a lifecycle event of an order that has ended, an `Account` folds a fill whatever.
    /// How often: never on a bench row; once a fill whose order's facts name no mount (an order whose entry was
    /// retired, an operator order).
    #[cold]
    #[inline(never)]
    pub(crate) fn mount_of_fill(
        &self,
        order: Option<OrderCoreId>,
        order_client_id: &OrderIdKey,
    ) -> Option<usize> {
        match order.and_then(|o| self.hot.orders.mount(o)) {
            Some(index) => Some(index),
            None => self.mount_by_strategy_code(*order_client_id),
        }
    }

    /// The refusal of an opening order `hold` refuses, its words and its typed denial (decision 0305: every drain
    /// refusal is typed), built only for an order it refuses: the ONE answer every arm of the drain gives.
    ///
    /// How often: once per opening verb refused because its mount's opening orders are held (a stale input, a stopped
    /// mount, a held step).
    #[cold]
    pub(in crate::runtime) fn opening_hold_refusal(
        &self,
        mount_index: usize,
        hold: OpeningHold,
    ) -> DrainRefusal {
        match hold {
            OpeningHold::Stale(stale) => DrainRefusal::of(
                vike_model::RefusalOrderDenial::InputHold,
                &self.input_stale_refusal(mount_index, stale),
            ),
            OpeningHold::Stopped => DrainRefusal::risk(&RefusalExecutionRisk::MountStopped),
            // the denial lane of an input's hold: what the decision reads is not all there (no new journal tag)
            OpeningHold::Awaiting => DrainRefusal::of(
                vike_model::RefusalOrderDenial::InputHold,
                &RefusalCoreDrain::StepAwaiting { close: self.held_step_close(mount_index) },
            ),
        }
    }

    /// **[`CoreCold::mount_warmups`] as the mounts now stand** (the owner's «B-1 - do» of 2026-11-26: a coin trades only
    /// after its OWN `warmup` bars, each leg its own count): each slot's strategy's warmup (`Strategy::warmup`, asked
    /// here as the mount change asks its other static facts, `order_and_fill_hearing`), kept while some declared leg of
    /// its set has closed no more bars than it, else `0`; then the late judges' flag ([`Self::refresh_drains_late`]).
    /// The mount's own series is not counted here: its warmup is the step's own gate (`bar_step_call!`, the tick lane's).
    /// The legs are read in place (the row [`Self::set_series_of`] would copy, past its own series), so a slot that
    /// declared none costs no copy and asks no warmup (a copy a slot cost an assembly of 100 such mounts about 22,000
    /// instructions, callgrind of `folio-core 10000 100 --idle`, 2026-12-28).
    ///
    /// How often: once at the core's assembly and once per mount change (`rebuild_mount_numbers`); never on the fold.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn rebuild_mount_warmups(&mut self) {
        let warmups = (0..self.hot.mounts.len())
            .map(|slot| {
                let row = self.cold.mount_view_series.get(slot);
                let legs = row.and_then(|row| row.get(1..)).unwrap_or_default();
                if legs.is_empty() {
                    return 0;
                }
                let warmup = self.hot.mounts[slot].as_ref().map_or(0, |m| m.strategy.warmup());
                let warm = legs.iter().all(|&id| self.bars_closed(id) > warmup);
                if warm { 0 } else { warmup }
            })
            .collect();
        self.cold.mount_warmups = warmups;
        self.refresh_drains_late();
    }

    /// **Whether mount `slot`'s verb on `symbol` waits for its leg's warmup** (the owner's «B-1 - do» of 2026-11-26: a
    /// coin trades only after its OWN `warmup` bars): one read of the slot's row of [`CoreCold::mount_warmups`], `0` for
    /// every slot whose legs are past its warmup (and for one that declared none), and [`Self::warming_refusal`] behind
    /// it. Its caller refuses the verb only where it opens (`opens_on_mount`, or a kind that opens whatever its legs
    /// do), as an opening hold refuses it: a covered reduce, a cancel and a modify pass.
    ///
    /// How often: once per verb the drain's late judges (`RARE_DRAINS_LATE`) or its general drain judge; never on a
    /// core whose drains take neither.
    #[inline]
    pub(in crate::runtime) fn warming_hold(
        &mut self,
        slot: usize,
        symbol: vike_marketdata::Symbol,
    ) -> Option<RefusalCoreDrain> {
        if self.cold.mount_warmups.get(slot).is_none_or(|&w| w == 0) {
            return None;
        }
        self.warming_refusal(slot, symbol)
    }

    /// **Why mount `slot`'s verb on `symbol` waits for its leg's warmup**, or `None` ([`Self::warming_hold`]'s body):
    /// `symbol` is the drain's resolved key (a declared leg's name, a combo leg's symbol), and its series in the slot's
    /// set ([`Self::set_series_of`]: its own, then each leg as declared) must have closed MORE bars than the warmup the
    /// slot still waits on, the bar step's own gate (`index >= warmup`, `bar_step_call!`) asked of that leg. The same
    /// law in a backtest and live, as the drain is one. The mount's own symbol, and a symbol the set does not hold (no
    /// resolve answers one), wait for nothing here. The drain that finds every leg warm clears the slot for good, and the
    /// late judges' flag with the last slot ([`Self::refresh_drains_late`]).
    ///
    /// How often: once per verb of a slot that still waits on its warmup; once more, the drain that clears it.
    #[cold]
    #[inline(never)]
    fn warming_refusal(
        &mut self,
        slot: usize,
        symbol: vike_marketdata::Symbol,
    ) -> Option<RefusalCoreDrain> {
        let warmup = self.cold.mount_warmups.get(slot).copied().filter(|&w| w > 0)?;
        let set = self.set_series_of(slot);
        if set.iter().skip(1).all(|&id| self.bars_closed(id) > warmup) {
            self.cold.mount_warmups[slot] = 0;
            self.refresh_drains_late();
            return None;
        }
        // its place in the set's row: each declared leg by its name after the mount's own, which is the step's to gate
        self.hot.mounts.get(slot)?.as_ref()?;
        if self.cold.mount_vs.get(slot)?.symbol == symbol {
            return None;
        }
        let legs = self.hot.mount_symbols.get(slot)?;
        let by_name = legs.iter().position(|l| l.name_key == symbol);
        let place = 1 + by_name.or_else(|| legs.iter().position(|l| l.symbol_key == symbol))?;
        let bars = self.bars_closed(*set.get(place)?);
        (bars <= warmup).then_some(RefusalCoreDrain::WarmingUp { symbol, bars, warmup })
    }

    /// How many bars series `id` has closed, `0` for one not filed (`None`).
    ///
    /// How often: once per leg of a set [`Self::rebuild_mount_warmups`] and [`Self::warming_refusal`] read.
    fn bars_closed(&self, id: Option<usize>) -> usize {
        id.and_then(|id| self.hot.bars.get_index(id)).map_or(0, |(_, s)| s.closed.as_slice().len())
    }

    /// [`Self::mount_of_fill`]'s answer for an order without an entry, keyed `key`: its source and strategy code are
    /// its session row's labels, read with no text (`OrderSessions::shape_of`; a foreign key's text is its sender's own,
    /// kept verbatim, and read for a v2 form the split did not take).
    ///
    /// How often: once per fill whose order's facts name no mount ([`Self::mount_of_fill`]'s fallback).
    #[cold]
    #[inline(never)]
    fn mount_by_strategy_code(&self, key: OrderIdKey) -> Option<usize> {
        use vike_model::orders::client_id::{OrderClientIdSource, OrderIdShape};
        let Some(OrderIdShape::V2(row)) = self.hot.engine.registry.sessions().shape_of(key) else {
            return None;
        };
        let (src, strat) = (row.src, row.strat);
        if src != OrderClientIdSource::Strategy {
            return None;
        }
        let mut slots = (0..self.hot.mounts.len()).filter(|&i| {
            self.hot.mounts[i].as_ref().is_some_and(|m| m.order_client_id_code == Some(strat))
        });
        let slot = slots.next().filter(|_| slots.next().is_none())?;
        (self.execution_ownership(key) == vike_model::orders::ExecutionOwnership::Ours)
            .then_some(slot)
    }
}

/// **The account rules of `[risk]` in the drain** (`CoreConfig::account_rules`, `vike_model::AccountRules`: the trade-size
/// spec's R1 to R6 and the owner's verb table of 2026-12-18). A strategy's OPENING verb is cut to what the account's open
/// risk to its stops and its mount's own drawdown leave, or refused, after every other refusal of the drain and BEFORE
/// the mint and the journal: the journal carries the order as it leaves, a replay re-applies it as journaled with no new
/// record, and the pre-trade gate is unchanged. The rules are `vike_risk::account_rules`'; these methods gather their
/// rows. Each is cold: the drain reaches them only for an account that states a rule (`CoreConfig::account_rules`), once per verb.
///
/// - A reduce-only order, a covered reduce and the closing part of a reversal are never cut; an operator's order passes
///   no drain, so it is never cut either, but its positions and resting orders count.
/// - The drawdown cut is the MOUNT's own (the owner's «yes в»): its net profit and loss off the budget attribution
///   (`CoreThread::mount_valuation`, read only) against its peak, kept per slot in `CoreCold::mount_pnl_peaks`, raised
///   by every opening verb of the mount and by the risk clock. A cross-venue mount is one curve, so both its legs are cut
///   alike. The peak rides every `Snapshot` (`vike_journal::JournalRecord::Snapshot`'s `mount_pnl_peaks`) and the boot
///   restores it ([`CoreThread::restore_mount_pnl_peaks`]), so a restart never relaxes the cut; a peak reached after the
///   last `Snapshot` and before a crash is the one thing lost, as the drawdown latch's is.
/// - The open-risk ceiling is the ACCOUNT's (the engine's), against its sizing equity: every position at its
///   reduce-only stops (on the venue's book or held by the core) and at its whole value past them, and EVERY resting
///   opening order ([`CoreThread::open_risk_held`]: the registry's, the ones held for their release, an emulated parent's
///   unsent remainder, the core's opening arms and a combo's legs) at the stop child it holds or its whole value, an OCO
///   pair of entries by its larger leg.
impl<C: ExecutionClient> CoreThread<C> {
    /// The quantity a single-size verb goes out with (a submit, a bracket's one size, an arm): `side`, `qty` and its own
    /// price (its limit or trigger; `None` a market order) on the leg `name`, `stop` the level of the stop it carries
    /// itself (a bracket's stop loss). Its opening part is cut (the drawdown factor, then the ceiling), floored to the
    /// symbol's lot; its closing part never. `qty` unchanged when nothing is cut; refused when the cut leaves no lot.
    ///
    /// How often: once per single-size opening verb on an account that states an account rule of `[risk]`
    /// (`CoreConfig::account_rules`); never on a core that states none.
    #[cold]
    #[inline(never)]
    fn account_rules_order(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: vike_marketdata::Symbol,
        (side, qty, price): (i32, f64, Option<f64>),
        stop: Option<f64>,
    ) -> Result<f64, RefusalExecutionRisk> {
        let engine_index = self.leg_engine(mount_index, name, venue);
        let (symbol, _) = self.leg_order_target(mount_index, name);
        let open = self.opening_part(engine_index, symbol, side, qty);
        if open <= 0.0 {
            return Ok(qty);
        }
        let piece = AccountRulePiece { symbol, side, quantity: open, price, stop, set: 0 };
        let (share, below) = self.account_rules_share(mount_index, engine_index, &[piece], true)?;
        if share >= 1.0 {
            return Ok(qty);
        }
        let cut = vike_model::floor_to_step(open * share, self.lot_of(engine_index, symbol));
        if cut <= 0.0 {
            return Err(below);
        }
        Ok(qty - open + cut)
    }

    /// An order list's legs cut by ONE share in place (the owner's В10): its opening legs (an entry judged with the
    /// reduce-only stop child it arms as its stop; an OCO pair of entries as alternatives) by what the rules leave, its
    /// exits (a reduce-only leg, or a child closing what its parent opens) with them, each floored to the lot. Each leg's
    /// `(asked, sent)` when cut, nothing when not; refused whole when a leg is left no lot.
    ///
    /// How often: once per order list a strategy buffers on an account that states an account rule.
    #[cold]
    #[inline(never)]
    fn account_rules_list(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: vike_marketdata::Symbol,
        legs: &mut [vike_model::OrderListLeg],
    ) -> Result<Vec<(f64, f64)>, RefusalExecutionRisk> {
        let engine_index = self.leg_engine(mount_index, name, venue);
        let (symbol, _) = self.leg_order_target(mount_index, name);
        let mut open = Vec::with_capacity(legs.len());
        let mut pieces = Vec::with_capacity(legs.len());
        for (k, g) in legs.iter().enumerate() {
            let closes_parent =
                g.parent.is_some_and(|p| legs.get(p).is_some_and(|p| p.side == -g.side));
            let part = if g.reduce_only || closes_parent {
                0.0
            } else {
                self.opening_part(engine_index, symbol, g.side, g.qty)
            };
            open.push(part);
            if part <= 0.0 {
                continue;
            }
            let stop = legs
                .iter()
                .find(|c| c.parent == Some(k) && c.reduce_only && is_stop_kind(&c.order_type))
                .and_then(|c| c.trigger_price.or(c.price));
            let set = match g.linked.iter().copied().min() {
                Some(first) => first.min(k) + 1,
                None => 0,
            };
            let price = g.price.or(g.trigger_price);
            pieces.push(AccountRulePiece {
                symbol,
                side: g.side,
                quantity: part,
                price,
                stop,
                set,
            });
        }
        if pieces.is_empty() {
            return Ok(Vec::new());
        }
        let (share, below) = self.account_rules_share(mount_index, engine_index, &pieces, true)?;
        if share >= 1.0 {
            return Ok(Vec::new());
        }
        let lot = self.lot_of(engine_index, symbol);
        let mut resized = Vec::with_capacity(legs.len());
        for (g, part) in legs.iter_mut().zip(open) {
            let asked = g.qty;
            let sent = if part > 0.0 {
                let cut = vike_model::floor_to_step(part * share, lot);
                (cut > 0.0).then_some(asked - part + cut)
            } else {
                Some(vike_model::floor_to_step(asked * share, lot)).filter(|q| *q > 0.0)
            };
            let Some(sent) = sent else { return Err(below) };
            g.qty = sent;
            resized.push((asked, sent));
        }
        Ok(resized)
    }

    /// Why the account rules refuse a combo, or `None`: a combo is never cut (its legs move together on their ratios,
    /// the owner's В12), so one a rule would cut is refused whole; each leg is judged at its limit, else its mark.
    ///
    /// How often: once per combo a strategy buffers on an account that states an account rule.
    #[cold]
    #[inline(never)]
    fn account_rules_combo(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        spec: &vike_model::OrderCombo,
    ) -> Option<RefusalExecutionRisk> {
        let first = spec.legs.first()?;
        let engine_index = self.leg_engine(mount_index, first.symbol, venue);
        let mut pieces = Vec::with_capacity(spec.legs.len());
        for g in &spec.legs {
            let side = g.side(spec.side);
            let quantity = self.opening_part(engine_index, g.symbol, side, g.qty(spec.qty));
            if quantity > 0.0 {
                let price = g.limit;
                pieces.push(AccountRulePiece {
                    symbol: g.symbol,
                    side,
                    quantity,
                    price,
                    stop: None,
                    set: 0,
                });
            }
        }
        if pieces.is_empty() {
            return None;
        }
        match self.account_rules_share(mount_index, engine_index, &pieces, true) {
            Ok((share, _)) if share >= 1.0 => None,
            Ok((_, below)) => Some(below),
            Err(why) => Some(why),
        }
    }

    /// The new size a modify of the order numbered `filed` to `asked` goes out with (asked by its key): a modify that
    /// GROWS an opening order is judged by the open-risk ceiling alone (the drawdown cut is for new orders, the owner's
    /// В11), its growth cut to the room left and floored to the lot, refused when no lot of it is left (the order keeps
    /// its terms). Any other modify (a decrease, a price, a reduce-only order, an order the core does not hold) passes as
    /// asked.
    ///
    /// How often: once per strategy modify on an account that states an account rule.
    #[cold]
    #[inline(never)]
    fn account_rules_modify(
        &mut self,
        mount_index: usize,
        filed: OrderCoreId,
        asked: f64,
    ) -> Result<f64, RefusalExecutionRisk> {
        let key = self.key_of_leg(filed);
        let engine_index = self.engine_of_order_key(key).unwrap_or(0);
        let resting = match self.held_leg_of_key(key) {
            Some(r) => Some((r, 0.0)),
            None => self
                .engine(engine_index)
                .registry
                .get(&key)
                .filter(|mo| mo.status.is_live())
                .map(|mo| (&mo.request, mo.filled_qty)),
        };
        let Some((r, filled)) = resting else { return Ok(asked) };
        let (side, symbol, qty, reduce_only) = (r.side, r.symbol, r.qty, r.reduce_only);
        let (price, own_key) = (r.price.or(r.trigger_price), r.order_client_id);
        let growth = asked - qty;
        if reduce_only || growth.is_nan() || growth <= 0.0 {
            return Ok(asked);
        }
        let left = (qty - filled).max(0.0);
        let open = self.opening_part(engine_index, symbol, side, left + growth)
            - self.opening_part(engine_index, symbol, side, left);
        if open <= 0.0 {
            return Ok(asked);
        }
        let stop = self.held_child_stop(own_key);
        let piece = AccountRulePiece { symbol, side, quantity: open, price, stop, set: 0 };
        let (share, below) =
            self.account_rules_share(mount_index, engine_index, &[piece], false)?;
        if share >= 1.0 {
            return Ok(asked);
        }
        let cut = vike_model::floor_to_step(open * share, self.lot_of(engine_index, symbol));
        if cut <= 0.0 {
            return Err(below);
        }
        Ok(asked - open + cut)
    }

    /// **The share of a verb's opening `pieces` (on engine `engine_index`) the account rules let go**: the mount's
    /// drawdown factor first (`vike_risk::account_rules::drawdown_size_factor`, when `drawdown` and the rule are on),
    /// then the open-risk ceiling on what that leaves (`vike_risk::account_rules::open_risk_cut`, the account's rows from
    /// [`Self::open_risk_held`]), with the refusal an opening part cut below one lot takes: the ceiling's when it cut,
    /// else `non-positive-size`. A piece with no price of its own is judged at the mark; none there refuses the verb.
    ///
    /// How often: once per verb the account rules judge (the four `account_rules_*` above).
    #[cold]
    #[inline(never)]
    fn account_rules_share(
        &mut self,
        mount_index: usize,
        engine_index: usize,
        pieces: &[AccountRulePiece],
        drawdown: bool,
    ) -> Result<(f64, RefusalExecutionRisk), RefusalExecutionRisk> {
        use vike_risk::account_rules::{
            OpenRiskRow, drawdown_size_factor, open_risk, open_risk_cut,
        };
        let below_lot =
            RefusalExecutionRisk::Plain { denial: vike_model::RefusalOrderDenial::NonPositiveSize };
        let Some(rules) = self.hot.config.account_rules else { return Ok((1.0, below_lot)) };
        let factor = match rules.drawdown_size_cut {
            Some(cut) if drawdown => {
                let fall = self.mount_drawdown_now(mount_index);
                drawdown_size_factor(cut, rules.drawdown_size_percent_min, fall)
            }
            _ => 1.0,
        };
        let Some(percent_max) = rules.open_risk_percent_max else {
            return Ok((factor, below_lot));
        };
        let config = self.hot.config.price_config;
        let held = self.open_risk_held(engine_index);
        let e = self.engine(engine_index);
        let mut rows = Vec::with_capacity(pieces.len());
        for p in pieces {
            let key = vike_model::InstrumentKey { venue: e.venue, symbol: p.symbol };
            let own = p.price.filter(|x| x.is_finite() && *x > 0.0);
            let mark = || e.resolved_position_price(key, f64::from(p.side), &config);
            let Some(price) = own.or_else(mark) else {
                return Err(RefusalExecutionRisk::OpenRiskUnpriced);
            };
            let value = e.account.contract_value_of_key(p.symbol);
            let (side, quantity) = (p.side, p.quantity * factor);
            rows.push(OpenRiskRow { side, quantity, price, value, stop: p.stop, set: p.set });
        }
        let equity = e.sizing_equity(self.seed_of(engine_index), &config);
        let k = open_risk_cut(percent_max, equity, held, open_risk(&rows))?;
        let below = if k < 1.0 {
            RefusalExecutionRisk::OpenRiskFull { open: held, cap: percent_max / 100.0 * equity }
        } else {
            below_lot
        };
        Ok((factor * k, below))
    }

    /// **What the account of engine `engine_index` already risks to its stops** (`vike_risk::account_rules::open_risk`):
    /// each position at its mark, the part its reduce-only stops cover (a live one on the book, a trailing one at its
    /// distance from the mark, one the core holds as an arm) to their levels and the rest at its whole value; and EVERY
    /// resting opening order (not reduce-only, the part past the position it would close) at its own price or the mark,
    /// to the stop child the core holds for it or at its whole value: the registry's live orders, the orders held for
    /// their release, an emulated parent's unsent remainder, the core's opening arms at their triggers, and a resting
    /// combo leg by leg (no stop: each its whole value, В8); an OCO pair of entries by its larger leg. Infinite when a
    /// position or an order has no price: the ceiling then refuses, fail closed.
    ///
    /// How often: once per verb the open-risk ceiling judges ([`Self::account_rules_share`]).
    #[cold]
    #[inline(never)]
    fn open_risk_held(&self, engine_index: usize) -> f64 {
        use vike_risk::account_rules::{OpenRiskRow, open_risk};
        let config = self.hot.config.price_config;
        let e = self.engine(engine_index);
        // each reduce-only stop of the account: its symbol, side, quantity left, level and (a trailing one on the
        // venue's book) its distance from the mark in place of a level
        let mut stops: Vec<AccountRuleStop> = Vec::new();
        for mo in e.registry.live() {
            let r = mo.request;
            let left = r.qty - mo.filled_qty;
            if !r.reduce_only || left.is_nan() || left <= 0.0 {
                continue;
            }
            if is_stop_kind(&r.order_type) {
                if let Some(level) = r.trigger_price.or(r.price) {
                    stops.push(AccountRuleStop {
                        symbol: r.symbol,
                        side: r.side,
                        left,
                        level,
                        trail: None,
                    });
                }
            } else if r.order_type.is_trailing() && r.trail.is_some() {
                stops.push(AccountRuleStop {
                    symbol: r.symbol,
                    side: r.side,
                    left,
                    level: 0.0,
                    trail: r.trail,
                });
            }
        }
        // the arms the core holds for this engine: one that closes (`OrderEmulationArmRoute::reduce_only`) is a stop,
        // any other an opening order resting at its trigger, counted below with the account's other opening orders
        let mut opening_arms: Vec<AccountRuleStop> = Vec::new();
        for (instrument, book) in &self.cold.emulated.order_emulation_arms {
            for (arm, armed) in book.iter() {
                let Some(route) = self.cold.emulated.cond_engine.get(arm) else { continue };
                let o = &armed.order;
                if route.engine != engine_index {
                    continue;
                }
                let level = match (o.price, o.extreme, o.trail) {
                    (_, Some(extreme), Some(trail)) => Some(extreme + f64::from(o.side) * trail),
                    (Some(level), ..) => Some(level),
                    _ => None,
                };
                let (symbol, side, left) = (instrument.symbol, o.side, o.size);
                if !(route.reduce_only || o.reduce_only) {
                    // its trigger, else (none yet) the mark: `level` 0 reads as none below
                    let level = level.unwrap_or(0.0);
                    opening_arms.push(AccountRuleStop { symbol, side, left, level, trail: None });
                } else if let Some(level) = level {
                    stops.push(AccountRuleStop { symbol, side, left, level, trail: None });
                }
            }
        }
        let mut rows = Vec::new();
        for ((key, _), p) in &e.account.positions {
            if p.size == 0.0 || !p.size.is_finite() {
                continue;
            }
            let Some(mark) = e.resolved_position_price(*key, p.size, &config) else {
                return f64::INFINITY;
            };
            let value = e.account.contract_value_of_key(key.symbol);
            let side = if p.size > 0.0 { 1 } else { -1 };
            let mut left = p.size.abs();
            for stop in stops.iter_mut().filter(|s| s.symbol == key.symbol && s.side == -side) {
                let covered = left.min(stop.left);
                if covered <= 0.0 {
                    continue;
                }
                stop.left -= covered;
                left -= covered;
                let level =
                    stop.trail.map_or(stop.level, |trail| mark + f64::from(stop.side) * trail);
                let row = OpenRiskRow {
                    side,
                    quantity: covered,
                    price: mark,
                    value,
                    stop: Some(level),
                    set: 0,
                };
                rows.push(row);
            }
            if left > 0.0 {
                rows.push(OpenRiskRow {
                    side,
                    quantity: left,
                    price: mark,
                    value,
                    stop: None,
                    set: 0,
                });
            }
        }
        // EVERY resting opening order, each with what of it is still to fill: the registry's live orders, the orders
        // the core holds until their release (in no registry yet, `held_release.rs`), and an emulated parent's UNSENT
        // remainder (its live child is in the registry, counted there: `emulated.rs`); a resting combo's legs below
        // a sent order with its number: its links are in the contingency book alone (`strip_contingency_links`)
        let mut orders: Vec<(&OrderRequest, f64, Option<OrderCoreId>)> = Vec::new();
        let mut combos: Vec<(&OrderRequest, f64)> = Vec::new();
        for (id, _, mo) in e.registry.live_numbered() {
            let left = mo.request.qty - mo.filled_qty;
            if mo.request.combo_legs.is_empty() {
                orders.push((&mo.request, left, id));
            } else {
                combos.push((&mo.request, left));
            }
        }
        let on_engine =
            |route_key| self.engine_index_for_route_key(route_key) == Some(engine_index);
        for (_, held) in self.cold.held_releases.iter() {
            if on_engine(held.route_key) {
                orders.push((&held.request, held.request.qty, None));
            }
        }
        for (_, parent) in self.cold.emulated.working.iter() {
            if on_engine(parent.route_key) {
                let child = if parent.child.is_some() {
                    (parent.child_qty - parent.child_filled).max(0.0)
                } else {
                    0.0
                };
                orders.push((&parent.request, parent.request.qty - parent.filled - child, None));
            }
        }
        // an OCO group of them by the book's links, numbered from 1: each leg with the set it joined
        let book = &self.cold.contingency;
        let mut sets: Vec<(OrderCoreId, usize)> = Vec::new();
        for (r, left, id) in orders {
            if r.reduce_only || left.is_nan() || left <= 0.0 {
                continue;
            }
            let open = self.opening_part(engine_index, r.symbol, r.side, left);
            if open <= 0.0 {
                continue;
            }
            let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
            let own = r.stated_price();
            let mark = || e.resolved_position_price(key, f64::from(r.side) * open, &config);
            let Some(price) = own.or_else(mark) else {
                return f64::INFINITY;
            };
            let oco = id.filter(|&id| book.kind_of(id) == Some(vike_model::ContingencyType::Oco));
            let set = match oco {
                Some(id) => {
                    let tied = |&&(s, _): &&(OrderCoreId, usize)| {
                        book.linked_of(id).contains(&s) || book.linked_of(s).contains(&id)
                    };
                    let set = match sets.iter().find(tied) {
                        Some(&(_, set)) => set,
                        None => sets.iter().map(|&(_, set)| set).max().unwrap_or(0) + 1,
                    };
                    sets.push((id, set));
                    set
                }
                None => 0,
            };
            let value = e.account.contract_value_of_key(r.symbol);
            let stop = self.held_child_stop(r.order_client_id);
            rows.push(OpenRiskRow { side: r.side, quantity: open, price, value, stop, set });
        }
        // the opening arms at their triggers, with no stop of their own: their whole value
        for arm in opening_arms {
            let open = self.opening_part(engine_index, arm.symbol, arm.side, arm.left);
            if open <= 0.0 {
                continue;
            }
            let key = vike_model::InstrumentKey { venue: e.venue, symbol: arm.symbol };
            let own = Some(arm.level).filter(|x| x.is_finite() && *x > 0.0);
            let mark = || e.resolved_position_price(key, f64::from(arm.side) * open, &config);
            let Some(price) = own.or_else(mark) else {
                return f64::INFINITY;
            };
            let value = e.account.contract_value_of_key(arm.symbol);
            rows.push(OpenRiskRow {
                side: arm.side,
                quantity: open,
                price,
                value,
                stop: None,
                set: 0,
            });
        }
        // a resting combo: each leg on its own instrument, at its limit else its mark, a combo carrying no stop of its
        // own, so every leg counts at its whole value (the owner's В8)
        for (r, left) in combos {
            if left.is_nan() || left <= 0.0 {
                continue;
            }
            for leg in &r.combo_legs {
                let side = leg.side(r.side);
                let open = self.opening_part(engine_index, leg.symbol, side, leg.qty(left));
                if open <= 0.0 {
                    continue;
                }
                let key = vike_model::InstrumentKey { venue: r.venue, symbol: leg.symbol };
                let own = leg.limit.filter(|x| x.is_finite() && *x > 0.0);
                let mark = || e.resolved_position_price(key, f64::from(side) * open, &config);
                let Some(price) = own.or_else(mark) else {
                    return f64::INFINITY;
                };
                let value = e.account.contract_value_of_key(leg.symbol);
                rows.push(OpenRiskRow { side, quantity: open, price, value, stop: None, set: 0 });
            }
        }
        open_risk(&rows)
    }

    /// The level of the reduce-only stop child the core holds for the order `parent` (an OTO list's or a bracket's,
    /// released at the parent's first fill), `None` for none.
    ///
    /// How often: once per resting order the open-risk ceiling counts and per modify the account rules judge.
    fn held_child_stop(&self, parent: OrderIdKey) -> Option<f64> {
        self.cold
            .held_orders
            .iter()
            .map(|(_, r)| r)
            .find(|r| {
                r.parent_order_id == Some(parent) && r.reduce_only && is_stop_kind(&r.order_type)
            })
            .and_then(|r| r.trigger_price.or(r.price))
    }

    /// What of `qty` on `side` would OPEN on engine `engine_index`'s `symbol`: all of it, but the part an opposite
    /// position closes first (a reversal's opening part; nothing for a covered reduce). A reduce is read on the lot as the
    /// gate reads it (`vike_model::reduce_on_lot`), so a close of 0.2 against `0.3 - 0.1` on a 0.1 lot opens nothing.
    ///
    /// How often: a few times per verb the account rules judge: each opening piece, each resting order the ceiling
    /// counts.
    fn opening_part(
        &self,
        engine_index: usize,
        symbol: vike_marketdata::Symbol,
        side: i32,
        qty: f64,
    ) -> f64 {
        let engine = self.engine(engine_index);
        let (position, _) =
            engine.position_and_average_of_key(symbol, vike_model::events::PositionSide::Both);
        if !vike_model::is_reducing_direction(side, position) {
            return qty;
        }
        let lot = engine.gate.limits.lot_for(symbol);
        let (position, qty) = vike_model::reduce_on_lot(side, position, qty, lot);
        (qty - position.abs()).max(0.0)
    }

    /// The lot of `symbol` on engine `engine_index` (`RiskLimits::grid_for`), `0.0` for none: what a cut floors to.
    ///
    /// How often: once per single-size verb, list leg or modify the account rules judge.
    fn lot_of(&self, engine_index: usize, symbol: vike_marketdata::Symbol) -> f64 {
        self.engine(engine_index).gate.limits.grid_for(symbol).lot_size.unwrap_or(0.0)
    }

    /// Mount `mount_index`'s own drawdown now (`vike_risk::account_rules::mount_drawdown`): its net profit and loss
    /// against its peak ([`Self::note_mount_pnl_peak`]), over its engine's sizing equity.
    ///
    /// How often: once per verb the account rules judge while the drawdown size cut is on.
    fn mount_drawdown_now(&mut self, mount_index: usize) -> f64 {
        let (pnl, peak) = self.note_mount_pnl_peak(mount_index);
        let engine_index = self.mount_engine(mount_index);
        let config = self.hot.config.price_config;
        let equity = self.engine(engine_index).sizing_equity(self.seed_of(engine_index), &config);
        vike_risk::account_rules::mount_drawdown(peak, pnl, equity)
    }

    /// Mount `i`'s net profit and loss now (its budget attribution's realized net of commissions plus its marked unrealized,
    /// `CoreThread::mount_valuation`, read only) and its peak, raised to it (`CoreCold::mount_pnl_peaks`): a slot another
    /// mount took, or a first look, starts the peak at the figure now. A figure that is no number raises nothing.
    ///
    /// How often: once per verb the drawdown size cut judges, and once per live mount per risk-clock pass while that
    /// cut is on.
    fn note_mount_pnl_peak(&mut self, i: usize) -> (f64, f64) {
        let (_, realized_net, unrealized, _) = self.mount_valuation(i);
        let pnl = realized_net + unrealized;
        let id = self.hot.mount_ids.slot(i);
        let peaks = &mut self.cold.mount_pnl_peaks;
        if peaks.len() <= i {
            peaks.resize(i + 1, None);
        }
        let peak = match peaks[i] {
            Some((held, peak)) if held == id => {
                if pnl > peak {
                    pnl
                } else {
                    peak
                }
            }
            _ if pnl.is_finite() => pnl,
            _ => return (pnl, pnl),
        };
        peaks[i] = Some((id, peak));
        (pnl, peak)
    }

    /// The peaks a `Snapshot` carries (`vike_journal::JournalRecord::Snapshot`'s `mount_pnl_peaks`): each LIVE mount's,
    /// under its id, in slot order; a slot a gone mount left is not carried. Empty while no mount was judged under the
    /// drawdown cut.
    ///
    /// How often: once per `Snapshot` the core writes.
    pub(crate) fn mount_pnl_peaks_for_snap(&self) -> Vec<(vike_model::MountId, f64)> {
        let peaks = &self.cold.mount_pnl_peaks;
        let live = |i: usize, id: vike_model::MountId| {
            self.hot.mounts.get(i).is_some_and(Option::is_some) && self.hot.mount_ids.slot(i) == id
        };
        peaks
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.filter(|&(id, _)| live(i, id)))
            .collect()
    }

    /// The boot's restore of the peaks the journal's newest `Snapshot` carried (`CoreConfig::mount_pnl_peaks`): each on
    /// the slot of the mount its id names, so the restart judges the drawdown cut from where it stood and never relaxes
    /// it (the owner's В5: a restart lifts no protection). An id that names no slot is dropped, as a gone mount's ledger
    /// is.
    ///
    /// How often: once, at the boot's assembly.
    pub(crate) fn restore_mount_pnl_peaks(&mut self, restored: &[(vike_model::MountId, f64)]) {
        for i in 0..self.hot.mounts.len() {
            let id = self.hot.mount_ids.slot(i);
            let Some(&(_, peak)) = restored.iter().find(|(m, _)| *m == id) else { continue };
            let peaks = &mut self.cold.mount_pnl_peaks;
            if peaks.len() <= i {
                peaks.resize(i + 1, None);
            }
            peaks[i] = Some((id, peak));
        }
    }

    /// The risk clock's pass of the drawdown cut ([`Self::sweep_risk_clock`]): every live mount's peak raised to its
    /// figure now, so a peak between two of its opening verbs counts.
    ///
    /// How often: once per risk-clock pass while the drawdown size cut is on.
    pub(crate) fn note_mount_pnl_peaks(&mut self) {
        for i in 0..self.hot.mounts.len() {
            if self.hot.mounts[i].is_some() {
                self.note_mount_pnl_peak(i);
            }
        }
    }

    /// **The strategy hears an account rule's cut**: per cut leg `(asked, sent)`, a typed ring note
    /// ([`NoteCoreStrategyDrive::OrderReduced`]) and, for an order the core numbered that its strategy holds an id
    /// for (`orders`), a call of `vike_model::Strategy::on_order_resized`, queued here ([`CoreCold::resizes_due`]) and
    /// made at the next status tell ([`Self::tell_resizes`]): before the mount's next hook, order event or fill, so
    /// before the order's own first event, and never inside the drain that cut it. The core's count of cut verbs
    /// (`CoreSnapshot::orders_reduced`) adds one. Nothing is journaled: the journal already carries the order as it
    /// was cut.
    ///
    /// How often: once per verb an account rule cut.
    #[cold]
    #[inline(never)]
    fn tell_orders_resized(
        &mut self,
        mount_index: usize,
        legs: &[(f64, f64)],
        orders: ResizedOrders,
        _now: i64,
    ) {
        self.cold.orders_reduced += 1;
        let mount = self.hot.mount_ids.slot(mount_index);
        for (n, &(asked, sent)) in legs.iter().enumerate() {
            if asked.to_bits() == sent.to_bits() {
                continue;
            }
            self.say_strategy_drive(NoteCoreStrategyDrive::OrderReduced { mount, asked, sent });
            let order = match orders {
                ResizedOrders::Lowered => self.hot.last_lowered.get(n).copied().flatten(),
                ResizedOrders::Held(order) => (n == 0).then_some(order),
                ResizedOrders::None => None,
            };
            let Some(id) = order.and_then(|o| self.hot.orders.get(o)?.strategy_id) else {
                continue;
            };
            self.cold.resizes_due.push(crate::runtime::core_thread::ResizeDue {
                slot: mount_index,
                mount,
                order: id,
                asked,
                sent,
            });
            // the tell's one door, read before every hook, order event and fill (`tell_status_if_due`)
            self.rare |= RARE_STATUS_TELL;
        }
        self.hot.dirty = true;
    }

    /// The cuts [`Self::tell_orders_resized`] queued, each told to its mount's strategy
    /// (`vike_model::Strategy::on_order_resized`) in the order they were cut, on the mount's own broker, whose orders
    /// drain through the one live path (`step_mount_hook_any`). A slot another mount took since, an emptied one and a
    /// stopped one are told nothing. Called by the status tell (`tell_statuses`), after the statuses: start, status,
    /// then the hooks. Cold: only an account rule's cut queues one.
    ///
    /// How often: once per status tell an account rule's cut queued.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn tell_resizes(&mut self, now: i64) {
        let due = std::mem::take(&mut self.cold.resizes_due);
        for crate::runtime::core_thread::ResizeDue { slot, mount, order, asked, sent } in due {
            if self.hot.mount_ids.slot(slot) != mount
                || self.hot.mounts.get(slot).is_none_or(Option::is_none)
                || self.mount_is_stopped(slot)
            {
                continue;
            }
            self.step_mount_hook_any(slot, None, now, |_, m, broker| {
                m.strategy.on_order_resized(broker, order, asked, sent);
            });
        }
    }
}

/// One reduce-only stop of an account as [`CoreThread::open_risk_held`] covers its positions with (what it trades, its
/// side, the quantity it still covers, its level, or for a trailing stop the venue holds its distance from the mark), or
/// one opening arm the core holds (its trigger as `level`, `0.0` for none yet).
struct AccountRuleStop {
    symbol: vike_marketdata::Symbol,
    side: i32,
    left: f64,
    level: f64,
    trail: Option<f64>,
}

/// Whether an order of `kind` is a STOP an account rule reads as protective: a stop and a stop-limit, at their trigger.
///
/// How often: once per order the account rules read for a protective stop (a list's legs, the open-risk ceiling's
/// resting orders).
fn is_stop_kind(kind: &vike_model::OrderType) -> bool {
    matches!(kind, vike_model::OrderType::Stop | vike_model::OrderType::StopLimit)
}
