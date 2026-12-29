//! The one place each un-routable command is refused: an ambiguous, an unheld, or a venue-less account,
//! an explicit order client id the engine already holds answered or finished, and the one place an
//! operator's CANCEL that the order registry cannot act on is said out loud (and, for the one explicit
//! verb decision 0196 rule (b) allows, `recon cancel <id>`, sent).
//!
//! It also declares [`RefusalCoreOrder`], the order refusals only this crate raises, with their catalog
//! ids (`crates/vike-model/src/orders/refusals.rs`'s module doc: the ids several crates raise live there),
//! [`RefusalCoreMountLeg`], the leg rule's (`MountLeg::named`), and [`RefusalCoreOrphanDrop`], an operator's
//! confirm that drops no orphan position.
//! Its children: `unheld` (a cancel or modify no registry order answers) and `unroutable` (`answered_order_client_id_status`, ...).

mod unheld;
mod unroutable;

use super::*;

vike_errors::error_enum! {
    /// The order and cancel refusals only the core raises, each with its catalog id: the event carries it as its
    /// `error` (decision 0319), which a screen renders. Each `outcome` is what the refused write DID: what the `RefusalOrderId` set beside
    /// it said, and where none is set, `NotSent` for what never left the node and `OutcomeUnknown` for what may have
    /// reached the venue; `Refused` is only a venue's no (`crates/vike-core/src/runtime/tests/notes/refusals.rs`'s `did`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalCoreOrder with ids RefusalCoreOrderId {
        /// The stuck-order backstop (decision 0171): no venue answer within the confirm grace, even after
        /// the active confirm, so the core ends the order itself. Its OWN id: the venue may still hold it.
        StuckOrderBackstop => outcome OutcomeUnknown, "order.watchdog.no_venue_answer":
            "watchdog: no venue ack within confirm-grace",
        /// A HELD exit a broken journal could not restore (decision 0127): the core that died kept it off the
        /// venue, so nothing holds it any more; its mount hears a terminal `Rejected` in this error at boot.
        HeldExitLost => outcome NotSent, "order.restore.held_exit_lost":
            "restart: held exit lost with a broken journal",
        /// A held order whose `gtd` lifetime ended while it was held: it expires instead of being sent.
        ExpiredBeforeRelease { gtd_expiry: i64, now: i64 } => outcome NotSent, "order.expired_before_release":
            "EXPIRED_BEFORE_RELEASE: gtd_expiry={gtd_expiry} now={now}",
        /// An operator's cancel that reaches no order the node holds (`CoreThread::report_unheld_cancel`): the
        /// headline of the four `CancelNotHeld…` below, one of which its record's `error` is.
        CancelNotHeld => outcome NotSent, "order.cancel_not_held": "the cancel reaches no order this node holds",
        /// [`Self::CancelNotHeld`] of an id the held `UnknownOrder` row `row` carries (`detail` its words).
        CancelNotHeldRow { row: u64, detail: String } => outcome NotSent, "order.cancel_not_held.row":
            "not in this node's order registry: the venue reports it and this node holds it as UnknownOrder \
             #{row} ({detail}), because it was placed before a restart or outside this node. Nothing was sent to \
             the venue and `cancel` cannot reach it: cancel it at the venue (or, on a demo account, `vike-trader trade \
             reconcile cancel {row}` sends the cancel)",
        /// [`Self::CancelNotHeld`] of an id the ownership file remembers, which the first pass has not judged yet.
        CancelNotHeldYet => outcome NotSent, "order.cancel_not_held.not_judged_yet":
            "not in this node's order registry yet: the ownership file remembers it from before the restart and \
             the first reconcile pass has not judged it. Nothing was sent to the venue; once the pass has run it is \
             either adopted (cancel it again) or held as an UnknownOrder (then cancel it at the venue)",
        /// [`Self::CancelNotHeld`] while the node holds `count` `UnknownOrder` rows (`rows` names them).
        CancelNotHeldRows { count: usize, rows: String } => outcome NotSent, "order.cancel_not_held.rows":
            "not in this node's order registry, so nothing was sent to the venue. This node holds {count} \
             UnknownOrder row(s) for venue orders its registry does not know ({rows}; see `vike-trader trade recon \
             ls`): an order placed before a restart is one of them and still rests at its venue. It cannot be \
             cancelled from here: cancel it at the venue",
        /// [`Self::CancelNotHeld`] of an id nothing knows.
        CancelNotHeldUnknown => outcome NotSent, "order.cancel_not_held.unknown":
            "not in this node's order registry (never placed here, or a mistyped id), so nothing was sent to the \
             venue",
        /// An operator's cancel of `order`, an order of a modify chain no live order of which this node holds or
        /// remembers: `last` is the chain's newest order (`OrderLocation::Ended`, `CoreThread::order_location`).
        CancelChainEnded { order: vike_model::OrderClientId, last: vike_model::OrderClientId }
            => outcome NotSent, "order.cancel_chain.ended":
            "{order} is an order of a modify chain that has ended (its last order is {last}): nothing was sent to \
             the venue (or the chain's live order rests at the venue unheld since a restart: see `vike-trader trade \
             recon ls`)",
        /// The same, while the chain's newest order `head` is one the ownership file remembers from before a restart
        /// and the first reconcile pass has not adopted yet.
        CancelChainNotHeldYet { order: vike_model::OrderClientId, head: vike_model::OrderClientId }
            => outcome NotSent, "order.cancel_chain.not_judged_yet":
            "{order} is an order of a modify chain whose live order is {head}, which the ownership file remembers \
             from before the restart and the first reconcile pass has not adopted yet. Nothing was sent to the \
             venue; once the pass has run, {head} is either adopted (cancel it again) or held as an UnknownOrder \
             (then cancel it at the venue)",
        /// The same, while the chain's newest order `head` is held as the `UnknownOrder` row `row`.
        CancelChainRow { order: vike_model::OrderClientId, head: vike_model::OrderClientId, row: u64 }
            => outcome NotSent, "order.cancel_chain.row":
            "{order} is an order of a modify chain whose live order is {head}, which the venue reports and this \
             node holds as UnknownOrder #{row} since a restart. Nothing was sent to the venue and `cancel` cannot \
             reach it: cancel it at the venue (or, on a demo account, `vike-trader trade reconcile cancel {row}` \
             sends the cancel)",
        /// A cancel nothing answered, not even after the order's confirm (`CoreThread::sweep_unanswered_commands`):
        /// a NON-terminal advisory, its outcome unknown.
        UnansweredCancel => outcome OutcomeUnknown, "order.watchdog.unanswered_cancel":
            "watchdog: no venue answer to the cancel, not even after the order's confirm: outcome unknown; the \
             order, if live, is still resting",
        /// A modify nothing answered, not even after the order's confirm: the same advisory.
        UnansweredModify => outcome OutcomeUnknown, "order.watchdog.unanswered_modify":
            "watchdog: no venue answer to the modify, not even after the order's confirm: outcome unknown; the \
             order may keep its old terms",
        /// A trading-status refusal (`RefusalOrderDenial::AccountNotRunning`): the account the order names runs no engine,
        /// and its NOT RUNNING row says `why` (`CoreThread::account_refusal`).
        AccountNotRunningWhy { account: AccountRef, why: String }
            => outcome NotSent, "order.status.account_not_running_why":
            "account-not-running: account={account}: {why}",
        /// The same, for an account no NOT RUNNING row names.
        AccountNotRunning { account: AccountRef } => outcome NotSent, "order.status.account_not_running":
            "account-not-running: account={account}",
        /// A STOPPED account's refusal (`RefusalOrderDenial::AccountStopped`, decision 0169).
        AccountStopped { account: AccountRef } => outcome NotSent, "order.status.account_stopped":
            "ACCOUNT_NOT_RUNNING: account={account}",
        /// An account armed with its orders HELD (`RefusalOrderDenial::OrdersHeld`).
        OrdersHeld { account: AccountRef } => outcome NotSent, "order.status.orders_held":
            "this account's orders are held at its arming: account={account}",
        /// A combo on `venue`, which declares no combo support (`apply/combo.rs`): rejected before it is sent.
        ComboUnsupported { venue: vike_model::Venue } => outcome NotSent, "order.combo.unsupported":
            "venue {venue} does not support combo orders",
        /// A combo priced by its legs on `venue`, whose engine is no paper book: no venue row takes a leg limit.
        ComboLegLimit { venue: vike_model::Venue } => outcome NotSent, "order.combo.leg_limit":
            "venue {venue} takes no limit per combo leg: no venue row does, only a paper book fills one",
        /// A bracket's leg refused with its bracket, whole (`CoreThread::apply_bracket`'s capability preflight): its
        /// sibling `culprit`, the bracket's `leg`, is what `venue` cannot hold.
        BracketSibling { culprit: vike_model::OrderClientId, leg: &'static str, venue: vike_model::Venue }
            => outcome NotSent, "order.bracket.sibling_refused":
            "BRACKET_ATOMIC_REFUSED: culprit={culprit} leg={leg} venue={venue}",
        /// An order list's leg refused with its list, whole (`apply/order_list.rs`): its sibling `culprit`, leg `leg`
        /// (counted from 0), is what `venue` cannot hold.
        ListSibling { culprit: vike_model::OrderClientId, leg: usize, venue: vike_model::Venue }
            => outcome NotSent, "order.list.sibling_refused":
            "ORDER_LIST_ATOMIC_REFUSED: culprit={culprit} leg={leg} venue={venue}",
        /// An order list (or a lone OUO leg) its venue's capability row cannot hold, in the row's words
        /// (`vike_venues`' `order_list_refusal`): every leg carries it.
        ListCannotHold { reason: String } => outcome NotSent, "order.list.venue_cannot_hold": "{reason}",
        /// A leg of a list (an order that links others) the core would hold for its release
        /// (`CoreThread::refuse_linked_release`): held, it would be outside the contingency book, out of its list's reach.
        ListLegTakesNoRelease => outcome NotSent, "order.list.leg_takes_no_release":
            "a leg of an order list takes no release the node holds: held, it would be out of its list's reach",
        /// A modify of a stop the node holds itself (`id`, its arm id or the id it was armed under): no venue order
        /// rests to modify.
        ModifyCoreHeldStop { id: String } => outcome NotSent, "order.modify.core_held_stop":
            "{id} is a stop this node holds itself (its venue rests none): it is moved by `cancel {id}` and a new \
             stop, not by a modify",
        /// A modify of an order of a STOPPED account (`said`: the stopped-account refusal's own words).
        ModifyAccountStopped { said: String } => outcome NotSent, "order.modify.account_stopped":
            "{said}: the account is stopped and its orders are cancelled, so none is changed",
        /// A cancel-first modify of a bracket's leg: `venue` cannot change a `kind` in place.
        ModifyBracketLeg { venue: vike_model::Venue, kind: String }
            => outcome NotSent, "order.modify.bracket_leg":
            "{venue} cannot change a {kind} in place and this order is a leg of a bracket: cancel the bracket's leg \
             and place the new one by hand",
        /// A modify of `order` while one of it is still in flight.
        ModifyInFlight { order: vike_model::OrderClientId } => outcome NotSent, "order.modify.in_flight":
            "a modify of order {order} is already in flight; wait for it to end",
        /// A modify that names no quantity, price or trigger.
        ModifyNamesNothing => outcome NotSent, "order.modify.names_nothing":
            "a modify names neither a quantity nor a price",
        /// An operator's modify of `order` that reaches no live order (`CoreThread::report_unheld_modify`, the cancel's
        /// one resolution `CoreThread::order_location`): `head`, the order itself or its modify chain's newest, is one the
        /// ownership file remembers from before a restart and the first reconcile pass has not adopted yet.
        ModifyNotAdoptedYet { order: vike_model::OrderClientId, head: vike_model::OrderClientId }
            => outcome NotSent, "order.modify.not_adopted_yet":
            "the modify of {order} reaches {head}, an order the ownership file remembers from before the restart \
             that the first reconcile pass has not adopted yet. Nothing was sent to the venue; once the pass has \
             run, {head} is either adopted (modify it again) or held as an UnknownOrder (then change it at the venue)",
        /// The same, while `head` is held as the `UnknownOrder` row `row`.
        ModifyHeldAsRow { order: vike_model::OrderClientId, head: vike_model::OrderClientId, row: u64 }
            => outcome NotSent, "order.modify.held_as_row":
            "the modify of {order} reaches {head}, which the venue reports and this node holds as UnknownOrder \
             #{row}, because it was placed before a restart or outside this node. Nothing was sent to the venue and \
             `modify` cannot reach it: change it at the venue",
        /// The same, of an order of a modify chain that has ended (`last` its newest order).
        ModifyChainEnded { order: vike_model::OrderClientId, last: vike_model::OrderClientId }
            => outcome NotSent, "order.modify.chain_ended":
            "the modify of {order} reaches no live order: its modify chain has ended (its last order is {last}), so \
             nothing was sent to the venue (or the chain's live order rests at the venue unheld since a restart: see \
             `vike-trader trade recon ls`)",
        /// The same, of an id nothing this node holds or remembers.
        ModifyNeverPlaced => outcome NotSent, "order.modify.never_placed":
            "the modify reaches no order this node holds or remembers (never placed here, or a mistyped id), so \
             nothing was sent to the venue",
        /// An operator's order that would take the share the strategy `mount` holds of `symbol`, which his own share
        /// does not cover (`RefusalOrderDenial::MountHoldsShare`, door spec §2b, the owner's rule of 2026-12-22): the
        /// strategy is stopped first (unmounted; its share is then his), then the position closed by hand. `mount`
        /// runs, or WAITS for its slot after a restart (`cold/closing_only.rs`'s `closing_shares`).
        /// shortcut: the words tell the operator to unmount it, which a waiting mount refuses until it has its slot
        /// (`NoteCoreMount::UnmountRefusedNoMount`); give a waiting mount its own words (or an unmount that parks its
        /// share) when an operator meets this in the restart window.
        MountHoldsShare { mount: vike_model::MountId, symbol: vike_marketdata::Symbol }
            => outcome NotSent, "order.owner.mount_holds_share":
            "stop strategy {mount} first: it holds the share of {symbol} this order would take, and your own share \
             does not cover it. Unmount it (its share is then yours), then close by hand; or `vike-trader trade \
             strategy unmount {mount} --close` has the core close its share",
        /// An operator's order that would take the share of the strategy `mount`, which the core is CLOSING for its
        /// unmount (`RefusalOrderDenial::MountUnmounting`; the operator's stop-and-close,
        /// `cold/mount_runtime.rs`'s `unmount_close_begin`): the core sells that share itself.
        MountUnmounting { mount: vike_model::MountId }
            => outcome NotSent, "order.owner.mount_unmounting":
            "strategy {mount} is closing this position; it is removed once flat",
    }
}

vike_errors::error_enum! {
    /// **A strategy's order the core's drain refuses before anything is minted or journaled** ([`DrainRefusal::of`]),
    /// each with its catalog id: the error the mount hears in its `Denied` and the `OrderDenied` carries, its words
    /// rendered only where a person reads them. The lane each is refused under is the `RefusalOrderDenial` its doc names.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalCoreDrain with ids RefusalCoreDrainId {
        /// `UndeclaredSymbol`: the order names `requested`, which its multi-symbol mount (`mount`, its index, on
        /// `venue`/`own`) did not declare; `declared` is the mount's declared symbols, comma-joined.
        UndeclaredSymbol {
            requested: vike_marketdata::Symbol,
            mount: usize,
            venue: vike_model::Venue,
            own: String,
            declared: String,
        } => "order.drain.undeclared_symbol":
            "undeclared symbol `{requested}`: mount {mount} on {venue}/{own} declared [{declared}]",
        /// `UndeclaredSymbol`: the order names `requested` on a mount that declared no symbol, which trades `own` alone
        /// (decision 0277's item 6).
        OtherSymbol { own: String, requested: vike_marketdata::Symbol } => "order.drain.other_symbol":
            "this mount trades {own} only: an order on {requested} is refused, never sent on {own}; a strategy that \
             trades {requested} too declares it (its `symbols`), which mounts it as a leg",
        /// `BrokenTerms`: its release's price condition names `venue` for `symbol` (decision 0267's 2.13): the
        /// simulator names an instrument by its symbol alone, so a backtest could not read it.
        ReleaseNamesVenue { venue: vike_model::Venue, symbol: vike_marketdata::Symbol }
            => "order.drain.release_names_venue":
            "a strategy's price condition reads its own venue only: this one names {venue} for {symbol} (a strategy \
             reads another venue through its own reference leg)",
        /// `InputHold`: the mount's input `input` last closed at `closed` ms, more than two of its bars before the
        /// decision at `at` ms (decision 0271).
        InputStale { input: String, closed: i64, at: i64 } => "order.drain.input_stale":
            "input-stale: the input `{input}` last closed at {closed} ms, more than two of its bars before this \
             decision ({at} ms), so an opening order waits for a fresh bar; a reduce is not held (decision 0271)",
        /// `InputHold`: the mount's input `input` is missing its bar closing at `due` ms, a span its market traded in.
        InputMissing { input: String, due: i64, closed: i64, at: i64 } => "order.drain.input_missing":
            "input-stale: the input `{input}` is missing its bar closing at {due} ms, a span its market traded in (a \
             later bar came, or two of its bars of open market passed since its newest closed at {closed} ms), by \
             this decision ({at} ms), so an opening order waits for a fresh bar; a reduce is not held (decision 0271)",
        /// `InputHold`: the mount's step at `close` ms is HELD, a bar of its set not come (decision 0307 as amended
        /// 2026-12-13).
        StepAwaiting { close: i64 } => "order.drain.step_awaiting":
            "input-stale: the strategy has not decided at {close} ms, as a bar of its series has not come, so an \
             opening order waits for it; a reduce is not held (decision 0307)",
        /// `WarmingUp`: the order names the declared leg `symbol`, whose series has closed `bars` bars, no more than the
        /// `warmup` its strategy states (the owner's «B-1 - do» of 2026-11-26, `CoreThread::warming_hold`).
        WarmingUp { symbol: vike_marketdata::Symbol, bars: usize, warmup: usize } => "order.drain.warming_up":
            "warming-up: {symbol} has closed {bars} bars, and its strategy trades a coin only past its first {warmup} \
             (its `warmup`), so an opening order on it waits; a reduce is not held",
        /// `BrokenList`: a strategy's order list names its own leg ids, which the core mints so the strategy travels
        /// on them.
        ListNamesLegIds => "order.drain.list_names_leg_ids":
            "a strategy's order list may not name its own leg ids: the core mints every strategy order's id so its \
             strategy travels on it",
        /// `BrokenList`: a strategy's order list whose leg `leg` (counted from 0) the lifetime or terms rule refuses.
        ListLeg { leg: usize, refusal: vike_model::RefusalOrderTerms } => "order.drain.list_leg":
            "leg {leg}: {refusal}",
        /// `BrokenList`: a strategy's order list (a ladder's too) the list builder refuses.
        ListBroken { refusal: vike_model::RefusalOrderList } => carries refusal,
            "order.drain.list_broken": "{refusal}",
        /// `BrokenRebalance`: the journal refused a rebalance's write-ahead record, `error` the journal's own words, so
        /// it is not worked and nothing is sent (decision 0302).
        RebalanceUnjournaled { error: String } => "order.drain.rebalance_unjournaled":
            "the journal refused its write-ahead record ({error}): nothing was sent",
    }
}

vike_errors::error_enum! {
    /// A strategy's leg name the leg rule refuses (`MountLeg::named`, decision 0293), each with its catalog id: the
    /// caller decides on the variant, and its text is what the mount's refusal says.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalCoreMountLeg with ids RefusalCoreMountLegId {
        /// A `SYMBOL@BOOK` whose book token the rule refuses; `why` is `vike_model`'s `parse_leg_name` words.
        BookRefused { why: String } => "mount.leg.book_refused": "{why}",
        /// A book whose venue word is no venue this build knows; `words` lists the ones it does.
        NoVenue { leg: String, venue: String, words: String } => "mount.leg.no_venue":
            "the leg `{leg}` names `{venue}`, which is no venue (one of {words})",
        /// A bare `SYMBOL@venue` of the mount's own venue: it names no account, and a leg of the mount's own account
        /// is named by its symbol alone.
        OwnVenueNoAccount { leg: String, venue: vike_model::Venue, symbol: String } =>
            "mount.leg.own_venue_no_account":
            "the leg `{leg}` names the mount's own venue `{venue}` and no account: a leg on the mount's own \
             account is named by its symbol alone (`{symbol}`), one on another account of `{venue}` by that \
             account (`{symbol}@{venue}/<LABEL>`)",
    }
}

vike_errors::error_enum! {
    /// A mount on TRADE-COUNT bars (an `<n>t` interval, decision 0315) both mount doors refuse, as its backtest does:
    /// a count series closes at no instant another series closes at.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalCoreCountBarMount with ids RefusalCoreCountBarMountId {
        /// A declared leg: a strategy on count bars trades its own symbol alone.
        Leg { leg: String, symbol: String, interval: String } => "mount.count_bars.leg":
            "— it trades `{leg}` beside `{symbol}` on trade-count bars (`{interval}`, decision 0315): a strategy on \
             count bars trades its own symbol alone (count series close at no common instant, so a backtest would \
             value the other symbols at their last count bar where a live mount values them at their mark), so a \
             backtest refuses a portfolio on count bars and so does a live mount",
        /// A declared input (`Strategy::inputs`); `names` lists them, each in backticks.
        Inputs { names: vike_errors::List, interval: String } => "mount.count_bars.inputs":
            "reads the input {names} (`Strategy::inputs`) on trade-count bars (`{interval}`, decision 0315): a count \
             bar closes at no instant an input's bar closes at, so a backtest refuses inputs on count bars and so does \
             a live mount. Mount it on a time interval, or mount a strategy that reads no input",
    }
}

vike_errors::error_enum! {
    /// **Why the core is in its safe state** (`CoreCold::fault`'s cause), each with its catalog id: code decides on the
    /// variant (a journal fence's own fault is the one a stall's lift clears, `journal_stall.rs`), a person reads the
    /// text, rendered where it is shown (the published snapshot's `fault`, a line, a log).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum FaultCore with ids FaultCoreId {
        /// A handler panicked (a fold, a strategy hook, a boundary block, a risk-clock stage): `panic` is the panic's
        /// own payload, words this crate does not own.
        HandlerPanic { panic: String } => "core.fault.handler_panic": "{panic}",
        /// The snapshot publish panicked.
        PublishPanic => "core.fault.publish_panic": "panic during snapshot publish",
        /// The teardown panicked (a client's detach, a last pump).
        TeardownPanic => "core.fault.teardown_panic": "panic during teardown",
        /// The journal fence halted the node on a STALL, which lifts by itself (`journal_stall.rs`).
        JournalStall { since: super::journal_stall::HaltedAt } => "core.fault.journal_stall":
            "the command journal could not write for 1 s and no write has failed (the filesystem stalled): orders \
             that open risk are refused NOT SENT, cancels and orders that close a position leave unrecorded, and \
             every account is HALTED until the journal has kept up for 60 s and a fresh Snapshot is in the page \
             cache; then the halt LIFTS BY ITSELF and each account trades in the state it held before it (at most 3 \
             lifts an hour: a 4th stall within the hour, or a journal write that fails, holds the halt until the \
             node restarts) (halted by a journal stall at {since})",
        /// The journal fence's halt holds until the restart, for `why`.
        JournalHeld { since: super::journal_stall::HaltedAt, why: super::journal_stall::JournalHold }
            => "core.fault.journal_held":
            "the command journal could not write for 1 s (the filesystem stalled, or the disk is full, read-only \
             or failing): orders that open risk are refused NOT SENT, cancels and orders that close a position \
             leave unrecorded, and every account is HALTED until the node restarts; once the journal's disk writes \
             again (free it if it is full), stop and start the node: a clean restart comes back in the trading \
             state each account held before this halt (a crash comes back halted) (halted at {since}; held until \
             the restart: {why})",
    }
}

vike_errors::error_enum! {
    /// **Why an operator's confirm did NOT drop a local position the venue never reported**
    /// (`CoreThread::drop_orphan_position`'s three refusals), each with its catalog id: the confirm's verdict is read
    /// off the value (a refusal, never its words), and its words ride the confirm note.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalCoreOrphanDrop with ids RefusalCoreOrphanDropId {
        /// The local `symbol` is now `now` where the pass saw `saw`: a fill since the pass, so the row describes a book
        /// that no longer exists.
        QuantityMoved { symbol: vike_marketdata::Symbol, now: f64, saw: f64 }
            => "core.reconcile.drop_orphan.quantity_moved":
            "NOT dropped: the local {symbol} is now {now} where the pass saw {saw}; the next pass re-raises it",
        /// The position's own average price is no usable close price (not finite, or not above zero).
        UnusablePrice { average_price: f64 } => "core.reconcile.drop_orphan.unusable_price":
            "NOT dropped: the local average price {average_price} is not a usable close price",
        /// The engine refused the closing fill: `symbol` still reads `left`.
        FillRefused { symbol: vike_marketdata::Symbol, left: f64 } => "core.reconcile.drop_orphan.fill_refused":
            "NOT dropped: the engine refused the closing fill, {symbol} still reads {left}",
    }
}

/// **One refusal of the strategy drain** (`CoreThread::deny_legs_as`): which denial it is and its error (decision
/// 0319), both from ONE typed value by the constructor that takes it, so no lane spells one apart from the other. Its
/// words are put down only where no error can carry them (a value whose error does not render back to them,
/// [`Self::of`]), for the log line alone: beside an error they are empty, and the `OrderDenied` carries none
/// (SPEC_NO_TEXT §5). A strategy's refusal of its own order (`vike_model::OrderBroker::deny`) builds none: the drain
/// lends its error from the buffered order's terms (`CoreThread::drain_submission`).
///
/// Every constructor is `#[cold]` + `#[inline(never)]`: reached only on a refusal. Once they formatted no words they
/// grew small enough to inline into `CoreThread::drain_broker_buffered`, and that hot loop's larger body cost every
/// drained order instructions (F0 of batch s1-1213: `folio-core 100000 10` +16 instr a fill, `core 1000000` +8).
pub(crate) struct DrainRefusal {
    denial: vike_model::RefusalOrderDenial,
    reason: String,
    error: Option<vike_errors::ErrorCode>,
}

impl DrainRefusal {
    /// A refusal of the pre-trade judge's own (a mount's leverage cap, a stopped mount): its error built directly
    /// from the figures it holds (the owner's Q2 of 2026-12-11), each variant's rendering pinned by
    /// `crates/vike-execution/src/refusal_tests.rs`.
    #[cold]
    #[inline(never)]
    pub(crate) fn risk(refusal: &vike_risk::RefusalExecutionRisk) -> Self {
        Self { denial: refusal.denial(), reason: String::new(), error: Some(refusal.code()) }
    }

    /// A trading-status refusal (`status_gate.rs`): `denial`, as its account's refusal when it names one (`said`,
    /// `CoreThread::account_refusal`), else as its own; built directly as [`Self::risk`], each variant pinned by
    /// `crates/vike-core/src/runtime/tests/notes/refusals.rs`.
    #[cold]
    #[inline(never)]
    pub(crate) fn status(
        denial: vike_model::RefusalOrderDenial,
        said: Option<RefusalCoreOrder>,
    ) -> Self {
        let error = said.map_or_else(|| denial.error_code(), |said| said.error_code());
        Self { denial, reason: String::new(), error: Some(error) }
    }

    /// A rebalance refused whole (`RefusalOrderDenial::BrokenRebalance`) by the law: a cold catalog value, its error checked.
    #[cold]
    #[inline(never)]
    pub(crate) fn rebalance(broken: &vike_execution::rebalance::RebalanceBroken) -> Self {
        Self::of(vike_model::RefusalOrderDenial::BrokenRebalance, broken)
    }

    /// An order whose terms the terms rules refuse (`RefusalOrderDenial::BrokenTerms`): a cold catalog value (a strategy's
    /// mistake, never a market lane), its error checked.
    #[cold]
    #[inline(never)]
    pub(crate) fn terms(why: &vike_model::RefusalOrderTerms) -> Self {
        Self::of(vike_model::RefusalOrderDenial::BrokenTerms, why)
    }

    /// A combo the combo rules refuse (`RefusalOrderDenial::BrokenCombo`): a cold catalog value, its error checked.
    #[cold]
    #[inline(never)]
    pub(crate) fn combo(why: &vike_model::ComboError) -> Self {
        Self::of(vike_model::RefusalOrderDenial::BrokenCombo, why)
    }

    /// A refusal of `denial`'s lane by a catalog value (an undeclared symbol, a stale input, the list rules, a
    /// strategy's price condition on another venue, a refused journal write, a rebalance leg its law denies:
    /// [`RefusalCoreDrain`] and the rules' own catalogs), its error checked: the value's words only when its error
    /// cannot carry them.
    #[cold]
    #[inline(never)]
    pub(crate) fn of(
        denial: vike_model::RefusalOrderDenial,
        why: &impl vike_errors::ErrorEnum,
    ) -> Self {
        match why.checked_error() {
            Some(error) => Self { denial, reason: String::new(), error: Some(error) },
            None => Self { denial, reason: why.to_string(), error: None },
        }
    }

    /// Its denial, its words (empty beside an error) and its error.
    pub(crate) fn into_parts(
        self,
    ) -> (vike_model::RefusalOrderDenial, String, Option<vike_errors::ErrorCode>) {
        (self.denial, self.reason, self.error)
    }
}

/// How many held-row ids one line of [`CoreThread::report_unheld_cancel`] names before it says "and N more".
const MAX_ROW_IDS_NAMED: usize = 5;

/// `#id, #id, ... and N more`, the ids exactly as `vike-trader trade recon ls` prints them.
fn named_row_ids(ids: &[u64]) -> String {
    let mut s =
        ids.iter().take(MAX_ROW_IDS_NAMED).map(|i| format!("#{i}")).collect::<Vec<_>>().join(", ");
    if ids.len() > MAX_ROW_IDS_NAMED {
        s.push_str(&format!(" and {} more", ids.len() - MAX_ROW_IDS_NAMED));
    }
    s
}

/// Does `venue`'s client take a `(order client id, symbol)` pair for an order of ours that rests on the venue,
/// outside the restore step? Only where BOTH existing tables say the pair is true and the client is
/// already taught it in the live system: the venue's restore is open
/// (`vike_venues::venue_restore::restores_orders`) AND its reports carry OUR order client id (`echoes_order_client_id`).
///
/// ⚠ **The second term is the one that matters.** Hyperliquid's row prints the venue's own hashed
/// `cloid`, not an order client id: `adopt_restored` would seed its exec thread's order map under that hex, and
/// `crates/bridges/hyperliquid/src/execution/state.rs`'s `cancel_any` then hashes it a second time instead
/// of sending the wire path that `recon cancel` was proven on. So the pair is never taught there.
/// ⚠ **The first term keeps every other venue exactly as it was**: a venue whose restore is off (aster,
/// polymarket, ...) reads `adopt_restored` as "the engine holds this order", which a row the registry does
/// not hold is not.
pub(super) fn row_symbol_is_taught(venue: vike_model::Venue) -> bool {
    vike_venues::venue_restore::restores_orders(venue)
        && vike_venues::venue_order_client_id_budget::order_client_id_budget_for(venue)
            .echoes_order_client_id()
}
