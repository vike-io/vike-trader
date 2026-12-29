//! COLD: a usual run reaches none of it; kept whole: no split without an F0.
//! A strategy's REBALANCE to target weights, the live core's half: the one law both engines work a rebalance with
//! (`vike_execution::rebalance`'s `RebalanceLaw`, whose module doc is the rule), over the mount's own order seam. The
//! simulator's twin is `crates/vike-simulator/src/engine/sim_broker/rebalance.rs`.
//!
//! **Every order is named by its id, never by text** (decision 0313): the rebalance by the id its broker stamped
//! (`vike_model::RebalanceRequest::id`, the mount's next), each child by the id the mount's `OrderBroker::place` minted
//! for it, named back to the law (`RebalanceLaw::placed`); a label is words for people.
//!
//! * **Asked** ([`LiveBroker::rebalance`]): the request rides the
//!   order lane to the drain ([`CoreThread::drain_rebalance`]), after the readiness gate, so a `Pending` mount drops it
//!   with the rest of its output (spec row 22). A leg the mount did not declare, or a request the law's plan refuses on
//!   the book now, refuses it WHOLE there (spec row 14 and §3.1: `RefusalOrderDenial::BrokenRebalance` under its id, nothing
//!   journaled or sent); else it is journaled write-ahead (`StrategySubmit { intent: OrderIntent::Rebalance }`, as a
//!   strategy's every intent) and waits in the book for the next boundary. A crash before that boundary leaves its
//!   `StrategySubmit` with no step after it: the boot restore files it in its first phase, and the restarted core ends
//!   it by the node, `restart before planning` its error's words (spec §3.3's first row,
//!   `crates/vike-journal/src/fold/tail.rs`'s `live_rebalances`).
//! * **Accept** (the drain-loop boundary, [`CoreThread::drive_rebalances`]): one rebalance a mount, so a new one
//!   REPLACES the one in flight (ruling 3): the old one ends `Canceled` by its user (`CancelCause::User`), its working
//!   children cancelled, and the new one waits for them to end. A request the law refuses is ONE
//!   `Denied { BrokenRebalance }` under its id in the refusal's words, nothing sent; an accepted one is heard
//!   `Accepted`. A request refused here (the book moved since the drain) or dropped (its mount is gone) is ended in the
//!   journal under its id by the node, so a restart never files it again.
//! * **Drive** (the boundary, never per message: while the core works no order, one bool per pass shared with the
//!   emulated orders, `RARE_WORKS_ORDERS`; never on a replay core). Each law's step reads the book its seam
//!   lends ([`RebalanceView`], spec §2.1's core column); its acts are carried in order through the verbs a strategy's own order takes: a child is `OrderBroker::place` of a MARKET
//!   order labelled `<leg>/<label>` on the mount's own `LiveBroker`, which mints the mount's next id, a cancel is
//!   `OrderBroker::cancel` of an id (its drain sends it for `CancelCause::Rebalance` while the law carries that one
//!   act, [`CoreThread::rebalance_cancel_cause`], so its strategy hears its end so: the place that answers the cancel names
//!   it, a real reason of its own kept, and a held leg or an emulated parent is ended by the core with it; decision
//!   0339), and the mount's one drain judges each as `apply_mount_reply` has a sandbox's reply
//!   judged, so every gate a hand-placed order meets judges each child and each is its own write-ahead `StrategySubmit`
//!   and `MintedSubmit`; the child is filed with its rebalance's id beside its own ([`CoreCold::placing_rebalance`]),
//!   so its events and fills carry both. A leg the law sends nothing on takes the mount's next id too and is a typed
//!   `Denied` under it, its rebalance's id beside it (`deny_legs_as`). The law releases its increases only once
//!   the registry says every reduction ENDED (spec row 4): never on cash a reduction is expected to raise. On an
//!   engine whose fills the core makes (`CoreThread::core_simulates_fills`: a stated PAPER one, or a history core's)
//!   the increases a release places after a reduction FILLED are named to its book
//!   (`ExecutionClient::fill_at_open`), so a bar-clock book fills them at the open their reductions filled at, as the
//!   simulator does (spec §3.4); a release with no reduction filled (each refused at its intake, or cancelled) names
//!   none: there is no such open, and its increases fill at the next one, as the simulator fills a release at intake.
//!   A `fill = "close"` mount's book (`CoreThread::closes_on_paper`) is handed EVERY child a step places, at that
//!   boundary (`ExecutionClient::fill_at_close`), so each fills at the close of the bar the step was decided on, stamped
//!   at its end, and the law hears their terminals in the same pass: the reductions fill at the decision bar's close,
//!   the release follows at once and fills at that close too, before the next bar's hooks, as the simulator's close pass
//!   and its release after it (spec §3.4 row 20, P7b).
//! * **Journal.** Each transition is ONE `Command::Rebalance` step through the core's own command door, write-ahead
//!   of the children it releases: the law's saved state, or its end. Its arm ([`CoreThread::apply_rebalance_step`])
//!   is the book's one writer, on a live and a replay core alike, with no law, no clock and no price; a step names its
//!   rebalance by its mount and its id (a format-37 step, written before the ids, by its mount alone); an end is heard
//!   under the rebalance's id (`Filled`, or `Canceled` with its cause and, the node's, its error: no words, format 41,
//!   `vike_execution::rebalance::RebalanceEnd`). Right AFTER the children a step placed, a
//!   `Children` step names each by its id and the order client id its drain minted (an order client id exists only once
//!   minted; a child its drain refused names none), in the order they were placed, and its arm names each id back to
//!   the law (`RebalanceLaw::placed`), on a live core, a replay core and a restore alike; the `Snapshot`'s book keeps
//!   them, so a restart between the waves finds each reduction by its id (`RebalanceView`'s `works`), the restored law
//!   waits for their terminals and then ends by the node, `restart: increases not sent` its error's words (spec §3.3),
//!   the children's ends heard first.
//! * **External ends** (spec row 17): a cancel the law did not send, of one of its children (the strategy's by the
//!   child's id at the drain's cancel arm, an operator's by its order client id in `apply_intent_routed`'s), of its own
//!   id (the drain's cancel arm), a mass-cancel or flatten in scope of its legs, an unmount. Each marks it ended (one
//!   `is_empty` read where none is worked, the work `#[cold]`), and the next boundary ends it (`end_by`): its working
//!   children are cancelled, but those the cancel already reached, and nothing more is sent, so after a flatten nothing
//!   is bought back. What the law sends itself is carried under [`CoreCold::rebalance_carrying`], so its own cancels
//!   never end it. A request NOT YET ACCEPTED (asked in a hook, waiting for the boundary) that its strategy cancels by
//!   its id is marked, and the boundary ends it instead of accepting it ([`CoreThread::cancel_asked_rebalance`]): its
//!   ask still replaced the rebalance in flight (as the simulator's boundary replaces it), then it is heard once,
//!   `Canceled` by its user, its end journaled so a restore never files it, nothing of it sent. Every external end is
//!   its user's (`CancelCause::User`, no error).
//! * **A modify of it or of a child is refused** (the ruling of 2026-11-30, (а)), heard as `ModifyDenied` in
//!   `RefusalOrderDenial::RebalanceChild`'s words, the order unchanged: the strategy's by its id at the drain
//!   ([`CoreThread::rebalance_names`], whether the child works or ended while the rebalance is in flight, as
//!   the simulator answers it), an operator's by its order client id in the modify arm
//!   ([`CoreThread::refuse_rebalance_child_modify`]). The tradehub door cannot tell a child, so the core is the one
//!   refusal: no published order row carries its id or its rebalance.
//!
//! Nothing here is on the per-message fold.

use super::*;
use crate::runtime::refusals::{DrainRefusal, RefusalCoreDrain};
use vike_execution::rebalance::{
    RebalanceAct, RebalanceBook, RebalanceBookLeg, RebalanceBroken, RebalanceEnd, RebalanceEnded,
    RebalanceHolding, RebalanceLaw, RebalancePhase, RebalanceSeam, rebalance_free_cash,
    rebalance_name,
};
use vike_execution::{RebalanceStep, RebalanceVerb};
use vike_marketdata::Symbol;
use vike_model::{
    OrderEventKind, OrderPlacement, OrderStrategyId, RebalanceRequest, RefusalOrderDenial, SymbolId,
};

/// One rebalance of the core's book ([`CoreCold::rebalances`]), under its mount's id (the book a replay core holds
/// has no mount to index).
pub(crate) struct CoreRebalance {
    pub(crate) mount_id: MountId,
    pub(crate) work: RebalanceWork,
}

/// Where a [`CoreRebalance`] stands.
pub(crate) enum RebalanceWork {
    /// A request the drain journaled, accepted at the next boundary; `cancelled`: its strategy cancelled its id before
    /// that, so the boundary ends it instead (`CoreThread::cancel_asked_rebalance`).
    Asked { request: Box<RebalanceRequest>, cancelled: bool },
    /// A law in flight, as its last step left it.
    Working(Box<WorkingRebalance>),
}

/// A law in flight: its label and id, its saved state as the last step journaled it, the law read from it (`None`: the
/// state does not read, and the node ends the rebalance), and what the next boundary owes it.
pub(crate) struct WorkingRebalance {
    /// Words for people (decision 0313), compared nowhere.
    pub(crate) label: String,
    /// What it is heard under and keyed by within its mount; `None` for one restored from a format-37 record (written
    /// before the ids), keyed by its mount alone, whose id is minted for its mount when it is heard
    /// ([`CoreThread::tell_rebalance`]).
    pub(crate) id: Option<OrderStrategyId>,
    pub(crate) state: serde_json::Value,
    pub(crate) law: Option<RebalanceLaw>,
    /// Restored by a restart and not told yet (`RebalanceLaw::restored`, at its first boundary).
    pub(crate) restored: bool,
    /// Ended by a cancel the law did not send (its user's, `CancelCause::User`): the children that cancel already
    /// reached.
    pub(crate) ended_by: Option<Vec<OrderStrategyId>>,
    /// Every child it placed, by its id and the order client id its drain minted (`RebalanceVerb::Children`), in the
    /// order they were placed: what [`works`] finds a child by once no id of the mount's index names it (it ended, or
    /// a restart restored no line of it), and what a restore names back to the law (`RebalanceLaw::placed`).
    ///
    /// [`works`]: RebalanceSeam::works
    pub(crate) children: Vec<vike_execution::RebalanceChildRef>,
}

impl WorkingRebalance {
    /// Whether it is the rebalance a step names: `id`, or, for a format-37 step (`None`), its mount's one.
    ///
    /// How often: once per rebalance in the book per `Command::Rebalance` step applied.
    fn is(&self, id: Option<OrderStrategyId>) -> bool {
        id.is_none() || self.id == id
    }
}

/// How a rebalance known by its label and id is named in words (`vike_execution::rebalance::rebalance_name`'s rule).
///
/// How often: once per rebalance in flight per boundary pass that drives it, and once per its end a core that keeps its
/// ring says.
fn named(label: &str, id: Option<OrderStrategyId>) -> String {
    let request = RebalanceRequest {
        label: label.to_string(),
        legs: Vec::new(),
        options: Default::default(),
        id,
    };
    rebalance_name(&request)
}

/// Where a leg the strategy names trades: its resolved name, venue, engine and the symbol its orders are sent with.
struct RebalanceLegAt {
    name: Symbol,
    venue: vike_model::Venue,
    engine: usize,
    symbol: Symbol,
}

/// The core as a rebalance law's seam, for mount `mount`.
struct RebalanceView<'a, C: ExecutionClient> {
    core: &'a CoreThread<C>,
    mount: usize,
}

impl<C: ExecutionClient> RebalanceSeam for RebalanceView<'_, C> {
    /// Spec §2.1's core column: the mount's engine's sizing equity (the one its leverage cap judges by, decision
    /// 0048), each leg's position as the mount's own ledger row holds it (what `judge_mount_leverage` reads), its
    /// resolver price now, its contract in its quote money with the rate in force and the grid its engine's gate
    /// rounds it on, its margin mode, the free cash of its engine (the law's `rebalance_free_cash` of its equity and
    /// its holdings, the simulator's figure: never the figure the engine's cash rule judges a buy against), the taker
    /// commission, the mount's leverage cap and gross, and the free buying power when the account's margin is armed.
    ///
    /// How often: once per law the drain or a boundary pass asks to plan, accept, drive or end; never on a core that
    /// works no rebalance.
    fn book(&self, request: &RebalanceRequest) -> Result<RebalanceBook, RebalanceBroken> {
        let core = self.core;
        let m = self.mount;
        let config = &core.hot.config.price_config;
        let mut legs = Vec::with_capacity(request.legs.len());
        let mut first: Option<(usize, Symbol)> = None;
        let mut commission_rate = 0.0_f64;
        for want in &request.legs {
            let at = core
                .rebalance_leg(m, want.leg)
                .ok_or(RebalanceBroken::Undeclared { leg: want.leg })?;
            let e = core.engine(at.engine);
            let key = vike_model::InstrumentKey { venue: at.venue, symbol: at.symbol };
            let position = core.mount_row_held(m, at.engine, key);
            let price = e.resolved_position_price(key, position, config).unwrap_or(f64::NAN);
            let value = e.account.base_value_of_key(at.symbol);
            commission_rate = commission_rate.max(taker_rate(e.commission_schedule, value, price));
            legs.push(RebalanceBookLeg {
                leg: want.leg,
                account: Symbol::new(&core.account_key(at.engine).word()),
                weight: want.weight,
                position,
                price,
                value,
                rate: e.account.quote_rate_of(at.symbol),
                grid: e.gate.limits.grid_for(at.symbol),
                margin_mode: e.account.default_margin_mode_of(&at.symbol),
                margin_rate: e.gate.limits.initial_margin_for(at.symbol).unwrap_or(1.0),
            });
            first.get_or_insert((at.engine, at.symbol));
        }
        let own = core.mount_engine(m);
        let equity = core.engine(own).sizing_equity(core.seed_of(own), config);
        let (engine, symbol) = match first {
            Some(first) => first,
            None => (own, core.cold.mount_vs[m].symbol),
        };
        let e = core.engine(engine);
        let max_leverage = core.cold.mount_budget[m].and_then(|b| b.max_leverage);
        // the gate's buying power as it judges an opening order (`Engine::risk_context`): no closing credit
        let buying_power = e.gate.limits.initial_margin_for(symbol).map(|imr| {
            let spend = e.sizing_equity(core.seed_of(engine), config);
            let used = e.gate_margin_used(config, imr, &OrderIdKey::EMPTY);
            let free = e.gate.limits.required_free_buying_power_percent;
            vike_model::free_buying_power(spend, used, 0.0, free)
        });
        Ok(RebalanceBook {
            equity,
            // the law's one figure, as the simulator reads it: the account's equity less its holdings
            free_cash: rebalance_free_cash(
                e.resolved_equity(core.seed_of(engine), config),
                &mut rebalance_holdings(e, config),
            ),
            commission_rate,
            max_leverage,
            mount_gross: if max_leverage.is_some() { core.mount_gross_notional(m) } else { 0.0 },
            buying_power,
            legs,
            ..RebalanceBook::default()
        })
    }

    /// The id names an order of the mount with no end yet: a live one its engine holds (`order_works`), one the core
    /// holds for its parent or its release, or one a previous session left resting that no reconcile pass has judged
    /// yet (a restored law waits for its adopted children). Found by `(mount, id)` in the core's index while the order
    /// has no end, else, for a child, by the key its drain minted (`WorkingRebalance::children`: a restart that restored
    /// no line of it), so a restored law waits for its children's ends (spec §3.3). Every store is asked by the key, the
    /// ownership file's entries too.
    ///
    /// How often: once per child id a law asks after at a boundary pass while a rebalance is in flight.
    fn works(&self, order: OrderStrategyId) -> bool {
        let core = self.core;
        let order_works = |key: OrderIdKey| {
            core.order_works(key)
                || core.held_leg_of_key(key).is_some()
                || core.held_release_of_key(key).is_some()
                || (core.rare & RARE_RESTORED_ORDERS != 0 && core.restored_holds_key(key))
        };
        if let Some(o) = core
            .hot
            .orders
            .id_order(self.mount, order)
            .filter(|&o| core.hot.orders.get(o).is_some())
        {
            return order_works(core.key_of_leg(o));
        }
        let Some(mount_id) = core.hot.mount_ids.get(self.mount) else { return false };
        core.working_rebalance(mount_id).is_some_and(|w| {
            w.children.iter().any(|c| c.id == Some(order) && order_works(c.order_client_id))
        })
    }

    /// The ids of EVERY working order of the mount on `leg` (on its engine's book, emulated, or held by the core) whose
    /// reduce-only flag is `reduce_only`, in the order the mount placed them (by id: a mount mints them in that order).
    /// An inherent verb's order has no id, so it is not listed and wave 0 leaves it working, as the simulator does.
    ///
    /// How often: once per leg a law's first wave asks after at a boundary pass while a rebalance is in flight.
    fn working_on(&self, leg: Symbol, reduce_only: bool) -> Vec<OrderStrategyId> {
        let core = self.core;
        let m = self.mount;
        let Some(at) = core.rebalance_leg(m, leg) else { return Vec::new() };
        let registry = &core.engine(at.engine).registry;
        let mut found: Vec<OrderStrategyId> = core
            .hot
            .orders
            .mount_ids(m)
            .filter_map(|(id, order)| {
                core.hot.orders.get(order)?;
                let key = core.hot.orders.key(order)?;
                let request = registry
                    .get(&key)
                    .filter(|mo| {
                        mo.status.is_live() && mo.status != vike_model::OrderStatus::PendingCancel
                    })
                    .map(|mo| &mo.request)
                    .or_else(|| core.cold.emulated.working.get(order).map(|p| &p.request))
                    .or_else(|| core.cold.held_orders.get(order))
                    .or_else(|| core.cold.held_releases.get(order).map(|h| &h.request))?;
                (request.symbol == at.symbol && request.reduce_only == reduce_only).then_some(id)
            })
            .collect();
        found.sort_unstable();
        found
    }
}

/// The book a restart hands back (`CoreConfig::rebalances`: the latest `Snapshot`'s, moved by its tail's steps), as the
/// core works it again (spec §3.3): each law read from its saved state (`None` when it does not read: the node ends it
/// at its first boundary, nothing placed), its children's ids named back to it in the order they were placed
/// (`RebalanceLaw::placed`: its state was saved before they were placed), and marked restored, so its first boundary
/// with its strategy mounted tells it (`RebalanceLaw::restored`, ruling 2). A replay core holds the same book and
/// drives none.
///
/// How often: once per boot, at assembly.
pub(crate) fn restored_rebalances(
    saved: Vec<vike_journal::JournalSnapshotRebalance>,
) -> Vec<CoreRebalance> {
    saved
        .into_iter()
        .map(|s| {
            let mut law = RebalanceLaw::from_document(&s.law);
            if let Some(law) = law.as_mut() {
                for id in s.children.iter().filter_map(|c| c.id) {
                    law.placed(id);
                }
            }
            let w = WorkingRebalance {
                label: s.label,
                id: s.id,
                state: s.law,
                law,
                restored: true,
                ended_by: None,
                children: s.children,
            };
            CoreRebalance { mount_id: s.mount_id, work: RebalanceWork::Working(Box::new(w)) }
        })
        .collect()
}

/// What the account of `e` holds, as [`rebalance_free_cash`] takes it out of the equity (the simulator's
/// `OrderBrokerSimulator::rebalance_free_cash` lists its own alike): each symbol once, at its resolved price, its
/// positions' sizes (both sides of a hedged book) and what its live orders commit (`vike_risk::committed_quantity`
/// of each, summed compensated), the whole notional on a `Cash` symbol and its initial-margin rate's share on any other.
/// A symbol with no price claims nothing here: the gate's own cash rule (`Engine::cash_overbuy_denial`) still judges
/// every buy.
///
/// How often: once per rebalance book read (`RebalanceView`'s `book`).
fn rebalance_holdings<C: ExecutionClient>(
    e: &Engine<C>,
    config: &vike_execution::PriceBoardConfig,
) -> Vec<RebalanceHolding> {
    // each row's venue typed where it entered: a position key's, an order's word read once (a word that is no venue
    // prices nothing, as the board holds no cell under one)
    let mut rows: Vec<(Option<vike_model::Venue>, Symbol, f64, Vec<f64>)> = Vec::new();
    let mut row = |venue: Option<vike_model::Venue>, symbol: Symbol| match rows
        .iter()
        .position(|r| r.1 == symbol)
    {
        Some(at) => at,
        None => {
            rows.push((venue, symbol, 0.0, Vec::new()));
            rows.len() - 1
        }
    };
    let mut held: Vec<(usize, f64)> = Vec::new();
    for ((key, _side), entry) in &e.account.positions {
        if entry.size != 0.0 {
            held.push((row(Some(key.venue), key.symbol), entry.size.abs()));
        }
    }
    let mut committed: Vec<(usize, f64)> = Vec::new();
    for mo in e.registry.live() {
        let r = mo.request;
        let on = if r.symbol.is_empty() { e.symbol } else { r.symbol };
        let venue = Some(r.venue);
        let position = e.position_and_average_of_key(on, vike_model::events::PositionSide::Both).0;
        let left = r.qty - mo.filled_qty;
        if mo.status.is_live()
            && let Some(q) =
                vike_risk::committed_quantity(left, r.side, position, || e.gate.limits.lot_for(on))
        {
            committed.push((row(venue, on), q));
        }
    }
    for (at, size) in held {
        rows[at].2 += size;
    }
    for (at, q) in committed {
        rows[at].3.push(q);
    }
    rows.into_iter()
        .filter_map(|(venue, symbol, position, committed)| {
            let name = symbol.as_str();
            let key = vike_model::InstrumentKey { venue: venue?, symbol };
            let price = e.resolved_position_price(key, position, config)?;
            let cash = e.account.default_margin_mode_of(name) == vike_model::MarginMode::Cash;
            let rate =
                if cash { 1.0 } else { e.gate.limits.initial_margin_for(symbol).unwrap_or(1.0) };
            Some(RebalanceHolding {
                symbol,
                value: e.account.contract_value_of_key(symbol),
                price,
                position,
                committed: vike_math::summation::compensated_sum(committed),
                rate,
            })
        })
        .collect()
}

/// Whether a reduction of `law` filled: a leg one of its wave-1 children reduced holds another position at the release
/// than at the plan (`RebalanceLaw::at_plan`, `at_release`).
///
/// How often: once per carry of a law's acts out of its reducing phase.
fn reduced(law: &RebalanceLaw) -> bool {
    let at = |rows: &[(Symbol, f64)], leg: Symbol| rows.iter().find(|r| r.0 == leg).map(|r| r.1);
    law.children
        .iter()
        .filter(|c| c.reduce_only)
        .any(|c| at(&law.at_plan, c.leg) != at(&law.at_release, c.leg))
}

/// The taker commission as a fraction of notional a fit charges each increase (`RebalanceBook::commission_rate`): a rate schedule's
/// own rate; a per-share, underlying or probability schedule's commission of one unit over that unit's notional. A floor per
/// order is the buffer's to cover.
///
/// How often: once per leg of a rebalance book read.
fn taker_rate(
    commission: Option<vike_model::CommissionSchedule>,
    value: vike_model::ContractValue,
    price: f64,
) -> f64 {
    use vike_model::CommissionSchedule as F;
    let rate = match commission {
        None | Some(F::Free) => 0.0,
        Some(F::PercentMakerTaker { taker_bps, .. }) => taker_bps / 10_000.0,
        Some(F::BpsWithFloor { bps, .. }) => bps / 10_000.0,
        Some(
            schedule @ (F::PerShareWithFloor { .. }
            | F::PercentOfUnderlying { .. }
            | F::ProbabilityScaled { .. }),
        ) => schedule.commission_on(false, 1.0, price, value) / value.gross_notional(1.0, price),
    };
    if rate.is_finite() && rate >= 0.0 { rate } else { 0.0 }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The drain's arm for a strategy's REBALANCE (the module doc's "Asked"): a leg the mount did not declare, or a
    /// request the law's plan refuses on the book now, refuses it whole, nothing journaled or sent; else it is journaled
    /// write-ahead and waits for the next boundary.
    ///
    /// How often: once per strategy's rebalance request at its mount's drain; never for any other order.
    #[cold]
    #[inline(never)]
    pub(crate) fn drain_rebalance(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        request: RebalanceRequest,
        now: i64,
    ) {
        // a mount on trade-count bars rebalances nothing yet (the owner's Т3), refused first, as the backtest refuses it
        let counted = matches!(
            self.mount_interval(mount_index),
            Some(vike_marketdata::interval::BarInterval::Trades(_))
        );
        // each leg names its symbol by the core's key (`RebalanceLeg::leg`), routed by handle
        let broken =
            match request.legs.iter().find(|l| {
                self.resolve_intent_key(mount_index, Some(l.leg), symbol, venue).is_none()
            }) {
                _ if counted => Some(RebalanceBroken::CountBars),
                Some(leg) => Some(RebalanceBroken::Undeclared { leg: leg.leg }),
                None => self.rebalance_refusal(mount_index, &request),
            };
        if let Some(broken) = broken {
            let refusal = DrainRefusal::rebalance(&broken);
            self.deny_intent(mount_index, venue, symbol, request.id, refusal, now);
            return;
        }
        // WRITE-AHEAD, as `apply_strategy_intent` journals a strategy's every intent: a replay core answers it in
        // words (`apply_intent_routed`) and rebuilds its book from the steps below it.
        if self.cold.journal.is_some() {
            let route_key = self.journal_replay_route_key(self.mount_engine(mount_index));
            let mount_id = self.hot.mount_ids.slot(mount_index);
            let intent = OrderIntent::Rebalance(Box::new(request.clone()));
            let mut refused = None;
            if let Some(journal) = self.cold.journal.get_mut() {
                let held = journal.deferred_submits().is_some();
                match journal.append_strategy_submit(now, mount_id, &intent, route_key) {
                    Ok(_) => self.cold.journaled_since_snap += u64::from(!held),
                    Err(e) => refused = Some(e.to_string()),
                }
            }
            // a request with no write-ahead record is not worked: refused, nothing sent (decision 0302)
            if let Some(e) = refused {
                tracing::error!(
                    target: "vike_core::core",
                    mount_id = %mount_id,
                    rebalance = %rebalance_name(&request),
                    error = %e,
                    "a rebalance's write-ahead record was refused: it is not worked, nothing is sent"
                );
                let why = RefusalCoreDrain::RebalanceUnjournaled { error: e };
                let refusal = DrainRefusal::of(RefusalOrderDenial::BrokenRebalance, &why);
                let id = request.id;
                self.deny_intent(mount_index, venue, symbol, id, refusal, now);
                return;
            }
        }
        let mount_id = self.hot.mount_ids.slot(mount_index);
        self.cold.rebalances.push(CoreRebalance {
            mount_id,
            work: RebalanceWork::Asked { request: Box::new(request), cancelled: false },
        });
        // the boundary accepts it (`RARE_WORKS_ORDERS`)
        self.rare |= RARE_WORKS_ORDERS;
        self.hot.dirty = true;
    }

    /// Why the law refuses `request` of mount `m` WHOLE on the book now, or `None`: `RebalanceLaw::accept`'s own
    /// refusal, asked at the drain (the acts it would carry are dropped: the seam is only read), so a broken request is
    /// refused there, unjournaled (spec §3.1), and a journaled one is refused at its boundary only when the book moved
    /// in between.
    ///
    /// How often: once per strategy's rebalance request whose legs the mount declared, at its drain.
    fn rebalance_refusal(&self, m: usize, request: &RebalanceRequest) -> Option<RebalanceBroken> {
        let view = RebalanceView { core: self, mount: m };
        RebalanceLaw::accept(request.clone(), &view, Vec::new()).err()
    }

    /// The boundary drive (`run_loop`, a live core only): the requests asked since the last pass, in order (each
    /// replacing its mount's rebalance in flight), then every law in flight, in book order: a restart told, an
    /// external end carried, or one step. The deliveries its drains caused go out before it returns.
    ///
    /// **A sandboxed mount's work waits while one of its events is in flight** (decision 0313 as amended 2026-12-21,
    /// [`crate::MintGate`]): its turn at its gate is taken first and held over the pass; refused, its asks and its law
    /// stay as they are for a later pass, nothing of them minted. `only`: the pass of that mount alone, the turn its
    /// gate owes it (`apply_mount_reply`); `None`: every mount's.
    ///
    /// How often: once per drain-loop boundary pass while a rebalance is asked or in flight (`RARE_WORKS_ORDERS`), and
    /// once per sandboxed mount's reply that opens a turn the core waited for; never on a replay core.
    #[cold]
    #[inline(never)]
    pub(crate) fn drive_rebalances(&mut self, only: Option<MountId>, now: i64) {
        // a panic mid-carry (`run_guarded`) leaves the flags set: no step of this pass is carried yet
        self.cold.rebalance_carrying = false;
        self.cold.rebalance_cancelling = false;
        // the gates of the live mounts with work here, each read off its slot once: a mount that is not live mints
        // nothing (`tell_rebalance` is not reached), so its end never waits
        let mut gates: Vec<(MountId, std::sync::Arc<crate::MintGate>)> = Vec::new();
        for r in &self.cold.rebalances {
            if only.is_some_and(|o| o != r.mount_id) || gates.iter().any(|(m, _)| *m == r.mount_id)
            {
                continue;
            }
            if let Some(gate) = self.live_mount(r.mount_id).and_then(|slot| self.mint_gate_of(slot))
            {
                gates.push((r.mount_id, std::sync::Arc::clone(gate)));
            }
        }
        let (mut turns, mut waits) = (Vec::new(), Vec::new());
        for (mount_id, gate) in &gates {
            match gate.turn() {
                Some(turn) => turns.push((*mount_id, turn)),
                None => waits.push(*mount_id),
            }
        }
        let skips =
            |mount_id: MountId| only.is_some_and(|o| o != mount_id) || waits.contains(&mount_id);
        let (asks, working): (Vec<CoreRebalance>, Vec<CoreRebalance>) =
            std::mem::take(&mut self.cold.rebalances)
                .into_iter()
                .partition(|r| matches!(r.work, RebalanceWork::Asked { .. }) && !skips(r.mount_id));
        self.cold.rebalances = working;
        for ask in asks {
            match ask.work {
                RebalanceWork::Asked { request, cancelled: false } => {
                    self.accept_rebalance(ask.mount_id, *request, now)
                }
                RebalanceWork::Asked { request, cancelled: true } => {
                    self.cancel_asked_rebalance(ask.mount_id, *request, now)
                }
                RebalanceWork::Working(_) => {}
            }
        }
        let ids: Vec<MountId> =
            self.cold.rebalances.iter().map(|r| r.mount_id).filter(|&id| !skips(id)).collect();
        for mount_id in ids {
            self.drive_rebalance(mount_id, now);
        }
        // each turn ends with the counter its pass left: the mount's next event mints above it
        for (mount_id, turn) in turns {
            let slot = self.live_mount(mount_id);
            turn.end(slot.and_then(|m| self.hot.mount_order_ids.get(m)).and_then(|ids| ids.last()));
        }
        self.dispatch_applied_fills();
    }

    /// Whether slot `slot`'s gate holds a turn the core waited for and can take now ([`crate::MintGate::waited`]): a reply
    /// of the mount just opened it.
    ///
    /// How often: once per sandboxed mount's reply while a rebalance is in flight.
    pub(crate) fn mint_turn_waited(&self, slot: usize) -> bool {
        self.mint_gate_of(slot).is_some_and(|g| g.waited())
    }

    /// Slot `slot`'s mint gate (`StrategyMounted`'s): `None` for an in-process mount, or a slot that is empty.
    ///
    /// How often: a few times per rebalance per boundary pass while one is in flight, and once per refusal id minted
    /// for one.
    fn mint_gate_of(&self, slot: usize) -> Option<&std::sync::Arc<crate::MintGate>> {
        self.hot.mounts.get(slot)?.as_ref()?.strategy.mint_gate()
    }

    /// Accept `request` of mount `mount_id` (the module doc's "Accept"); a mount that is gone drops it (the node's end).
    /// A request the drain journaled and this boundary refuses or drops ends in ONE journaled step under its id, so
    /// the boot restore never files it again (`vike_journal::fold::tail::live_rebalances` reads a `StrategySubmit` no step
    /// followed as never accepted): its strategy hears one terminal, the refusal's `Denied` (the step's apply finds
    /// no law of that id, so it tells nothing more), or nothing for a mount that is gone.
    ///
    /// How often: once per rebalance request a boundary pass takes up.
    fn accept_rebalance(&mut self, mount_id: MountId, request: RebalanceRequest, now: i64) {
        let (label, id, name) = (request.label.clone(), request.id, rebalance_name(&request));
        let Some(m) = self.live_mount(mount_id) else {
            let why = "dropped: its strategy is not mounted".to_string();
            let end = RebalanceEnd::by_node(&RebalanceEnded::Stopped { name, why });
            self.rebalance_step(mount_id, (&label, id), RebalanceVerb::End(end));
            return;
        };
        let waits = self.supersede_rebalance(m, mount_id, now);
        let accepted =
            RebalanceLaw::accept(request, &RebalanceView { core: &*self, mount: m }, waits);
        match accepted {
            Err(broken) => {
                let why = format!("refused at its accept: {broken}");
                let end = RebalanceEnd::by_node(&RebalanceEnded::Stopped { name, why });
                self.rebalance_step(mount_id, (&label, id), RebalanceVerb::End(end));
                let leg = self.cold.mount_vs[m].symbol;
                let venue = self.mount_venue(m);
                self.deny_intent(m, venue, leg, id, DrainRefusal::rebalance(&broken), now);
            }
            Ok((law, acts)) => {
                self.tell_rebalance(m, id, OrderEventKind::Accepted);
                self.carry_rebalance(m, mount_id, None, &law, acts, &[], now);
            }
        }
    }

    /// Ruling 3: a new request of mount `m` REPLACES the rebalance in flight there, which ends `Canceled` by its user
    /// (`CancelCause::User`), its working children cancelled; returns the ids it cancelled (what an accepted new law
    /// waits for). Nothing in flight, nothing done.
    ///
    /// How often: once per rebalance request a boundary pass takes up for a mount (a new one replaces the one in
    /// flight).
    fn supersede_rebalance(
        &mut self,
        m: usize,
        mount_id: MountId,
        now: i64,
    ) -> Vec<OrderStrategyId> {
        let Some(w) = self.working_rebalance(mount_id) else { return Vec::new() };
        match w.law.clone() {
            Some(before) => {
                let mut old = before.clone();
                let acts = old.end_by(&RebalanceView { core: &*self, mount: m });
                let waits = acts
                    .iter()
                    .filter_map(|act| match act {
                        RebalanceAct::Cancel(order) => Some(*order),
                        RebalanceAct::Place(_)
                        | RebalanceAct::Deny { .. }
                        | RebalanceAct::End(_) => None,
                    })
                    .collect();
                self.carry_rebalance(m, mount_id, Some(&before), &old, acts, &[], now);
                waits
            }
            None => {
                let (label, id) = (w.label.clone(), w.id);
                self.rebalance_step(mount_id, (&label, id), RebalanceVerb::End(by_user()));
                Vec::new()
            }
        }
    }

    /// A request its strategy cancelled by its id before its boundary accepted it (spec row 17, as the simulator ends
    /// it): its ask still REPLACED the rebalance in flight (ruling 3, as the simulator's boundary replaces it), then it
    /// ends `Canceled` by its user (`CancelCause::User`), journaled (so a restore never files it) and heard once,
    /// nothing of it sent. A mount that is gone hears nothing; the end is journaled all the same.
    ///
    /// How often: once per rebalance request its strategy cancelled by its id before its boundary took it up.
    fn cancel_asked_rebalance(&mut self, mount_id: MountId, request: RebalanceRequest, now: i64) {
        let (label, id) = (request.label, request.id);
        let m = self.live_mount(mount_id);
        if let Some(m) = m {
            let _ = self.supersede_rebalance(m, mount_id, now);
        }
        // the step's apply finds no law of the id, so it tells nothing: the strategy hears this one end
        let end = by_user();
        let heard = end.heard();
        self.rebalance_step(mount_id, (&label, id), RebalanceVerb::End(end));
        if let Some(m) = m {
            self.tell_rebalance(m, id, heard);
        }
    }

    /// One law's boundary pass (the module doc's "Drive"). A law whose mount is not mounted waits for it, unless a
    /// cancel ended it (its unmount), which ends it with nothing more sent.
    ///
    /// How often: once per rebalance in flight per boundary pass.
    fn drive_rebalance(&mut self, mount_id: MountId, now: i64) {
        let mount = self.live_mount(mount_id);
        let Some(w) = self.working_rebalance(mount_id) else { return };
        let (label, id, restored, before) = (w.label.clone(), w.id, w.restored, w.law.clone());
        let name = named(&label, id);
        // an unmount's end is carried with its mount gone; any other law waits for its strategy
        let ended_by = match (mount, w.ended_by.is_some()) {
            (None, false) => return,
            (_, true) => self.working_rebalance_mut(mount_id).and_then(|w| w.ended_by.take()),
            (Some(_), false) => None,
        };
        let (m, before) = match (mount, before, ended_by) {
            (Some(m), Some(before), Some(reached)) => {
                let mut law = before.clone();
                let acts = law.end_by(&RebalanceView { core: &*self, mount: m });
                return self.carry_rebalance(m, mount_id, Some(&before), &law, acts, &reached, now);
            }
            (_, _, Some(_)) => {
                return self.rebalance_step(mount_id, (&label, id), RebalanceVerb::End(by_user()));
            }
            (None, ..) => return,
            (Some(_), None, None) => {
                // decision 0275's rule: a saved state that EXISTS and does not read ends it, nothing more placed
                tracing::error!(
                    target: "vike_core::core",
                    mount_id = mount_id.name(),
                    rebalance = %name,
                    "a rebalance's saved state does not read: it ends, and nothing more is placed"
                );
                let why = "restored state unreadable: nothing more is sent".to_string();
                let end = RebalanceEnd::by_node(&RebalanceEnded::Stopped { name, why });
                return self.rebalance_step(mount_id, (&label, id), RebalanceVerb::End(end));
            }
            (Some(m), Some(before), None) => (m, before),
        };
        let mut law = before.clone();
        let mut acts = Vec::new();
        if restored {
            // told once, at its first boundary with its strategy mounted (ruling 2)
            if let Some(w) = self.working_rebalance_mut(mount_id) {
                w.restored = false;
            }
            acts = law.restored();
        }
        if !acts.iter().any(|a| matches!(a, RebalanceAct::End(_))) {
            acts.extend(law.drive(&RebalanceView { core: &*self, mount: m }));
        }
        self.carry_rebalance(m, mount_id, Some(&before), &law, acts, &[], now);
    }

    /// Carry out `acts` of mount `m`'s law `law` (`before`: the state its book held, `None` at its accept), in order
    /// (the module doc's "Drive" and "Journal"): its new state journaled first unless it ended, then each act through
    /// the mount's own seam; a cancel of a child in `reached` is not sent again. Each child placed is named back to the
    /// law by the id its `place` returned, a refused one included, in act order, through the `Children` step journaled
    /// after them (`apply_rebalance_step`).
    ///
    /// How often: once per law's acts carried: its accept, a superseded or ended law, and each boundary pass that steps
    /// it.
    fn carry_rebalance(
        &mut self,
        m: usize,
        mount_id: MountId,
        before: Option<&RebalanceLaw>,
        law: &RebalanceLaw,
        acts: Vec<RebalanceAct>,
        reached: &[OrderStrategyId],
        now: i64,
    ) {
        let (label, id) = (law.request.label.as_str(), law.request.id);
        let ends = acts.iter().any(|a| matches!(a, RebalanceAct::End(_)));
        if !ends && before != Some(law) {
            let state = law.to_document();
            self.rebalance_step(mount_id, (label, id), RebalanceVerb::State(state));
        }
        // a `fill = "close"` mount on a paper book: every child it places fills at the close of the bar it was decided on,
        // below, as the simulator's close pass fills them (spec §3.4 row 20)
        let at_close = self.closes_on_paper(m);
        // a RELEASE (the increases sent once every reduction ended) after a reduction FILLED: what it places is named to a
        // paper book below, to meet the open that fill was at (spec §3.4). With no reduction filled (each refused at its
        // intake, or cancelled) there is no such open: the increases are ordinary orders placed after the bar, filled at
        // the next open, as the simulator fills a release at intake (`reduced`)
        let releasing = !at_close
            && before.is_some_and(|b| b.phase == RebalancePhase::Reducing)
            && reduced(law);
        let mut released = Vec::new();
        // a `fill = "close"` mount's children, by key in act order, to meet the close below
        let mut closing = Vec::new();
        // each child placed, by its id and the order client id its drain minted (none for one its drain refused), in
        // act order: journaled after them, what names them back to the law and what a restart finds them by
        let mut placed: Vec<vike_execution::RebalanceChildRef> = Vec::new();
        self.cold.rebalance_carrying = true;
        // what the children place is filed with the rebalance's id beside its own (`own_order`, `deny_legs_as`)
        self.cold.placing_rebalance.with(&mut self.rare, |p| *p = id);
        // a gated mount's: each child's id is recorded on it before its drain sends it (`MintGate::record`)
        let gate = self.mint_gate_of(m).cloned();
        for act in acts {
            match act {
                RebalanceAct::Cancel(child) if reached.contains(&child) => {}
                RebalanceAct::Cancel(child) => {
                    // the law's own cancel and nothing else: this hook runs its verb and the mount's drain, and
                    // delivers nothing, so no strategy's cancel is drained under it (an `End` act below delivers)
                    self.cold.rebalance_cancelling = true;
                    self.rebalance_hook(m, now, |b| OrderBroker::cancel(b, child));
                    self.cold.rebalance_cancelling = false;
                }
                RebalanceAct::Place(child) => {
                    let mut minted = None;
                    self.rebalance_hook(m, now, |b| {
                        let market = OrderPlacement::Market;
                        let (side, qty) = (child.side, child.qty);
                        // the law refused an undeclared leg (`RebalanceBroken::Undeclared`); `""` is the mount's own
                        let leg = if child.leg.is_empty() {
                            SymbolId::OWN
                        } else {
                            OrderBroker::symbol_id(b, child.leg).unwrap_or(SymbolId::UNTRADED)
                        };
                        let child_id = OrderBroker::place(
                            b,
                            leg,
                            &child.label,
                            side,
                            qty,
                            market,
                            child.reduce_only,
                        );
                        if let Some(gate) = &gate {
                            gate.record(child_id);
                        }
                        minted = Some(child_id);
                    });
                    // the slot is gone (a hook's panic): nothing was placed, and nothing is named
                    let Some(child_id) = minted else { continue };
                    // the key its mint filed beside its facts (`key_of_leg`), empty for a number freed since
                    let order_client_id = self
                        .hot
                        .orders
                        .id_order(m, child_id)
                        .map_or(OrderIdKey::EMPTY, |o| self.key_of_leg(o));
                    if !order_client_id.is_empty() {
                        if at_close {
                            closing.push(order_client_id);
                        } else if releasing && !child.reduce_only {
                            released.push(order_client_id);
                        }
                    }
                    placed.push(vike_execution::RebalanceChildRef {
                        label: child.label,
                        reduce_only: child.reduce_only,
                        order_client_id,
                        id: Some(child_id),
                    });
                }
                RebalanceAct::Deny { leg, label: _, denial, refusal } => {
                    let (venue, symbol) = match self.rebalance_leg(m, leg) {
                        Some(at) => (at.venue, at.name),
                        None => (self.mount_venue(m), leg),
                    };
                    // a leg the law sends nothing on takes the mount's next id, as the simulator's does
                    let denied = self.mint_order_id(m);
                    let refusal = DrainRefusal::of(denial, &refusal);
                    self.deny_intent(m, venue, symbol, Some(denied), refusal, now);
                }
                RebalanceAct::End(end) => {
                    self.rebalance_step(mount_id, (label, id), RebalanceVerb::End(end));
                }
            }
        }
        self.cold.placing_rebalance.with(&mut self.rare, |p| *p = None);
        self.cold.rebalance_carrying = false;
        if !placed.is_empty() {
            self.rebalance_step(mount_id, (label, id), RebalanceVerb::Children(placed));
        }
        if !closing.is_empty() {
            let width = self.mount_bar_ms(m);
            self.fill_children_on_paper(closing, Some(width));
            // their terminals are in the registry now: the law hears them in this same pass, before the next bar's
            // hooks, so a release is placed and filled at that close too (P7b), or the rebalance ends
            self.drive_rebalance(mount_id, now);
        } else if !released.is_empty() {
            self.fill_children_on_paper(released, None);
        }
    }

    /// A rebalance's children on an engine whose fills the core makes (`CoreThread::core_simulates_fills`: a stated
    /// PAPER engine, or a history core's) fill at a point of the last bar their book was shown, each engine's
    /// book handed the ones it holds, and what fills folds and is delivered; a real venue's engine is never told.
    /// `close: None` is a release's increases meeting the OPEN their reductions filled at (spec §3.4, the simulator's
    /// release at the step's open, `ExecutionClient::fill_at_open`); `Some(width)` is every child of a `fill = "close"`
    /// mount meeting that bar's CLOSE, stamped at its end (spec §3.4 row 20, the simulator's close pass and its release
    /// after it, `ExecutionClient::fill_at_close`). On a bar-clock book they would otherwise wait for the next bar; a
    /// quote-clock book met them at its standing quote already, so nothing named rests there.
    ///
    /// How often: once per carry whose children an engine of the core's own fills holds (a paper engine's or a history
    /// core's): a release after a filled reduction, or a `fill = "close"` mount's step.
    fn fill_children_on_paper(&mut self, children: Vec<OrderIdKey>, close: Option<i64>) {
        let mut by_engine: Vec<(usize, Vec<OrderIdKey>)> = Vec::new();
        for id in children {
            // the engine whose registry holds it (a core of one engine keeps no name row to ask)
            let Some(e) = self.engines_holding_key(id).next() else { continue };
            if !self.core_simulates_fills(e) {
                continue;
            }
            match by_engine.iter_mut().find(|(at, _)| *at == e) {
                Some((_, ids)) => ids.push(id),
                None => by_engine.push((e, vec![id])),
            }
        }
        if by_engine.is_empty() {
            return;
        }
        for (e, ids) in by_engine {
            match close {
                None => self.engine_mut(e).client.fill_at_open(&ids),
                Some(width) => self.engine_mut(e).client.fill_at_close(&ids, width),
            }
        }
        // made where the simulator makes them: a release at the bar's open, a close mount's children at its close
        let mode = match close {
            None => vike_model::FillMode::NextOpen,
            Some(_) => vike_model::FillMode::Close,
        };
        self.pump_client_as(mode);
        self.dispatch_applied_fills();
    }

    /// One step of the rebalance labelled `label` with id `id` through the core's own command door, so it is journaled
    /// write-ahead and re-applied by a replay core ([`Self::apply_rebalance_step`]).
    ///
    /// How often: once per rebalance transition: a saved state, the children a step placed, an end.
    fn rebalance_step(
        &mut self,
        mount_id: MountId,
        (label, id): (&str, Option<OrderStrategyId>),
        verb: RebalanceVerb,
    ) {
        let step = RebalanceStep { mount_id, label: label.to_string(), verb, id };
        let _ = self.handle(Ingest::Command(Command::Rebalance(Box::new(step))));
    }

    /// Mount `m`'s own `LiveBroker` over its own series, `verb` written into it, then its one drain: every gate of a
    /// hand-placed order (`step_mount_hook_any`, the hook a sandboxed mount's reply is applied through).
    ///
    /// How often: once per child a law places or cancels.
    fn rebalance_hook(&mut self, m: usize, now: i64, verb: impl FnOnce(&mut LiveBroker)) {
        if self.hot.mounts[m].is_none() {
            return;
        }
        self.step_mount_hook_any(m, None, now, |_, _, ctx| verb(ctx));
    }

    /// The cause a cancel lowered now is sent for (decision 0339): the rebalance law's own
    /// (`CancelCause::Rebalance`) while it carries one `Cancel` act ([`CoreCold::rebalance_cancelling`], set around that
    /// act's hook in [`Self::carry_rebalance`]), else its user's. Narrower than [`CoreCold::rebalance_carrying`] on
    /// purpose: the carry's `End` act delivers the rebalance's end to its strategy, whose own cancel from that hook is
    /// its user's. Read where the cancel is lowered, never passed down to it: [`Self::cancel_by_number`] and the
    /// `Cancel` / `CancelBatch` arms of [`Self::apply_intent_routed`].
    /// How often: once per cancel lowered at those places while the core works an order of its own
    /// (`RARE_WORKS_ORDERS`: a rebalance, an emulated order, a close's take); never in a run that works none.
    #[cold]
    #[inline(never)]
    pub(crate) fn rebalance_cancel_cause(&self) -> vike_model::events::CancelCause {
        if self.cold.rebalance_cancelling {
            vike_model::events::CancelCause::Rebalance
        } else {
            vike_model::events::CancelCause::User
        }
    }

    /// [`Command::Rebalance`]'s arm, on a live core and a replay core alike: the book's one writer. A state replaces its
    /// mount's law of its id (or files it); the children a step placed join it and are named back to its law by their
    /// ids, in the order they were placed (`RebalanceLaw::placed`); an end takes that law out and is heard under its id
    /// by its mount, if mounted. A format-37 step (no id) names its mount's one rebalance. An end that finds no law of
    /// its id (a request its boundary refused or dropped, whose strategy heard its refusal or nothing) takes nothing out
    /// and tells nothing: it is the journal's word that the request is done.
    /// `#[inline(never)]`: one call site in `dispatch` (`crates/vike-core/CLAUDE.md`'s "Verifying a change here").
    ///
    /// How often: once per `Command::Rebalance` step: each transition a boundary pass sends through the command door,
    /// re-applied by a replay.
    #[cold]
    #[inline(never)]
    pub(crate) fn apply_rebalance_step(&mut self, step: RebalanceStep) {
        let RebalanceStep { mount_id, label, verb, id } = step;
        let at = self.cold.rebalances.iter().position(|r| {
            r.mount_id == mount_id && matches!(&r.work, RebalanceWork::Working(w) if w.is(id))
        });
        match verb {
            RebalanceVerb::State(state) => {
                let mut law = RebalanceLaw::from_document(&state);
                // the children it already placed stay its own, and its law knows them by their ids
                let children = match at.map(|i| &mut self.cold.rebalances[i].work) {
                    Some(RebalanceWork::Working(w)) => std::mem::take(&mut w.children),
                    Some(RebalanceWork::Asked { .. }) | None => Vec::new(),
                };
                if let Some(law) = law.as_mut() {
                    for child in children.iter().filter_map(|c| c.id) {
                        law.placed(child);
                    }
                }
                let work = RebalanceWork::Working(Box::new(WorkingRebalance {
                    label,
                    id,
                    state,
                    law,
                    restored: false,
                    ended_by: None,
                    children,
                }));
                match at {
                    Some(i) => self.cold.rebalances[i].work = work,
                    None => self.cold.rebalances.push(CoreRebalance { mount_id, work }),
                }
                self.rare |= RARE_WORKS_ORDERS;
            }
            RebalanceVerb::Children(placed) => {
                if let Some(RebalanceWork::Working(w)) =
                    at.map(|i| &mut self.cold.rebalances[i].work)
                {
                    if let Some(law) = w.law.as_mut() {
                        for child in placed.iter().filter_map(|c| c.id) {
                            law.placed(child);
                        }
                    }
                    w.children.extend(placed);
                }
            }
            RebalanceVerb::End(end) => {
                let ended = at.map(|i| self.cold.rebalances.remove(i)).is_some();
                if self.keeps_recent() {
                    let (rebalance, mount) = (named(&label, id), mount_id);
                    self.say_order_flow(match &end {
                        RebalanceEnd::Filled => {
                            NoteCoreOrderFlow::RebalanceFilled { rebalance, mount }
                        }
                        RebalanceEnd::Canceled { cause, .. } => {
                            let cause = cause.word();
                            NoteCoreOrderFlow::RebalanceEnded { rebalance, mount, cause }
                        }
                    });
                }
                // a replay core's mounts are its records' owners, inert: nobody hears it there
                if ended
                    && !self.hot.config.replay_core
                    && let Some(m) = self.live_mount(mount_id)
                {
                    self.tell_rebalance(m, id, end.heard());
                }
            }
        }
        self.hot.dirty = true;
    }

    /// Mount `m` hears `kind` under the rebalance's own id: an event of an order client id the core mints for it alone
    /// (a refusal id, as the drain's refusals are heard), routed to the mount that asked, its id riding ahead of
    /// delivery. A rebalance restored from a format-37 record (no id) takes its mount's next id here.
    ///
    /// How often: once per rebalance's accept or end its mount hears.
    fn tell_rebalance(
        &mut self,
        m: usize,
        rebalance: Option<OrderStrategyId>,
        kind: OrderEventKind,
    ) {
        let rebalance = match rebalance {
            Some(id) => id,
            None => self.mint_order_id(m),
        };
        let (id, order_client_id) = self.mint_refusal_id();
        // numbered by the key its mint built: nothing parsed
        let number = self.set_mount_of_refusal((&id, order_client_id), m);
        // a non-terminal event never queues its entry for the prune (`deny_modify_of_no_order`'s rule)
        if !kind.is_terminal() {
            self.hot
                .order_client_id_terminal
                .push_back_undelivered((number, self.hot.engine.now_ms));
        }
        let engine_index = self.mount_engine(m);
        let key = self.cold.mount_vs[m];
        self.engine_mut(engine_index).order_events.push(
            vike_execution::execution_engine::OrderEventOut {
                order_core_id: None,
                key,
                order_client_id,
                event: vike_model::OrderEvent {
                    order_strategy_id: Some(rebalance),
                    rebalance_strategy_id: None,
                    kind,
                },
            },
        );
        self.hot.dirty = true;
    }

    /// The book as the `Snapshot` carries it (`Snapshot.rebalances`): each law in flight with its saved state as its last
    /// step journaled it (a request not accepted yet is in no `Snapshot`: its `StrategySubmit` is journaled, and a
    /// restart before its accept ends it unheard). Empty, so no key, while none is worked.
    ///
    /// How often: once per `Snapshot` written (`write_snap`).
    pub(crate) fn rebalance_snap(&self) -> Vec<vike_journal::JournalSnapshotRebalance> {
        self.cold
            .rebalances
            .iter()
            .filter_map(|r| match &r.work {
                RebalanceWork::Working(w) => Some(vike_journal::JournalSnapshotRebalance {
                    mount_id: r.mount_id,
                    label: w.label.clone(),
                    id: w.id,
                    law: w.state.clone(),
                    children: w.children.clone(),
                }),
                RebalanceWork::Asked { .. } => None,
            })
            .collect()
    }

    /// The live mount slot whose id is `mount_id` (`None`: not mounted, every slot of a replay core).
    ///
    /// How often: a few times per rebalance per boundary pass while one is in flight.
    fn live_mount(&self, mount_id: MountId) -> Option<usize> {
        self.hot.mount_ids.live_slot(mount_id, &self.hot.mounts)
    }

    /// Mount `m`'s venue (its engine's, for a slot a hook's panic emptied).
    ///
    /// How often: once per rebalance refused, accepted or ended, and once per leg it sends nothing on.
    fn mount_venue(&self, m: usize) -> vike_model::Venue {
        match self.hot.mounts[m].as_ref() {
            Some(mount) => mount.venue,
            None => self.engine(self.mount_engine(m)).venue,
        }
    }

    /// Mount `mount_id`'s law in flight.
    ///
    /// How often: a few times per rebalance per boundary pass while one is in flight.
    fn working_rebalance(&self, mount_id: MountId) -> Option<&WorkingRebalance> {
        self.cold.rebalances.iter().find_map(|r| match &r.work {
            RebalanceWork::Working(w) if r.mount_id == mount_id => Some(&**w),
            _ => None,
        })
    }

    /// The drain's modify and cancel arms: `order` is mount `mount_index`'s rebalance in flight, by its own id, or one of
    /// its children, whether the child still works or ended (the owner's ruling of 2026-11-30, (а); the law decides that:
    /// `RebalanceLaw::names_child`): a modify is refused (`deny_modify_by_id`), a cancel ends the rebalance.
    ///
    /// How often: once per strategy's modify or cancel by id at its drain while a rebalance is in flight.
    #[cold]
    pub(crate) fn rebalance_names(&self, mount_index: usize, order: OrderStrategyId) -> bool {
        let Some(mount_id) = self.hot.mount_ids.get(mount_index) else { return false };
        let law = self.working_rebalance(mount_id).and_then(|w| w.law.as_ref());
        law.is_some_and(|law| law.request.id == Some(order) || law.names_child(order))
    }

    /// `apply_intent_routed`'s modify arm: the order keyed `key` is a child of its mount's rebalance in flight, so the
    /// modify (an operator's, by the id) is REFUSED (the owner's ruling of 2026-11-30, (а)) in
    /// `RefusalOrderDenial::RebalanceChild`'s words, its `OrderModifyRejected` in the ring; nothing reaches the venue. A
    /// WORKING child keeps its terms and its mount hears `ModifyDenied`; an ENDED one's refusal reaches the ring alone,
    /// its mount hears nothing of it. `false` iff it is no such child. The tradehub door cannot tell a child (no published order row carries
    /// its id or its rebalance), so this is the one refusal.
    ///
    /// How often: once per operator's modify while a rebalance is in flight.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_rebalance_child_modify(&mut self, key: OrderIdKey, now: i64) -> bool {
        if !self.is_rebalance_child(key) {
            return false;
        }
        let engine_index = self.engines_holding_key(key).next().unwrap_or(0);
        let denial = RefusalOrderDenial::RebalanceChild;
        let refused = (denial.to_string(), denial.checked_error());
        self.refuse_modify_as(engine_index, key, refused, now, Some(denial));
        true
    }

    /// Whether the order keyed `key` is a child of its mount's rebalance in flight: [`Self::refuse_rebalance_child_modify`]'s
    /// test, which an unheld modify's report asks too (`CoreThread::apply_answers_ended_modify`).
    ///
    /// How often: once per operator's modify, and once per ended modify's report, while a rebalance is in flight.
    #[cold]
    pub(crate) fn is_rebalance_child(&self, key: OrderIdKey) -> bool {
        let Some(order) = self.hot.orders.id_of_key(key) else { return false };
        let Some(m) = self.hot.orders.mount(order) else { return false };
        let (strategy_id, _) = self.hot.orders.strategy_ids(Some(order));
        strategy_id.is_some_and(|id| self.rebalance_names(m, id))
    }

    /// [`Self::working_rebalance`], to write.
    ///
    /// How often: once per rebalance pass that ends it, marks its end or files its children.
    fn working_rebalance_mut(&mut self, mount_id: MountId) -> Option<&mut WorkingRebalance> {
        self.cold.rebalances.iter_mut().find_map(|r| match &mut r.work {
            RebalanceWork::Working(w) if r.mount_id == mount_id => Some(&mut **w),
            _ => None,
        })
    }

    /// Where the leg `leg` of mount `m` trades: the drain's own resolution of a strategy's named symbol, its venue, its
    /// engine and the symbol its orders are sent with; `None` for a leg the mount did not declare.
    ///
    /// How often: once per leg of a rebalance book read, per child placed and per leg an end's scope tests.
    fn rebalance_leg(&self, m: usize, leg: Symbol) -> Option<RebalanceLegAt> {
        let own_venue = match self.hot.mounts[m].as_ref() {
            Some(mount) => mount.venue,
            None => self.mount_venue(m),
        };
        // the mount's own symbol as its typed key (`mount_vs`), so the leg is resolved by handle
        let vike_model::InstrumentKey { venue, symbol: name } =
            self.resolve_intent_key(m, Some(leg), self.cold.mount_vs[m].symbol, own_venue)?;
        let engine = self.leg_engine(m, name, venue);
        let (symbol, _) = self.leg_order_target(m, name);
        Some(RebalanceLegAt { name, venue, engine, symbol })
    }

    /// Each mounted slot's counter resumes above every id its restored rebalance names (its own and its children's,
    /// `WorkingRebalance::children`), so a restart whose ownership file forgot them (or a box with none) never hands one
    /// out again. `None`: every slot, at the boot, after the file's floors; `Some(slot)`: that slot alone, as a mount
    /// installs (`install_mount`), so no other mount's counter jumps under an event of it in flight, whose reply's ids
    /// the jump would leave unanswered (decision 0313 as amended 2026-12-21).
    ///
    /// How often: once per boot, and once per mount installed at run time.
    pub(crate) fn resume_ids_above_rebalances(&mut self, only: Option<usize>) {
        let mut floors: Vec<(usize, OrderStrategyId)> = Vec::new();
        for r in &self.cold.rebalances {
            let RebalanceWork::Working(w) = &r.work else { continue };
            let slot = match only {
                Some(slot) if self.hot.mount_ids.get(slot) == Some(r.mount_id) => Some(slot),
                Some(_) => None,
                None => self.hot.mount_ids.position(r.mount_id),
            };
            let Some(slot) = slot else { continue };
            let ids = w.id.into_iter().chain(w.children.iter().filter_map(|c| c.id));
            floors.extend(ids.map(|id| (slot, id)));
        }
        for (slot, id) in floors {
            if self.hot.mount_order_ids.len() <= slot {
                self.hot.mount_order_ids.resize(slot + 1, vike_model::OrderStrategyIds::default());
            }
            self.hot.mount_order_ids[slot].resume_above(id);
        }
        self.order_ids_moved();
    }

    /// The ids `(child, rebalance)` mount `m`'s restored rebalance names a child placed under the id keyed `key` by
    /// (`WorkingRebalance::children`): what a restored order whose ownership line names no id is filed back under, so
    /// the law finds its child by its own id. `None` for no such child.
    ///
    /// How often: once per restored order whose ownership line names no id: a restart only.
    pub(crate) fn restored_child_ids(
        &self,
        m: usize,
        key: OrderIdKey,
    ) -> Option<(OrderStrategyId, Option<OrderStrategyId>)> {
        let mount_id = self.hot.mount_ids.get(m)?;
        let w = self.working_rebalance(mount_id)?;
        let child = w.children.iter().find(|c| c.order_client_id == key)?;
        Some((child.id?, w.id))
    }

    /// A fresh id of mount `m`'s counter ([`CoreHot::mount_order_ids`]): an order the core places a refusal under
    /// for its strategy between hooks (a rebalance's leg it sends nothing on, as the simulator mints one), and a
    /// restored order or rebalance whose record names none. A gated mount's id is recorded on its gate before it is used
    /// ([`crate::MintGate::record`]).
    ///
    /// How often: once per refusal the core places for a strategy between hooks (a rebalance's leg it sends nothing
    /// on), and once per restored order or rebalance whose record names no id.
    #[cold]
    pub(crate) fn mint_order_id(&mut self, m: usize) -> OrderStrategyId {
        if self.hot.mount_order_ids.len() <= m {
            self.hot.mount_order_ids.resize(m + 1, vike_model::OrderStrategyIds::default());
        }
        let id = self.hot.mount_order_ids[m].mint();
        if let Some(gate) = self.mint_gate_of(m) {
            gate.record(id);
        }
        // the slot's step broker holds a copy of the counter: it takes it again before its next step
        self.order_ids_moved();
        id
    }

    // ---- the external ends (the module doc's "External ends"): each `#[cold]`, asked only while the book holds one ----

    /// The drain's cancel arm: `order` is mount `mount_index`'s rebalance's own id, or one of its children's (working
    /// or ended, as the simulator answers it: `rebalance_names`), so the rebalance ends, cancelled by the strategy, and
    /// the cancel names no order itself (`end_by` cancels its working children). `false` iff it names neither. A law
    /// in flight ends at the next boundary (`end_by`); a request asked and not accepted yet is marked, and the next
    /// boundary ends it instead of accepting it (`cancel_asked_rebalance`), nothing of it sent.
    ///
    /// How often: once per strategy's cancel by id at its drain while a rebalance is in flight.
    #[cold]
    #[inline(never)]
    pub(crate) fn cancel_ends_rebalance(
        &mut self,
        mount_index: usize,
        order: OrderStrategyId,
    ) -> bool {
        if self.cold.rebalance_carrying || self.hot.config.replay_core {
            return false;
        }
        let names = self.rebalance_names(mount_index, order);
        let mount_id = self.hot.mount_ids.slot(mount_index);
        if names && let Some(w) = self.working_rebalance_mut(mount_id) {
            w.ended_by.get_or_insert_with(Vec::new);
            return true;
        }
        // a request not accepted yet: its boundary ends it instead (`cancel_asked_rebalance`)
        let asked = self.cold.rebalances.iter_mut().find_map(|r| match &mut r.work {
            RebalanceWork::Asked { request, cancelled }
                if r.mount_id == mount_id && request.id == Some(order) =>
            {
                Some(cancelled)
            }
            RebalanceWork::Asked { .. } | RebalanceWork::Working(_) => None,
        });
        match asked {
            Some(cancelled) => {
                *cancelled = true;
                true
            }
            None => false,
        }
    }

    /// The cancel arms of `apply_intent_routed`: the order keyed `key` is a rebalance's child, cancelled by a cancel its
    /// law did not send (an operator's by its order client id, an unmount's), so the rebalance ends.
    ///
    /// How often: once per order an operator's cancel, a mass cancel's batch or a flatten's take cancels while a
    /// rebalance is in flight.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_rebalance_child_cancel(&mut self, key: OrderIdKey) {
        if self.cold.rebalance_carrying || self.hot.config.replay_core {
            return;
        }
        let Some(order) = self.hot.orders.id_of_key(key) else { return };
        let Some(m) = self.hot.orders.mount(order) else { return };
        let (Some(child), _) = self.hot.orders.strategy_ids(Some(order)) else {
            return;
        };
        let mount_id = self.hot.mount_ids.slot(m);
        let Some(w) = self
            .working_rebalance_mut(mount_id)
            .filter(|w| w.law.as_ref().is_some_and(|law| law.names_child(child)))
        else {
            return;
        };
        w.ended_by.get_or_insert_with(Vec::new).push(child);
    }

    /// A mass-cancel's (`cancelled`: its children in scope are cancelled by it) or a flatten's half: every rebalance
    /// with a leg in scope ends, by its user. The scope: on `engines` (`None`: every engine), on `symbol` (`None`:
    /// any), of mount `owner` alone when a mount's own cancel asked.
    ///
    /// How often: once per mass-cancel, market exit or flatten while a rebalance is in flight.
    #[cold]
    #[inline(never)]
    pub(crate) fn end_rebalances_in(
        &mut self,
        engines: Option<&[usize]>,
        symbol: Option<Symbol>,
        owner: Option<usize>,
        cancelled: bool,
    ) {
        if self.cold.rebalance_carrying || self.hot.config.replay_core {
            return;
        }
        let mut doomed: Vec<(MountId, Vec<OrderStrategyId>)> = Vec::new();
        for r in &self.cold.rebalances {
            let RebalanceWork::Working(w) = &r.work else { continue };
            let Some(law) = w.law.as_ref() else { continue };
            let Some(m) = self.live_mount(r.mount_id).filter(|m| owner.is_none_or(|o| o == *m))
            else {
                continue;
            };
            let in_scope = |leg: Symbol| {
                self.rebalance_leg(m, leg).is_some_and(|at| {
                    engines.is_none_or(|set| set.contains(&at.engine))
                        && symbol.is_none_or(|s| s == at.symbol)
                })
            };
            if !law.request.legs.iter().any(|l| in_scope(l.leg)) {
                continue;
            }
            let reached = if cancelled {
                law.children.iter().filter(|c| in_scope(c.leg)).filter_map(|c| c.id).collect()
            } else {
                Vec::new()
            };
            doomed.push((r.mount_id, reached));
        }
        for (mount_id, reached) in doomed {
            if let Some(w) = self.working_rebalance_mut(mount_id) {
                w.ended_by.get_or_insert_with(Vec::new).extend(reached);
            }
        }
    }

    /// A runtime unmount's half: mount `mount_index`'s rebalance ends, its children cancelled by the unmount.
    ///
    /// How often: once per runtime unmount while a rebalance is in flight.
    #[cold]
    #[inline(never)]
    pub(crate) fn end_rebalance_of_unmount(&mut self, mount_index: usize) {
        if self.hot.config.replay_core {
            return;
        }
        let mount_id = self.hot.mount_ids.slot(mount_index);
        let Some(w) = self.working_rebalance_mut(mount_id) else { return };
        let children: Vec<OrderStrategyId> = w
            .law
            .as_ref()
            .map(|law| law.children.iter().filter_map(|c| c.id).collect())
            .unwrap_or_default();
        w.ended_by.get_or_insert_with(Vec::new).extend(children);
    }
}

/// An end its USER asked for (a cancel the law did not send, a flatten, an unmount, a new rebalance): `Canceled` with
/// `CancelCause::User` and no error, the end `RebalanceLaw::end_by` acts.
///
/// How often: once per rebalance its user ends: a new one replacing it, a cancel by its id, a flatten, an unmount.
fn by_user() -> RebalanceEnd {
    RebalanceEnd::Canceled { cause: vike_model::events::CancelCause::User, error: None }
}

#[path = "tests/rebalance.rs"]
#[cfg(test)]
mod rebalance_tests;
