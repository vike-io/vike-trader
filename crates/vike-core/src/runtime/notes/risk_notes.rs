//! **What the risk watchdog says in the recent-events ring** ([`NoteCoreRisk`]), by catalog id and typed params, never
//! in words: the core writes the id word as the line and the note as its typed twin
//! (`crate::runtime::journaling::ring`'s `say_risk`), and a screen puts the words back (`vike_errors_table::words_of`). Each
//! template is the sentence the core wrote itself before, byte for byte
//! (`crates/vike-core/src/runtime/tests/notes/risk_notes.rs` keeps the old `format!`s and proves it per variant). A clause
//! a line said only sometimes is an id of its own, so a reader decides on the id, never on a word. The operator's
//! un-latch of a mount's budget (`cold/mount_unlatch.rs`) says its lines here too, its refusal typed by
//! [`RefusalCoreUnlatch`].
//!
//! **A risk watchdog's line is a typed note, never words** (`crates/vike-core/src/runtime/notes/risk_notes.rs`'s
//! `NoteCoreRisk`, 23 `core.risk.*` ids). Every risk-sweep site calls `crates/vike-core/src/runtime/cold/ring.rs`'s
//! `say_risk`: `recent` gets the id word, the cold ring a `RecentLine::Runtime` twin with the id and the typed params, and
//! a reader renders the words from the generated table. The paired `tracing::warn!` keeps its words (a log is display). A
//! template renders back to the line it replaced, byte for byte (`crates/vike-core/src/runtime/tests/notes/risk_notes.rs`'s
//! `every_risk_note_renders_back_to_its_words`, every id at the edge values); a test decides on the id and its figures
//! (`crates/vike-core/src/runtime/tests/support.rs`'s `said_notes`, `crates/vike-execution/src/test_events.rs`'s
//! `cents`), never on the words.

use vike_errors::List;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{MountId, OrderClientId, Venue};

vike_errors::error_enum! {
    /// **A line of the risk watchdog** (`cold/risk.rs`): a skipped engine, the margin call, the drawdown latch and
    /// a mount's budget latch, and its operator's un-latch. A note, not a refusal: it is said once per episode (a
    /// margin-call `WARNING` at every closed bar while it holds), and the states it reports are typed elsewhere
    /// (`vike_model::TradingStatusCause::{DrawdownLatch, MountBudgetLatch}`). `account` and `route` are an engine's
    /// route key, `group` a currency group's label (`vike_model::ledger_label`), `mount` a mount's slot and
    /// `mount_id` its sanitized id.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRisk with ids NoteCoreRiskId {
        /// The price-only sweeps skip an engine whose book is on another network than its price feed
        /// (`vike_risk::basis::PriceOnlySkip::Network`): neither the margin call nor the drawdown latch acts on it.
        SkipNetwork { venue: Venue, route: AccountRef } => "core.risk.skip.network":
            "price-only risk sweeps SKIP the {venue} engine {route}: its price feed dials another network than the \
             account trades on; the margin call and the drawdown latch do not act on it until that clears",
        /// A price-only engine's oldest marked position (`symbol`, `age_s` seconds old) is past the price-only bound
        /// (`PriceOnlySkip::Stale`): the margin call skips it. No latch is configured.
        SkipStale { venue: Venue, route: AccountRef, symbol: Symbol, age_s: i64 } => "core.risk.skip.stale":
            "price-only risk sweeps SKIP the {venue} engine {route}: a marked position's price is older than the \
             price-only bound (a dead pump?); the margin call does not act on it until that clears ({symbol} is \
             {age_s} s old)",
        /// [`Self::SkipStale`] under a configured drawdown latch, which values the engine at its last known price.
        SkipStaleLatch { venue: Venue, route: AccountRef, symbol: Symbol, age_s: i64 } => "core.risk.skip.stale_latch":
            "price-only risk sweeps SKIP the {venue} engine {route}: a marked position's price is older than the \
             price-only bound (a dead pump?); the margin call does not act on it until that clears, and the drawdown \
             latch values it at its last known price ({symbol} is {age_s} s old)",
        /// A MOUNTED engine's oldest marked position is past the bound on the risk clock: the clock's margin call and
        /// mount budget skip it, its closed bars still judge it. No latch is configured.
        SkipStaleMounted { venue: Venue, route: AccountRef, symbol: Symbol, age_s: i64 }
            => "core.risk.skip.stale_mounted":
            "mounted-engine clock sweeps SKIP the {venue} engine {route}: a marked position's price is older than the \
             price-only bound (a dead pump?); the clock's margin call and mount budget do not act on it until that \
             clears ({symbol} is {age_s} s old) (its closed bars still judge it)",
        /// [`Self::SkipStaleMounted`] under a configured drawdown latch, which values the engine at its last known
        /// price.
        SkipStaleMountedLatch { venue: Venue, route: AccountRef, symbol: Symbol, age_s: i64 }
            => "core.risk.skip.stale_mounted_latch":
            "mounted-engine clock sweeps SKIP the {venue} engine {route}: a marked position's price is older than the \
             price-only bound (a dead pump?); the clock's margin call and mount budget do not act on it until that \
             clears, and the drawdown latch values it at its last known price ({symbol} is {age_s} s old) (its closed \
             bars still judge it)",
        /// The margin call's warning band (`vike_risk::margin_call::MarginCall::Warning`).
        MarginCallWarning { used: f64, remaining: f64 } => "core.risk.margin_call.warning":
            "margin-call WARNING: used={used:.2} remaining={remaining:.2}",
        /// A breach whose every close (`in_flight` of them) is already out: nothing is added.
        MarginCallCovered { in_flight: usize } => "core.risk.margin_call.covered":
            "margin-call breach COVERED: {in_flight} close(s) already in flight, none added",
        /// A breach released `positions` reduce-only closes.
        MarginCallLiquidating { positions: usize } => "core.risk.margin_call.liquidating":
            "MARGIN CALL: liquidating {positions} position(s)",
        /// `account` of a non-dollar `group` reported no wallet in `secs` seconds: the group is judged on its
        /// configured `seed` from now on (`vike_risk::drawdown::LatchEvent::WalletWaitOver`).
        LatchWalletWaitOver { group: Symbol, account: AccountRef, secs: i64, seed: f64 }
            => "core.risk.drawdown_latch.wallet_wait_over":
            "LATCH WAIT OVER ({group} group): {account} reported no wallet in {secs} s, so the group is judged on its \
             configured seed {seed:.2}, as before; a wallet that arrives later is still adopted",
        /// `account` of a non-dollar `group` has not reported its wallet: the group is not judged for at most `secs`
        /// seconds (`LatchEvent::WalletWaits`).
        LatchWalletWaits { group: Symbol, account: AccountRef, seed: f64, secs: i64 }
            => "core.risk.drawdown_latch.wallet_waits":
            "LATCH WAITS ({group} group): {account} has not reported its wallet yet, so the group's base is still the \
             configured seed {seed:.2} and the group is not judged until the wallet is adopted, for at most {secs} s",
        /// The capital `base` is not positive, so the `threshold` fraction measures nothing (`LatchEvent::Disarmed`),
        /// on a node of one currency group.
        LatchDisarmed { base: f64, threshold: f64 } => "core.risk.drawdown_latch.disarmed":
            "DRAWDOWN LATCH DISARMED: capital base {base:.2} is not positive, so a {threshold:.4} drawdown fraction \
             cannot be measured — set a positive `seed_cash` on the mount",
        /// [`Self::LatchDisarmed`] of `group`, on a node of several.
        LatchDisarmedGroup { group: Symbol, base: f64, threshold: f64 }
            => "core.risk.drawdown_latch.disarmed_group":
            "DRAWDOWN LATCH DISARMED ({group} group): capital base {base:.2} is not positive, so a {threshold:.4} \
             drawdown fraction cannot be measured — set a positive `seed_cash` on the mount",
        /// The latch TRIPPED: the node is liquidate-only (`LatchEvent::Tripped`, `drawdown_percent` its fraction
        /// × 100), on a node of one currency group.
        LatchTripped { peak: f64, curve: f64, base: f64, pnl: f64, drawdown_percent: f64 }
            => "core.risk.drawdown_latch.tripped":
            "DRAWDOWN LATCH: liquidate-only (peak={peak:.2} curve={curve:.2} capital_base={base:.2} own_pnl={pnl:.2} \
             drawdown={drawdown_percent:.2}%)",
        /// [`Self::LatchTripped`] by `group`, on a node of several.
        LatchTrippedGroup { group: Symbol, peak: f64, curve: f64, base: f64, pnl: f64, drawdown_percent: f64 }
            => "core.risk.drawdown_latch.tripped_group":
            "DRAWDOWN LATCH ({group} group): liquidate-only (peak={peak:.2} curve={curve:.2} capital_base={base:.2} \
             own_pnl={pnl:.2} drawdown={drawdown_percent:.2}%)",
        /// A latched mount still holds `size` with no close in flight: its flatten of `qty` is offered again (said once
        /// per episode, sent at every sweep).
        MountFlattenOfferedAgain { mount: usize, venue: Venue, symbol: Symbol, size: f64, qty: f64 }
            => "core.risk.mount_budget.flatten_offered_again":
            "MOUNT BUDGET LATCH: mount {mount} ({venue}/{symbol}) still holds {size:.8} with no close in flight: its \
             flatten is offered again ({qty:.8}), and again at every sweep until it is flat",
        /// A mount's budget latched it liquidate-only at `loss` and `notional`.
        MountBudgetLatched { mount: usize, venue: Venue, symbol: Symbol, loss: f64, notional: f64 }
            => "core.risk.mount_budget.latched":
            "MOUNT BUDGET LATCH: mount {mount} ({venue}/{symbol}) liquidate-only (loss={loss:.2} \
             notional={notional:.2})",
        /// The latch's flatten wanted `want`, the book could still take `qty` beside the closes in flight (above 0).
        MountFlattenClamped { mount: usize, venue: Venue, symbol: Symbol, want: f64, qty: f64 }
            => "core.risk.mount_budget.flatten_clamped":
            "MOUNT BUDGET LATCH: mount {mount} ({venue}/{symbol}) flatten clamped: it wanted {want:.8}, the book can \
             still take {qty:.8} beside the closes already in flight",
        /// [`Self::MountFlattenClamped`] with nothing left to take: no flatten is sent.
        MountFlattenSkipped { mount: usize, venue: Venue, symbol: Symbol, want: f64, qty: f64 }
            => "core.risk.mount_budget.flatten_skipped":
            "MOUNT BUDGET LATCH: mount {mount} ({venue}/{symbol}) flatten skipped: it wanted {want:.8}, the book can \
             still take {qty:.8} beside the closes already in flight",
        /// The operator un-latched the mount `mount_id` (`cold/mount_unlatch.rs`): its loss budget re-armed from
        /// `base`, its loss arm `max_loss` (it had counted `was_loss`), its notional cap `max_notional` unchanged.
        MountUnlatched {
            mount_id: MountId,
            venue: Venue,
            symbol: Symbol,
            base: f64,
            was_loss: f64,
            max_loss: f64,
            max_notional: f64,
        } => "core.risk.mount_budget.unlatched":
            "MOUNT BUDGET UNLATCHED by the operator: mount `{mount_id}` ({venue}/{symbol}) trades again. Its loss \
             budget is re-armed from its CURRENT net realized PnL of {base:.2}, the new base: it counted a loss of \
             {was_loss:.2} when it latched and latches again after a further loss of {max_loss:.2}; its notional cap \
             {max_notional:.2} is unchanged (it judges the open exposure, not history)",
        /// [`Self::MountUnlatched`] of a budget with no notional cap.
        MountUnlatchedNoNotional {
            mount_id: MountId,
            venue: Venue,
            symbol: Symbol,
            base: f64,
            was_loss: f64,
            max_loss: f64,
        } => "core.risk.mount_budget.unlatched_no_notional":
            "MOUNT BUDGET UNLATCHED by the operator: mount `{mount_id}` ({venue}/{symbol}) trades again. Its loss \
             budget is re-armed from its CURRENT net realized PnL of {base:.2}, the new base: it counted a loss of \
             {was_loss:.2} when it latched and latches again after a further loss of {max_loss:.2}",
        /// [`Self::MountUnlatched`] of a budget with no loss arm.
        MountUnlatchedNoLossArm { mount_id: MountId, venue: Venue, symbol: Symbol, base: f64, max_notional: f64 }
            => "core.risk.mount_budget.unlatched_no_loss_arm":
            "MOUNT BUDGET UNLATCHED by the operator: mount `{mount_id}` ({venue}/{symbol}) trades again. Its loss \
             budget is re-armed from its CURRENT net realized PnL of {base:.2}, the new base: this budget has no loss \
             arm; its notional cap {max_notional:.2} is unchanged (it judges the open exposure, not history)",
        /// [`Self::MountUnlatched`] of a budget with neither arm.
        MountUnlatchedNoArms { mount_id: MountId, venue: Venue, symbol: Symbol, base: f64 }
            => "core.risk.mount_budget.unlatched_no_arms":
            "MOUNT BUDGET UNLATCHED by the operator: mount `{mount_id}` ({venue}/{symbol}) trades again. Its loss \
             budget is re-armed from its CURRENT net realized PnL of {base:.2}, the new base: this budget has no loss \
             arm",
        /// The operator's un-latch was refused, nothing changed.
        MountUnlatchRefused { why: RefusalCoreUnlatch } => "core.risk.mount_budget.unlatch_refused":
            "MOUNT UNLATCH REFUSED: {why}",
    }
}

vike_errors::error_enum! {
    /// **Why the operator's un-latch of a mount's budget changed nothing** (`cold/mount_unlatch.rs`'s
    /// `unlatch_mount`), and, carried in [`Self::HoldsPosition`], what is closing the position it still holds.
    /// `mount_id` is the sanitized id asked for while no live mount holds it (an operator's text), else that mount's
    /// own id; `venue` and `symbol` the mount's own instrument.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalCoreUnlatch with ids RefusalCoreUnlatchId {
        /// A blank id.
        EmptyId => "core.risk.mount_budget.unlatch.empty_id": "an empty mount id names no mount",
        /// No live mount of the id; `live` lists the ids that are.
        NoMount { mount_id: String, live: List } => "core.risk.mount_budget.unlatch.no_mount":
            "no live strategy mount with id `{mount_id}` ({live})",
        /// No live mount of the id, and the core runs none.
        NoMountNone { mount_id: String } => "core.risk.mount_budget.unlatch.no_mount_none":
            "no live strategy mount with id `{mount_id}` (it runs none)",
        /// The mount is not latched.
        NotLatched { mount_id: MountId, venue: Venue, symbol: Symbol } => "core.risk.mount_budget.unlatch.not_latched":
            "mount `{mount_id}` ({venue}/{symbol}) is not latched: there is nothing to clear",
        /// The mount's account is stopped.
        AccountStopped { mount_id: MountId, venue: Venue, symbol: Symbol }
            => "core.risk.mount_budget.unlatch.account_stopped":
            "mount `{mount_id}` ({venue}/{symbol}) trades an account that is stopped: nothing runs it, and its flatten \
             could not be sent; unlatch it once the account runs again",
        /// The mount still holds `held` (each row's size, and its instrument when it is not the mount's own), and
        /// `tail` says what closes it.
        // `held`'s items are typed sub-notes, one a row (`NoteCoreItem::Held` and the two beside it): the size an
        // `f64`, the instrument its venue and symbol.
        HoldsPosition {
            mount_id: MountId,
            venue: Venue,
            symbol: Symbol,
            held: List,
            tail: Box<RefusalCoreUnlatch>,
        } => "core.risk.mount_budget.unlatch.holds_position":
            "mount `{mount_id}` ({venue}/{symbol}) still holds {held}: unlatch it once it is flat; {tail}",
        /// The mount still has `live` live orders and `arms` armed conditionals.
        LiveOrders { mount_id: MountId, venue: Venue, symbol: Symbol, live: usize, arms: usize }
            => "core.risk.mount_budget.unlatch.live_orders":
            "mount `{mount_id}` ({venue}/{symbol}) still has {live} live order(s) and {arms} armed conditional(s): the \
             latch cancels the mount's resting orders once, and a cancel the venue held back is not offered again; \
             cancel them (`vike-trader trade order cancel`, or `mass-cancel`) and unlatch once the published account \
             shows none",
        /// [`Self::LiveOrders`], naming the `first` live order.
        LiveOrdersNamed {
            mount_id: MountId,
            venue: Venue,
            symbol: Symbol,
            live: usize,
            first: OrderClientId,
            arms: usize,
        }
            => "core.risk.mount_budget.unlatch.live_orders_named":
            "mount `{mount_id}` ({venue}/{symbol}) still has {live} live order(s) (for one: `{first}`) and {arms} armed \
             conditional(s): the latch cancels the mount's resting orders once, and a cancel the venue held back is \
             not offered again; cancel them (`vike-trader trade order cancel`, or `mass-cancel`) and unlatch once the \
             published account shows none",
        /// A [`Self::HoldsPosition`] tail: its flatten of `qty` was offered again just now.
        FlattenSent { qty: f64 } => "core.risk.mount_budget.unlatch.flatten_sent":
            "its flatten was offered again just now ({qty:.8}) and is offered again at every sweep until it is flat",
        /// A tail: a reduce-only close is already out.
        FlattenInFlight => "core.risk.mount_budget.unlatch.flatten_in_flight":
            "a reduce-only close is already out for it (the latch's own flatten, the margin call's or an operator's) \
             and none was stacked on it",
        /// A tail: its flatten waits for its engine or its trade link.
        FlattenWaits => "core.risk.mount_budget.unlatch.flatten_waits":
            "its flatten waits: the mount's engine is halted or its trade link is down, and it is offered again at a \
             sweep once that is over",
        /// A tail: it reads flat now.
        ReadsFlat => "core.risk.mount_budget.unlatch.reads_flat": "it reads flat now: send the command again",
        /// A tail: a cancel-only budget closes nothing.
        CancelOnly => "core.risk.mount_budget.unlatch.cancel_only":
            "this budget is cancel-only (`policy.mount_loss_action` is `cancel_only`), so nothing closes the position: \
             close it by hand (`vike-trader trade position flatten`)",
        /// A tail: the operator's stop-and-close closes it (its budget went at the close's begin).
        UnmountClosing => "core.risk.mount_budget.unlatch.unmount_closing":
            "the operator's stop-and-close is closing it (`trade strategy unmount --close`): the core offers its close \
             again at every sweep and unmounts the mount once it is flat, its latch with it",
    }
}
