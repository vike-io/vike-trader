//! The ORDER refusal vocabulary several crates raise: why the pre-trade gate denied an order
//! ([`RefusalOrderDenial`], the refusal an `OrderDenied` and a backtest's `OrderDrop` carry), and the families of
//! order, cancel and modify rejections that more than one producer synthesizes ([`RefusalOrder`]). One
//! table each through `vike_errors::error_enum!`, so every id is a variant's declared word.
//!
//! **An id rides an order event inside its `error`** (`crate::events::OrderRejected::error`, and the same field on
//! `OrderCancelRejected`, `OrderModifyRejected`, `OrderDenied` and `OrderCanceled`): the catalog id's number and its
//! typed params (decision 0319), which a screen puts into words from the generated `vike-errors-table`. The event
//! carries no words of its own (SPEC_NO_TEXT §5), and no code decides on the id (a refusal a reader ACTS on is a typed
//! `crate::RejectCause` instead, a cancel's `crate::CancelCause`).
//!
//! **Where an id lives.** Here when several crates raise it or a crate below the core does; a refusal
//! only one crate raises is that crate's own `refusals.rs` (`vike-core`'s `RefusalCoreOrder` in
//! `crates/vike-core/src/runtime/refusals.rs`). Every id is `order.`-dotted and unique across them.
//!
//! **The texts.** An [`RefusalOrderDenial`]'s literal is the bytes its producer writes, in one of three shapes:
//! - **The reason's head**, byte-identical to the words journals and an older build's results JSON hold (a
//!   newer backtest's `OrderDrop` carries the id itself, `crate::OrderDrop`): the gate's lanes and every status
//!   refusal. A rule that adds its figures appends them after the word (`over-account-exposure (projected …)`, `leg BTC-…: no-mark`,
//!   `ACCOUNT_NOT_RUNNING: account=…`, `input-stale: the input …`), so the word stays the reason's head.
//! - **The fixed words the reason carries whole**: `NoSuchOrder` and `RebalanceChild`. `TagBusy` and `RestoredTag`
//!   have no producer since decision 0313 (an order is addressed by its id, which no place can take twice); their
//!   ids stay so a journal or a wire fixture that names one still reads.
//! - **A headline the reason does not carry**, for a drain refusal whose reason is its producer's own
//!   words: `StrategyRefused` (the strategy's), `UndeclaredSymbol` (the mount's two sentences, the first of
//!   which starts with the headline), `BrokenTerms`, `BrokenList`, `BrokenCombo` and `BrokenRebalance` (the rule's). Wiring
//!   one names its id and leaves the reason as it is.
//!
//! An [`RefusalOrder`]'s literal is its family's headline; the producer's own words (the venue's, the link's, the
//! capability table's) are on no event.
//!
//! [`RefusalOrderTerms`] is why an order's TERMS cannot be sent as stated, the one refusal of the rule functions every
//! door applies (`crate::order_terms_refusal`, `crate::lifetime_refusal`, `crate::display_refusal`,
//! `crate::attributes_refusal`, `crate::stop_adjust_refusal`): its words come only from its id and its params (the
//! values the rule judged), so a producer sets an event's `error` from it (`checked_error()`).

use super::order::{OrderPegAnchor, OrderType, TimeInForce};

vike_errors::error_enum! {
    /// Why an order was DENIED before it left the node (or a backtest DROPPED it): `vike_risk::RiskGate`'s
    /// lanes and the trading status's refusals (`vike_risk::trading_status_admits`, the HALT file's
    /// and the held account's at an execution client too), the engine's own gates before it (the symbol
    /// admission, the spot cash rules), a mount's leverage cap, the strategy drain's refusals before the mint,
    /// and the backtest's two drops of its own. The module doc says which literal shape each carries.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum RefusalOrderDenial with ids RefusalOrderDenialId {
        /// The side is neither +1 nor −1.
        InvalidSide => "order.risk.invalid_side": "invalid-side",
        /// The trading state is HALTED and the order is no covered reduce.
        Halted => "order.risk.halted": "halted",
        /// The HALT file is present (`vike_execution::halt`): no opening order leaves the process. The
        /// execution clients' belt and the trading status's `HaltFile` cause name it alike; its literal is the
        /// reason itself (`vike_execution::halt::HALT_REJECT_REASON` reads it).
        HaltFile => "order.halted": "halted: HALT file present",
        /// The trading state is REDUCING and the order does not reduce.
        ReduceOnly => "order.risk.reduce_only": "reduce-only",
        /// A reduce-only order larger than the position it reduces.
        ReduceOnlyOvershoot => "order.risk.reduce_only_overshoot": "reduce-only-overshoot",
        /// The quantity, on the symbol's lot grid, is not above zero.
        NonPositiveSize => "order.risk.non_positive_size": "non-positive-size",
        /// The conversion rate of a foreign-quoted symbol has gone stale.
        QuoteRateStale => "order.risk.quote_rate_stale": "quote-rate-stale",
        /// The engine holds no mark at all for its mounted symbol.
        NoMarkForMountedSymbol => "order.risk.no_mark_for_mounted_symbol": "no-mark-for-mounted-symbol",
        /// The price is outside the collar around the mark.
        PriceCollar => "order.risk.price_collar": "price-collar",
        /// Below the symbol's minimum quantity.
        BelowMinQty => "order.risk.below_min_qty": "below-min-qty",
        /// A priceless order on a symbol whose reference price has not arrived.
        NoReferencePrice => "order.risk.no_reference_price": "no-reference-price",
        /// Below the symbol's minimum notional.
        BelowMinNotional => "order.risk.below_min_notional": "below-min-notional",
        /// Above the per-order notional cap.
        OverMaxNotional => "order.risk.over_max_notional": "over-max-notional",
        /// The symbol's projected exposure passes its cap.
        OverMaxExposure => "order.risk.over_max_exposure": "over-max-exposure",
        /// The account's exposure cannot be valued, so its ceiling cannot be judged.
        AccountExposureUnpriced => "order.risk.account_exposure_unpriced": "account-exposure-unpriced",
        /// The account's projected exposure passes its ceiling.
        OverAccountExposure => "order.risk.over_account_exposure": "over-account-exposure",
        /// Not enough free buying power for the order's margin.
        InsufficientMargin => "order.risk.insufficient_margin": "insufficient-margin",
        /// The order's projected slippage against the book passes the budget.
        ImpactOverSlippageBudget => "order.risk.impact_over_slippage_budget": "impact-over-slippage-budget",
        /// The displayed book cannot fill the whole order.
        ImpactNotFillable => "order.risk.impact_not_fillable": "impact-not-fillable",
        /// The session's order-rate window is full.
        RateLimited => "order.risk.rate_limited": "rate-limited",
        /// A combo check was asked of an order with no legs.
        NotACombo => "order.risk.not_a_combo": "not-a-combo",
        /// One symbol in two legs of a combo.
        RepeatedLegSymbol => "order.risk.repeated_leg_symbol": "repeated-leg-symbol",
        /// A combo leg with ratio zero.
        LegZeroRatio => "order.risk.leg_zero_ratio": "zero-ratio",
        /// A combo leg whose symbol has no mark.
        LegNoMark => "order.risk.leg_no_mark": "no-mark",
        /// A combo leg whose size is not a lot multiple.
        LegOffGridQty => "order.risk.leg_off_grid_qty": "off-grid-qty",
        /// The order's symbol was never admitted on this engine.
        SymbolNotAdmitted => "order.risk.symbol_not_admitted": "symbol-not-admitted",
        /// A spot (cash) account sells more than it holds.
        CashOversell => "order.risk.cash_oversell": "a spot account cannot sell more than it holds",
        /// A spot (cash) account buys more than its free cash pays for.
        CashOverbuy => "order.risk.cash_overbuy":
            "a spot account cannot buy more than its free cash pays for, the commission included",
        /// An opening order passes the mount's leverage cap.
        OverMountLeverage => "order.risk.over_mount_leverage": "over-mount-leverage",
        /// A trading-status refusal (`TradingStatusCause`'s variant of the same name, as for the seven
        /// after it): the account does not run.
        AccountNotRunning => "order.risk.account_not_running": "account-not-running",
        /// The account is ARMED with its orders HELD: its order path is not proven at its tier, so it
        /// serves data and reconcile and refuses every order (the held client,
        /// `vike_bridge_core`'s `ExecutionClientOrdersHeld`, and the trading status alike). Its published
        /// id and text are the ones the held client always carried.
        OrdersHeld => "order.orders_held": "this account's orders are held at its arming",
        /// The account was stopped in the running node (decision 0169). Its published id and head word
        /// are the core's stopped-account refusal's, which appends `: account=<route key>`
        /// (`vike_core`'s `refuse_for_stopped_account`).
        AccountStopped => "order.account_stopped": "ACCOUNT_NOT_RUNNING",
        /// The trade link to the gatewayhub is down.
        GatewayLinkDown => "order.risk.gateway_link_down": "gateway-link-down",
        /// The gatewayhub's path to the venue is down.
        VenueLinkDown => "order.risk.venue_link_down": "venue-link-down",
        /// The mount's loss budget latched it to closing only.
        MountBudgetLatch => "order.risk.mount_budget_latch": "mount-budget-latch",
        /// The account's first balance has not arrived.
        AwaitingFirstBalance => "order.risk.awaiting_first_balance": "awaiting-first-balance",
        /// The account's reconcile pass after a reconnect has not completed.
        AwaitingReconcile => "order.risk.awaiting_reconcile": "awaiting-reconcile",
        /// The strategy refused its own order (`OrderBroker::deny`); the reason is the strategy's words.
        StrategyRefused => "order.risk.strategy_refused": "the strategy refused its own order",
        /// RETIRED (decision 0313, no producer): a place under a tag that named an order still working. Kept so an
        /// older journal's denial and the gatewayhub wire fixture still read.
        TagBusy => "order.risk.tag_busy": "is busy: modify it, or cancel it first",
        /// The order's terms or lifetime cannot be placed as stated (its prices for its kind, its
        /// display size, its attributes, its stop adjustment); the reason is the rule's sentence.
        BrokenTerms => "order.risk.broken_terms": "the order's terms cannot be placed as stated",
        /// A stored series the strategy reads is not fed yet, so its opening order is held (decision
        /// 0271); the reason is this word and the input's figures (`vike_core`'s `input_stale_refusal`).
        InputHold => "order.risk.input_hold": "input-stale",
        /// The mount's not-active policy `stop` stopped it (decision 0305), so what it still sends (its `on_stop`'s
        /// orders, a sandboxed mount's late answer) may close, never open; the reason is this word and the rule
        /// (`vike_risk::RefusalExecutionRisk`'s `MountStopped`, the live drain's and the simulator's alike).
        MountStopped => "order.risk.mount_stopped": "mount-stopped",
        /// RETIRED (decision 0313, no producer): a place under a tag a restored order still held. A restored order
        /// now comes back under its own id, so no place can clash with it. Kept so an older journal still reads.
        RestoredTag => "order.risk.restored_tag":
            "restart: a restored order still holds this tag until the first reconcile pass",
        /// The order names a symbol its mount did not declare; the reason is the mount's sentence (a
        /// multi-symbol mount's starts with this headline).
        UndeclaredSymbol => "order.risk.undeclared_symbol": "undeclared symbol",
        /// The order list cannot be built as stated (its legs, their links, their parents); the reason is
        /// the rule's sentence.
        BrokenList => "order.risk.broken_list": "the order list cannot be built as stated",
        /// The combo cannot be built as stated (its legs, their ratios, its net limit); the reason is the
        /// rule's sentence.
        BrokenCombo => "order.risk.broken_combo": "the combo cannot be built as stated",
        /// The rebalance cannot be worked as stated (no leg, a leg named twice or not declared, a weight that is no
        /// number, a short on a spot leg, legs on two accounts): nothing of it is sent, and the reason is the
        /// rule's sentence.
        BrokenRebalance => "order.rebalance.broken": "the rebalance cannot be worked as stated",
        /// A modify named a rebalance's child (the owner's ruling of 2026-11-30): the child belongs to the rebalance
        /// law, so it is changed by cancelling the rebalance; heard as `ModifyDenied`, on both engines. The literal is
        /// the reason.
        RebalanceChild => "order.rebalance.child":
            "the rebalance child belongs to the rebalance law; to change it, cancel the rebalance",
        /// A modify's id names no working order of its mount (it ended, it was refused, or it was never placed;
        /// decision 0313), so the modify reached nothing; heard as `ModifyDenied` (decision 0305 verdict 7), live
        /// and in the simulator alike, where it used to vanish (decision 0303). The literal is the reason.
        NoSuchOrder => "order.risk.no_such_order": "no such order: the id names no order this node holds",
        /// A denial recorded without its type: an `OrderDenied` written before the event carried one
        /// (`crate::events::OrderDenied::denial`). No producer of this build states it.
        Unstated => "order.risk.unstated": "unstated",
        /// A backtest's fill took only the bar's volume cap; the rest was dropped.
        VolumeCap => "order.backtest.volume_cap": "volume_cap",
        /// A backtest's latency model refused the order.
        LatencyReject => "order.backtest.latency_reject": "latency_reject",
        /// The account's open risk to its stops leaves this opening order nothing (`[risk] open_risk_percent_max`,
        /// `crate::AccountRules`), or cannot be valued; the reason names the figures (`vike_risk::RefusalExecutionRisk`'s
        /// `OpenRiskFull`, `OpenRiskUnpriced`). Appended LAST: a denial's place is its lease code.
        OpenRiskFull => "order.risk.open_risk_full": "open-risk-full",
        /// An operator's order would take a LIVE strategy's share of the position (door spec §2b, the owner's rule of
        /// 2026-12-22): his own share does not cover it, so the strategy must be stopped first (unmounted), then the
        /// position closed by hand. The strategy is named beside it (`vike_risk::closing_only::mount_holds_share`).
        /// Appended LAST: a denial's place is its lease code.
        MountHoldsShare => "order.risk.mount_holds_share": "stop-strategy-first",
        /// An operator's order would take the share of a strategy the core is CLOSING for its unmount (the operator's
        /// stop-and-close, `crate::UnmountPosition::Close`; decision 0113's verdict 5): the core is selling that share
        /// itself and removes the strategy once it is flat, so a second close of it is refused. The strategy is named
        /// beside it. Appended LAST: a denial's place is its lease code.
        MountUnmounting => "order.risk.mount_unmounting": "strategy-closing",
        /// An order that is not a covered reduce would open a NEW symbol while the account already holds as many open
        /// symbols as `[risk] open_positions_max` allows (`crate::RiskLimits::open_positions_max`). It carries no
        /// figure: the counts are the account's, and a strategy learns nothing of another's book from it. Appended
        /// LAST: a denial's place is its lease code.
        OverOpenPositions => "order.risk.over_open_positions": "over-open-positions",
        /// A buy that is not a covered reduce would hold a NEW long symbol past `[risk] open_long_max`
        /// (`crate::RiskLimits::open_long_max`). Appended LAST: a denial's place is its lease code.
        OverOpenLong => "order.risk.over_open_long": "over-open-long",
        /// A sell that is not a covered reduce would hold a NEW short symbol past `[risk] open_short_max`
        /// (`crate::RiskLimits::open_short_max`). Appended LAST: a denial's place is its lease code.
        OverOpenShort => "order.risk.over_open_short": "over-open-short",
        /// An opening order on a declared leg its strategy is still warming on (the owner's «B-1 - do» of 2026-11-26: a
        /// coin trades only after its OWN `warmup` bars): the leg's series has closed no more bars than the strategy's
        /// `warmup`, the bar step's own gate asked of that leg; a covered reduce passes. The reason is this word and the
        /// leg's figures (`vike_core`'s `warming_hold`). Also every order a live mount's WARM bar places (decision
        /// 0195's item 9: the closed bars its series held when it started, stepped through its bar hook before its
        /// first live decision), refused before it reaches an engine (`vike_core`'s `deny_warm_orders`); the reason is
        /// this word alone. Appended LAST: a denial's place is its lease code.
        WarmingUp => "order.risk.warming_up": "warming-up",
    }
}

vike_errors::error_enum! {
    /// **What the node did to a strategy's order it still sent** (what `crate::Strategy::on_order_resized` hears, as
    /// a note): its id and its figures, which a screen puts into words. The params' ORDER is read: the size asked, then
    /// the size sent.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum NoteOrderResized with ids NoteOrderResizedId {
        /// An account rule of `[risk]` (`crate::AccountRules`: the open-risk ceiling, the drawdown size cut) cut the
        /// order from `asked` to `sent` before it left.
        AccountRule { asked: f64, sent: f64 } => "order.risk.resized":
            "an account rule of [risk] cut this order from {asked} to {sent} before it left",
    }
}

impl RefusalOrderDenial {
    /// The denial `id` names: every variant is fieldless, so an id is its denial. ⚠ EXHAUSTIVE, no `_`
    /// arm: a new variant does not compile until it is listed here.
    #[must_use]
    pub const fn of_id(id: RefusalOrderDenialId) -> RefusalOrderDenial {
        use RefusalOrderDenial as D;
        use RefusalOrderDenialId as I;
        match id {
            I::InvalidSide => D::InvalidSide,
            I::Halted => D::Halted,
            I::HaltFile => D::HaltFile,
            I::ReduceOnly => D::ReduceOnly,
            I::ReduceOnlyOvershoot => D::ReduceOnlyOvershoot,
            I::NonPositiveSize => D::NonPositiveSize,
            I::QuoteRateStale => D::QuoteRateStale,
            I::NoMarkForMountedSymbol => D::NoMarkForMountedSymbol,
            I::PriceCollar => D::PriceCollar,
            I::BelowMinQty => D::BelowMinQty,
            I::NoReferencePrice => D::NoReferencePrice,
            I::BelowMinNotional => D::BelowMinNotional,
            I::OverMaxNotional => D::OverMaxNotional,
            I::OverMaxExposure => D::OverMaxExposure,
            I::AccountExposureUnpriced => D::AccountExposureUnpriced,
            I::OverAccountExposure => D::OverAccountExposure,
            I::InsufficientMargin => D::InsufficientMargin,
            I::ImpactOverSlippageBudget => D::ImpactOverSlippageBudget,
            I::ImpactNotFillable => D::ImpactNotFillable,
            I::RateLimited => D::RateLimited,
            I::NotACombo => D::NotACombo,
            I::RepeatedLegSymbol => D::RepeatedLegSymbol,
            I::LegZeroRatio => D::LegZeroRatio,
            I::LegNoMark => D::LegNoMark,
            I::LegOffGridQty => D::LegOffGridQty,
            I::SymbolNotAdmitted => D::SymbolNotAdmitted,
            I::CashOversell => D::CashOversell,
            I::CashOverbuy => D::CashOverbuy,
            I::OverMountLeverage => D::OverMountLeverage,
            I::AccountNotRunning => D::AccountNotRunning,
            I::OrdersHeld => D::OrdersHeld,
            I::AccountStopped => D::AccountStopped,
            I::MountStopped => D::MountStopped,
            I::GatewayLinkDown => D::GatewayLinkDown,
            I::VenueLinkDown => D::VenueLinkDown,
            I::MountBudgetLatch => D::MountBudgetLatch,
            I::AwaitingFirstBalance => D::AwaitingFirstBalance,
            I::AwaitingReconcile => D::AwaitingReconcile,
            I::StrategyRefused => D::StrategyRefused,
            I::TagBusy => D::TagBusy,
            I::BrokenTerms => D::BrokenTerms,
            I::InputHold => D::InputHold,
            I::RestoredTag => D::RestoredTag,
            I::UndeclaredSymbol => D::UndeclaredSymbol,
            I::BrokenList => D::BrokenList,
            I::BrokenCombo => D::BrokenCombo,
            I::BrokenRebalance => D::BrokenRebalance,
            I::RebalanceChild => D::RebalanceChild,
            I::NoSuchOrder => D::NoSuchOrder,
            I::Unstated => D::Unstated,
            I::VolumeCap => D::VolumeCap,
            I::LatencyReject => D::LatencyReject,
            I::OpenRiskFull => D::OpenRiskFull,
            I::MountHoldsShare => D::MountHoldsShare,
            I::MountUnmounting => D::MountUnmounting,
            I::OverOpenPositions => D::OverOpenPositions,
            I::OverOpenLong => D::OverOpenLong,
            I::OverOpenShort => D::OverOpenShort,
            I::WarmingUp => D::WarmingUp,
        }
    }
}

/// Serde writes the denial's ID word (`order.risk.halted`), the one spelling a person and a program read; a
/// word this build does not know is an error, which a reader that must tolerate a newer peer turns into
/// "no denial stated" (`crate::events::OrderDenied::denial`).
impl serde::Serialize for RefusalOrderDenial {
    /// The id word; on a trade lease, its place in [`RefusalOrderDenialId::ALL`] (`crate::lease_codes`).
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            let place = RefusalOrderDenialId::ALL.iter().position(|id| *id == self.id());
            // every denial's id is on its roster (the roster is the macro's own)
            return serializer.serialize_u32(place.map_or(u32::MAX, |at| at as u32));
        }
        serializer.serialize_str(self.id().word())
    }
}

impl<'de> serde::Deserialize<'de> for RefusalOrderDenial {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if crate::orders::client_id::names_numbered() {
            let place = u32::deserialize(deserializer)?;
            return usize::try_from(place)
                .ok()
                .and_then(|at| RefusalOrderDenialId::ALL.get(at))
                .map(|id| RefusalOrderDenial::of_id(*id))
                .ok_or_else(|| {
                    serde::de::Error::invalid_value(
                        serde::de::Unexpected::Unsigned(u64::from(place)),
                        &"the place of an order denial this build declares",
                    )
                });
        }
        let word = String::deserialize(deserializer)?;
        RefusalOrderDenialId::from_word(&word)
            .map(RefusalOrderDenial::of_id)
            // a reader that tolerates a newer peer maps this to no denial (`crate::events::OrderDenied::denial`)
            // not-a-refusal: a decode error of a word no build declares, not a refusal a person causes
            .ok_or_else(|| serde::de::Error::custom(format!("no such order denial: {word}")))
    }
}

vike_errors::error_enum! {
    /// The order, cancel and modify rejections that more than one producer synthesizes, by family. The
    /// literal is the family's headline; the event carries no words of its own. Each id's `outcome` is
    /// what an event carrying it meant, so an error that replaces the id declares the same (`failure_outcome()`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum RefusalOrder with ids RefusalOrderId {
        /// It never left: no venue path could take it (the exec thread, the adapter, the venue session or
        /// the gateway link is down, or a pre-send check failed), so it is safe to send again.
        NotSent => outcome NotSent, "order.not_sent": "the order was not sent",
        /// The command journal could not record it (a full, read-only or failing disk), so nothing that can
        /// open risk leaves (`vike_execution::execution_engine::JOURNAL_CANNOT_WRITE_REASON` is the reason).
        JournalCannotWrite => outcome NotSent, "order.journal_cannot_write":
            "the command journal could not record the order",
        /// It may have reached the venue (the adapter failed while handling it): reconcile finds it.
        OutcomeUnknown => outcome OutcomeUnknown, "order.outcome_unknown": "the order may have reached the venue",
        /// The venue answered no (its codes are mapped per venue later).
        VenueRefused => "order.venue_refused": "the venue refused the order",
        /// The venue cannot do what was asked (an order kind, a lifetime, a modify, a combo): refused
        /// before anything was sent, the reason naming the capability.
        VenueCapability => outcome NotSent, "order.venue_capability": "the venue does not offer this",
        /// A modify the node refused, or could not complete, for a reason of the order's own (it no longer
        /// rests, nothing of it is left, another modify is in flight, the node holds it itself, the
        /// cancel-then-new did not end with the new order resting).
        ModifyRefused => "order.amend_refused": "the modify was refused",
    }
}

impl RefusalOrder {
    /// The refusal `id` names: every variant is fieldless, so an id is its refusal (a producer that holds an
    /// [`RefusalOrderId`] chosen at run time). ⚠ EXHAUSTIVE, no `_` arm: a new variant does not compile until it is
    /// listed here.
    #[must_use]
    pub const fn of_id(id: RefusalOrderId) -> RefusalOrder {
        use RefusalOrder as R;
        use RefusalOrderId as I;
        match id {
            I::NotSent => R::NotSent,
            I::JournalCannotWrite => R::JournalCannotWrite,
            I::OutcomeUnknown => R::OutcomeUnknown,
            I::VenueRefused => R::VenueRefused,
            I::VenueCapability => R::VenueCapability,
            I::ModifyRefused => R::ModifyRefused,
        }
    }
}

vike_errors::error_enum! {
    /// Why an order's terms cannot be sent as stated (the module doc): its lifetime for its kind
    /// (`crate::lifetime_refusal`) or on an engine that works none (`crate::OrderBroker::place_on_terms`), its prices
    /// for its kind (`crate::order_terms_refusal`), its display size
    /// (`crate::display_refusal`), a limit's attributes (`crate::attributes_refusal`) and a stop's adjustment
    /// (`crate::stop_adjust_refusal`). A fixed word of ours is in the literal, never a param. Every one is `NotSent`,
    /// as the ids the venues' terms refusals carried said (`order.not_sent`): checked before the wire.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalOrderTerms with ids RefusalOrderTermsId {
        /// `at-open` on a kind that is neither a market, a limit nor a market-to-limit order.
        AtOpenOffKind { order_type: OrderType } => outcome NotSent, "order.terms.at_open_off_kind":
            "time in force `at-open` belongs to a market or a limit order (or a market_to_limit order); this is \
             a {order_type} order",
        /// Another auction lifetime on a kind that is neither a market nor a limit order.
        AuctionOffKind { tif: TimeInForce, order_type: OrderType } => outcome NotSent, "order.terms.auction_off_kind":
            "time in force `{tif}` belongs to a market or a limit order; this is a {order_type} order",
        /// A lifetime other than `gtc` (an auction aside) on a kind that is no limit order.
        LifetimeOffLimit { tif: TimeInForce, order_type: OrderType }
            => outcome NotSent, "order.terms.lifetime_off_limit":
            "time in force `{tif}` belongs to a limit order; this is a {order_type} order",
        /// `gtd` with no expiry.
        GtdWithoutExpiry => outcome NotSent, "order.terms.gtd_without_expiry": "time in force `gtd` needs an expiry",
        /// A `gtd` expiry (epoch ms) at or before now.
        GtdExpiryPast { deadline: i64, now_ms: i64 } => outcome NotSent, "order.terms.gtd_expiry_past":
            "the `gtd` expiry {deadline} is not in the future (now {now_ms})",
        /// An expiry on a lifetime other than `gtd`.
        ExpiryOffGtd { tif: TimeInForce } => outcome NotSent, "order.terms.expiry_off_gtd":
            "an expiry belongs to time in force `gtd`, not `{tif}`",
        /// A release (epoch ms) at or before now.
        ReleasePast { at: i64, now_ms: i64 } => outcome NotSent, "order.terms.release_past":
            "the release {at} is not in the future (now {now_ms})",
        /// A `gtd` order that would expire at or before its release.
        GtdBeforeRelease { deadline: i64, at: i64 } => outcome NotSent, "order.terms.gtd_before_release":
            "the `gtd` expiry {deadline} is not after the release {at}: the order would expire before it is \
             released",
        /// A lifetime other than `gtc`, or an expiry, on an engine that works no order's lifetime
        /// (`crate::OrderBroker::place_on_terms`' default).
        LifetimeOffEngine { tif: TimeInForce } => outcome NotSent, "order.terms.lifetime_off_engine":
            "this engine sends an order on no lifetime but `gtc` without an expiry; this one states `{tif}`",
        /// A release (epoch ms) on an engine that holds no order to one
        /// (`crate::OrderBroker::place_on_terms`' default).
        ReleaseOffEngine { at: i64 } => outcome NotSent, "order.terms.release_off_engine":
            "this engine sends an order at once and holds none to a release; this one states the release {at}",
        /// A price that is no finite number.
        PriceNotFinite { price: f64 } => outcome NotSent, "order.terms.price_not_finite":
            "the price {price} is not a finite number",
        /// A trigger price that is no finite number.
        TriggerPriceNotFinite { trigger_price: f64 } => outcome NotSent, "order.terms.trigger_price_not_finite":
            "the trigger price {trigger_price} is not a finite number",
        /// A quantity that is no finite number (`crate::non_finite_refusal`, the pre-trade gate's entry).
        QuantityNotFinite { qty: f64 } => outcome NotSent, "order.terms.quantity_not_finite":
            "the quantity {qty} is not a finite number",
        /// A limit offset that is no finite number.
        LimitOffsetNotFinite { limit_offset: f64 } => outcome NotSent, "order.terms.limit_offset_not_finite":
            "the limit offset {limit_offset} is not a finite number",
        /// A peg offset that is no finite number.
        PegOffsetNotFinite { offset: f64 } => outcome NotSent, "order.terms.peg_offset_not_finite":
            "the peg offset {offset} is not a finite number",
        /// A trail percent that is no finite number.
        TrailPercentNotFinite { trail_percent: f64 } => outcome NotSent, "order.terms.trail_percent_not_finite":
            "the trail percent {trail_percent} is not a finite number",
        /// A peg on a kind that is no pegged order.
        PegOffPegged { order_type: OrderType, anchor: OrderPegAnchor } => outcome NotSent, "order.terms.peg_off_pegged":
            "a peg belongs to a pegged order; this {order_type} order states one (to the {anchor} price)",
        /// A pegged order with no peg. The anchors are `OrderPegAnchor::accepted_words`, written out.
        PegNeeded { order_type: OrderType } => outcome NotSent, "order.terms.peg_needed":
            "a {order_type} order needs its peg: an anchor (best, mid, market, primary) and an offset",
        /// A pegged order that states a price.
        PegStatesPrice { order_type: OrderType, price: f64 } => outcome NotSent, "order.terms.peg_states_price":
            "a {order_type} order takes no price (the venue prices it off its peg); this one states {price}",
        /// A pegged order that states a trigger price.
        PegStatesTriggerPrice { order_type: OrderType, trigger_price: f64 }
            => outcome NotSent, "order.terms.peg_states_trigger_price":
            "a {order_type} order takes no trigger price (the venue prices it off its peg); this one states \
             {trigger_price}",
        /// A market-to-limit that states a limit price.
        MarketToLimitPrice { order_type: OrderType, price: f64 }
            => outcome NotSent, "order.terms.market_to_limit_price":
            "a {order_type} order takes no limit price (its limit is the price of its first fill); this one \
             states {price}",
        /// A limit offset on a kind that is neither a trailing limit nor a trailing take-profit.
        LimitOffsetOffTrailing { order_type: OrderType, limit_offset: f64 }
            => outcome NotSent, "order.terms.limit_offset_off_trailing":
            "a limit offset belongs to a trailing_limit order (or a trailing_take_profit one); this \
             {order_type} order states {limit_offset}",
        /// A trail percent on a kind that does not trail.
        TrailPercentOffTrailing { order_type: OrderType, trail_percent: f64 }
            => outcome NotSent, "order.terms.trail_percent_off_trailing":
            "a trail percent belongs to a trailing order; this {order_type} order states {trail_percent}",
        /// A trigger kind with no trigger price above zero.
        TriggerPriceNeeded { order_type: OrderType } => outcome NotSent, "order.terms.trigger_price_needed":
            "a {order_type} order needs a trigger price above zero",
        /// A stop-limit with no limit price above zero.
        LimitPriceNeeded { order_type: OrderType } => outcome NotSent, "order.terms.limit_price_needed":
            "a {order_type} order needs a limit price above zero",
        /// A trigger kind that states a limit price of zero or below.
        LimitPriceNotPositive { price: f64, order_type: OrderType }
            => outcome NotSent, "order.terms.limit_price_not_positive":
            "the limit price {price} of a {order_type} order is not above zero",
        /// A trailing take-profit that states a price.
        TrailingTakeProfitPrice { order_type: OrderType, price: f64 }
            => outcome NotSent, "order.terms.trailing_take_profit_price":
            "a {order_type} order takes no price (its trigger trails the market by its trail, and its limit, \
             when it has one, is its limit offset from that trigger); this one states {price}",
        /// A trailing stop or a trailing limit that states a price.
        TrailingPrice { order_type: OrderType, price: f64 } => outcome NotSent, "order.terms.trailing_price":
            "a {order_type} order takes no price (its stop trails the market by its trail, and a \
             trailing_limit's limit is its limit offset from that stop); this one states {price}",
        /// A trail that is no finite number.
        TrailNotFinite { trail: f64 } => outcome NotSent, "order.terms.trail_not_finite":
            "the trail {trail} is not a finite number",
        /// A trailing kind with a distance and a percent.
        TrailTwice { order_type: OrderType } => outcome NotSent, "order.terms.trail_twice":
            "a {order_type} order trails by a distance or by a percent, not both",
        /// A trail percent not above 0 and below 100.
        TrailPercentOutOfRange { trail_percent: f64, order_type: OrderType }
            => outcome NotSent, "order.terms.trail_percent_out_of_range":
            "the trail percent {trail_percent} of a {order_type} order is not above 0 and below 100",
        /// A trailing kind with no trail above zero.
        TrailNeeded { order_type: OrderType } => outcome NotSent, "order.terms.trail_needed":
            "a {order_type} order needs a trail distance above zero",
        /// A trailing take-profit that states an activation.
        TrailingTakeProfitActivation { order_type: OrderType, activation: f64 }
            => outcome NotSent, "order.terms.trailing_take_profit_activation":
            "a {order_type} order takes no activation price in this build (it would run the other way from a \
             trailing stop's); this one states {activation}",
        /// A trailing kind's activation of zero or below.
        ActivationNotPositive { activation: f64, order_type: OrderType }
            => outcome NotSent, "order.terms.activation_not_positive":
            "the activation price {activation} of a {order_type} order is not above zero",
        /// A trailing limit with no limit offset.
        LimitOffsetNeeded { order_type: OrderType } => outcome NotSent, "order.terms.limit_offset_needed":
            "a {order_type} order needs a limit offset of zero or more",
        /// A trailing kind's limit offset below zero.
        LimitOffsetNegative { limit_offset: f64, order_type: OrderType }
            => outcome NotSent, "order.terms.limit_offset_negative":
            "the limit offset {limit_offset} of a {order_type} order is below zero",
        /// A display size on a kind that is no limit order.
        DisplayOffLimit { order_type: OrderType } => outcome NotSent, "order.terms.display_off_limit":
            "a display quantity belongs to a limit order; this is a {order_type} order",
        /// A display size below zero, or no number.
        DisplayNegative { display: f64 } => outcome NotSent, "order.terms.display_negative":
            "the display quantity {display} is not zero or more",
        /// A display size of at least the order's quantity.
        DisplayHidesNothing { display: f64, qty: f64 } => outcome NotSent, "order.terms.display_hides_nothing":
            "the display quantity {display} is not below the order's quantity {qty}: it hides nothing",
        /// An order attribute on a kind that is no limit order.
        AttributeOffLimit { order_type: OrderType } => outcome NotSent, "order.terms.attribute_off_limit":
            "an order attribute (all-or-none, sweep-to-fill, discretion) belongs to a limit order; this is a \
             {order_type} order",
        /// An order attribute with an auction lifetime.
        AttributeAuction { tif: TimeInForce } => outcome NotSent, "order.terms.attribute_auction":
            "an order attribute takes no auction lifetime (`{tif}`): an auction clears at one price",
        /// All-or-none with a lifetime that executes at once (`ioc`, `fok`).
        AllOrNoneAtOnce { tif: TimeInForce } => outcome NotSent, "order.terms.all_or_none_at_once":
            "an all-or-none order rests until it can fill whole, so it takes no time in force `{tif}` \
             (all-or-none at once is `fok`)",
        /// Sweep-to-fill with `post-only`.
        SweepPostOnly => outcome NotSent, "order.terms.sweep_post_only":
            "a sweep-to-fill order takes liquidity at once, so it takes no time in force `post-only`",
        /// A discretionary amount with `post-only`.
        DiscretionPostOnly => outcome NotSent, "order.terms.discretion_post_only":
            "a discretionary order takes liquidity inside its discretion, so it takes no time in force \
             `post-only`",
        /// A discretionary amount that is not a finite number above zero.
        DiscretionNotPositive { amount: f64 } => outcome NotSent, "order.terms.discretion_not_positive":
            "the discretionary amount {amount} is not a finite number above zero",
        /// An adjustment on a kind that is neither a stop nor a stop-limit.
        AdjustOffStop { order_type: OrderType } => outcome NotSent, "order.terms.adjust_off_stop":
            "an adjustment belongs to a stop or a stop_limit order; this is a {order_type} order",
        /// An adjustment level that is not a finite number above zero.
        AdjustLevelNotPositive { at: f64 } => outcome NotSent, "order.terms.adjust_level_not_positive":
            "the adjustment level {at} is not a finite number above zero",
        /// An adjustment level off the protected side of the stop.
        AdjustLevelUnprotected { at: f64, stop: f64 } => outcome NotSent, "order.terms.adjust_level_unprotected":
            "the adjustment level {at} is not on the protected side of the stop {stop} (a sell stop's above \
             it, a buy stop's below): the stop would fire before the price reached it",
        /// An adjustment's target stop that is not a finite number above zero.
        AdjustTargetNotPositive { to: f64 } => outcome NotSent, "order.terms.adjust_target_not_positive":
            "the adjustment's target stop {to} is not a finite number above zero",
        /// An adjustment's target whose terms the order-terms rule refuses.
        AdjustTarget { why: Box<RefusalOrderTerms> } => carries why, outcome NotSent, "order.terms.adjust_target":
            "the adjustment's target: {why}",
        /// An adjustment's target stop off the near side of its level.
        AdjustTargetFar { to: f64, at: f64 } => outcome NotSent, "order.terms.adjust_target_far":
            "the adjustment's target stop {to} is not on the near side of its level {at} (a sell's below it, a \
             buy's above it): it would fire at once",
    }
}

vike_errors::error_enum! {
    /// Why an order LIST cannot be built as stated (`crate::build_order_list`, `crate::OrderList::client_order_client_ids`,
    /// `crate::build_ladder`): its legs' ids, their links, their parents, a ladder's targets. A leg is counted from 0 in
    /// the list's order, a target from 0 in the ladder's.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalOrderList with ids RefusalOrderListId {
        /// Only some legs name their order id: `named` of its `legs`.
        SomeLegIdsNamed { named: usize, legs: usize } => "order.list.some_leg_ids_named":
            "an order list names every leg's order id or none: {named} of its {legs} legs name one",
        /// A leg names an empty order id.
        LegIdEmpty { leg: usize } => "order.list.leg_id_empty": "leg {leg}'s order id is empty",
        /// A leg names the order id an earlier leg names, `order_client_id` its text.
        LegIdTwice { leg: usize, order_client_id: crate::OrderClientId } => "order.list.leg_id_twice":
            "leg {leg}'s order id {order_client_id} is named twice",
        /// The list has fewer than two legs.
        TooFewLegs { legs: usize } => "order.list.too_few_legs":
            "an order list needs two legs or more, it has {legs}",
        /// The builder was handed `ids` order ids for `legs` legs.
        IdCount { ids: usize, legs: usize } => "order.list.id_count": "{ids} order ids for {legs} legs",
        /// The builder was handed other ids than the ones the legs name.
        NotTheNamedIds => "order.list.not_the_named_ids":
            "the order ids are not the ones the list's legs name",
        /// A leg's parent is not an earlier leg.
        ParentNotEarlier { leg: usize } => "order.list.parent_not_earlier":
            "leg {leg}'s parent is not an earlier leg",
        /// A leg states OCO or OUO without linking a leg, or links legs without stating one of the two.
        LinkWithoutType { leg: usize } => "order.list.link_without_type":
            "leg {leg} needs OCO or OUO exactly when it links other legs",
        /// A leg links `other`, which it cannot: no such leg, itself, its parent or child, or a leg it links twice.
        CannotLink { leg: usize, other: usize } => "order.list.cannot_link": "leg {leg} cannot link leg {other}",
        /// A leg that `other` links does not link it back, or with another type.
        NotLinkedBack { leg: usize, other: usize } => "order.list.not_linked_back":
            "leg {leg} does not link leg {other} back with the same type",
        /// A leg with no parent, no link and no child.
        LinkedToNothing { leg: usize } => "order.list.linked_to_nothing": "leg {leg} is linked to nothing",
        /// A ladder with no take-profit target.
        LadderNoTarget => "order.list.ladder_no_target": "a ladder needs one take-profit target or more",
        /// A ladder's target whose size is not a finite number above zero.
        LadderTargetSize { target: usize, qty: f64 } => "order.list.ladder_target_size":
            "target {target}'s size {qty} is not a finite number above zero",
        /// A ladder's targets that sum past its entry's size.
        LadderTargetsPastEntry { total: f64, qty: f64 } => "order.list.ladder_targets_past_entry":
            "the targets sum to {total}, past the entry's size {qty}",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
