//! HOT: the core-held stop's test on every order of a usual run (`arm_core_held_stop`: is it a reduce-only
//! trigger order?), the arm out of line. The role's contract and every arm and disarm:
//! `crates/vike-core/src/runtime/cold/conditional.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// **A reduce-only STOP on a venue with NO native reduce-only stop is held by the core
    /// instead of refused** (the owner rule of 2026-10-26: a stop-loss on every venue) — the operator's
    /// `--type stop --reduce-only` AND a mounted strategy's `LiveBrokerState::submit_stop_reduce`, which lower
    /// through the same arm and differ only in the route. Called by
    /// [`Self::lower_submit`] BEFORE it mints an order client id. `true` = the submit was taken here (armed, or its
    /// explicit id refused in words because an unanswered registry order carries it): nothing is minted and nothing
    /// reaches a venue. `false` = not this verb, or the arm was refused (its own note says why), and `lower_submit`
    /// goes on to its unchanged mint and capability refusal, so the operator still gets the terminal `OrderRejected`.
    ///
    /// Eligible: a `stop`, `reduce_only`, with a trigger price and quantity, no contingency links, and
    /// the ROUTED engine's capability row refuses exactly this order: the kind (`PreflightDeny::Trigger`,
    /// no `stop` in `supported_order_kinds`) or the kind AS a reduce-only one (`PreflightDeny::ReduceOnly`,
    /// `stop` is an entry kind but not in `reduce_only_kinds`: IG, decision 0199's amendment of 2026-10-27).
    /// So it is the capability map that decides, per venue: a venue whose row takes a reduce-only `stop`
    /// never gets here (it takes its native stop), and a venue that gains one retires this path with no
    /// other edit. A BRACKET's stop-loss never comes here (`lower_bracket` preflights its legs and refuses
    /// the whole bracket), so a bracket on such a venue stays refused whole.
    /// A stop that is NOT reduce-only (a breakout ENTRY) stays refused.
    ///
    /// **The same holds for the other four trigger kinds, reduce-only** (wave 3, decision 0199's shape): a
    /// `stop_limit`, a `take_profit` (if-touched, with or without its limit), a `trailing` stop and a
    /// `trailing_limit` (the trail in `OrderRequest::trail`, an activation level in `trigger_price`, the
    /// offset in `OrderRequest::limit_offset`) whose terms `vike_model::order_terms_refusal` admits. The fire
    /// of a stop-limit, a limit-if-touched and a trailing-limit is a reduce-only LIMIT, so such an arm is
    /// held only where the row takes that limit as reduce-only (IG's does not: it stays refused, at accept,
    /// decision 0219's shape). Entries of every kind keep their refusal.
    ///
    /// **And for the attributes wave's three forms, reduce-only** (decision 0267, owner's question 3): a
    /// `trailing_take_profit` (the if-touched mirror of a trailing stop; with a `limit_offset` its fire is a
    /// limit off its trigger), a trailing kind with a PERCENT trail (`OrderRequest::trail_percent`), and a
    /// `stop` or `stop_limit` with an ADJUSTMENT (`OrderRequest::adjust`), each held exactly where the row
    /// refuses its kind, its percent (the row's `percent_trail_kinds`) or `adjust`, and judged by
    /// `vike_model::stop_adjust_refusal` beside the terms rule. An adjustment whose target is a stop-limit fires a
    /// limit, so it is held only where the row takes a reduce-only limit. ⚠ `arm_conditional_as` arms
    /// nothing its journal record cannot restate whole, so a form `vike_model::ConditionalKindTerms` does not
    /// carry keeps the row's refusal instead of coming back from a restart as another order.
    ///
    /// **A MOUNTED strategy's reduce-only stop is armed the same way** (`EngineRoute::Mount`): the arm
    /// records the mount (`OrderEmulationArmRoute::mount`), so the fire's market is that strategy's own order (its fills,
    /// its `on_order_event`), and the arm is journaled under the mount's `StrategySubmit` exactly as a
    /// strategy's `ArmConditional` is, so a restart gives it back to the same mount
    /// (`vike_journal::fold::fold_order_client_id_origins`). The strategy is told nothing at the arm (there is no order client id to hang an
    /// event on): the note names the mount, and a refusal reaches it as the `OrderRejected` the unchanged
    /// mint and capability refusal produce.
    ///
    /// The decision reads nothing but the request and the capability table, never a setting: this is
    /// on the write-ahead replay path (the operator's `Command` is re-applied through here), and a branch on
    /// a config value the replay core does not carry would arm live and refuse in replay.
    ///
    /// The terms are the existing arm's (`arm_conditional_as`): journaled `OrderEmulationArmed`, the
    /// engine and the flag in [`OrderEmulationArmRoute`]; the fire is `submit_fired`'s, capped to the position.
    ///
    /// `#[inline]`: an order that is not a reduce-only trigger kind (the kinds `arm_reduce_only_stop` holds) asks two
    /// tests here and calls nothing.
    ///
    /// How often: once per order the core lowers alone that is not a PLAIN one and names no release, in a backtest and
    /// live: two tests, the arm out of line.
    #[inline]
    pub(super) fn arm_core_held_stop(
        &mut self,
        req: &OrderRequest,
        now: i64,
        route: EngineRoute,
    ) -> bool {
        req.reduce_only && req.order_type.is_trigger() && self.arm_reduce_only_stop(req, now, route)
    }
}
