//! The `ExecutionClient` venue-adapter seam — the ONE trait every venue bridge implements
//! (and the boxed cross-venue impl). Re-exported by `mod.rs` as `vike_execution::ExecutionClient` and
//! `execution_engine::ExecutionClient`.

use std::sync::Arc;

use vike_model::events::{CancelCause, Event};
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsNew, OrderSessionsRender};
use vike_model::{OrderCancelIntent, OrderClientId, OrderRequest, OrderVenueId};

/// The wait an engine runs (decision 0279) before ANY call that
/// sends an order effect out of the process through its client (`submit`, `submit_batch`, `cancel*`,
/// `modify*`, `confirm`). The live core installs one when it journals; it returns once every journal
/// record appended so far is in the kernel's page cache, so no order leaves before its write-ahead
/// record, or [`JournalCannotWrite`] when the journal did not take them within its bound. An engine
/// without one sends at once, as before.
#[derive(Clone)]
pub struct OrderSendFence(std::sync::Arc<dyn Fn() -> Result<(), JournalCannotWrite> + Send + Sync>);

impl OrderSendFence {
    pub fn new(wait: impl Fn() -> Result<(), JournalCannotWrite> + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(wait))
    }

    #[inline]
    pub fn wait(&self) -> Result<(), JournalCannotWrite> {
        (self.0)()
    }
}

/// [`OrderSendFence::wait`]'s refusal: the journal did not take the records within its bound (a full,
/// read-only or failing disk; `vike_journal`'s `WriteFence::wait`). What the engine then does is decision
/// 0279's addendum of 2026-11-23: an effect that can open risk is NOT SENT, and a cancel, a confirm or an exit
/// the position covers leaves unrecorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalCannotWrite;

/// The venue-client seam: `submit`/`cancel` are the ONLY order-mutating calls that leave the
/// core; every state change comes back as venue events through the ingest channel.
///
/// **Every order door names its orders by KEY** (decision 0317's N5″ amendment, plan D's N5″-5): an [`OrderIdKey`]
/// read under `sessions`, the table of whoever holds the order (the core's `OrderRegistry::sessions`, the gatewayhub's
/// `AccountSessions::order_sessions`, the one a bridge is handed as `AdapterInputs::order_sessions`), lent as its `Arc`
/// so a client that queues the call to a thread of its own (the shared exec actor) takes it along. A door that answers
/// `Err` sent NOTHING, and its caller publishes the refusal (a submit's terminal `OrderRejected`, a cancel's or a
/// modify's non-terminal advisory), so no order leaves with an empty id and none vanishes. A key the table did not
/// give renders empty: [`render_order_key`] turns that into [`ORDER_KEY_NOT_IN_TABLE`], the one check the shared
/// clients run before they send. ⚠ A WRAPPER forwards every door by hand, or the inner override is shadowed by the
/// default.
pub trait ExecutionClient {
    /// **The session table the client's engine keys its orders in** (decision 0317's amendment of 2026-12-28): what
    /// every door here is lent, and what the engine's registry holds (`OrderRegistry<C::Sessions>`), so a hot call on
    /// the table is a direct one. A host's client names the table (`vike_order_sessions::OrderSessions`), whose READ
    /// face a venue's report reader parses with; a client inside vike-core's closure holds the render face alone.
    type Sessions: OrderSessionsNew;

    /// Send `request`, whose key is `request.order_client_id`. `Err`: nothing was sent (the caller rejects the order).
    fn submit(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
    ) -> Result<(), &'static str>;
    /// Cancel the order keyed `key`, saying WHY (see [`OrderCancelIntent`]; a caller that cannot classify passes
    /// [`OrderCancelIntent::Unspecified`], the flatten-safe value). The one cancel door of a VENUE: the engine's every
    /// cancel reaches it through [`Self::cancel_numbered`]'s default, so a venue that meters its cancels sees every
    /// intent. `Err`: nothing was sent.
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<Self::Sessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str>;
    /// Modify a resting order's qty/price in place (RUST-NATIVE HFT surface).
    /// Takes the WHOLE resting `order` (not just its key) so venues that need more than the order client id to
    /// build a modify can get it — Binance-futures modify requires `side` plus BOTH qty and price,
    /// with unchanged fields falling back to `order.qty`/`order.price`. `new_qty`/`new_price` are
    /// the requested changes (`None` = keep the resting value). Fire-and-forget like `cancel`; the
    /// authoritative `OrderModified` returns over the event stream. Default no-op: a client that
    /// cannot modify leaves the order unchanged — override to support native modify.
    fn modify(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        let _ = (order, sessions, new_qty, new_price);
        Ok(())
    }
    /// Modify a resting order's TRIGGER in place, with its qty and limit as [`ExecutionClient::modify`]
    /// takes them. Reached only for a kind whose `new_price` is NOT its trigger (a stop-limit, a
    /// take-profit: `vike_model::modified_price_is_trigger` is false): a stop's trigger rides `modify`'s
    /// `new_price`, as it always has (`Engine::modify_order_with_trigger`). Fire-and-forget like
    /// `modify`: the venue's `OrderModified` (carrying `new_trigger_price`) or a non-terminal
    /// `OrderModifyRejected` returns over the event stream.
    ///
    /// ⚠ **DEFAULT: refuse, `Err(TRIGGER_MODIFY_UNSUPPORTED_REASON)`, and send nothing.** The caller
    /// publishes the `Err` as a non-terminal `OrderModifyRejected` on the order, so a client that never
    /// heard of a trigger modify answers one in words and never moves the limit alone. A WRAPPER forwards
    /// this by hand like every other method, or the inner client's override is shadowed by the refusal.
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        let _ = (order, sessions, new_qty, new_price, new_trigger_price);
        Err(super::TRIGGER_MODIFY_UNSUPPORTED_REASON)
    }
    /// Submit many orders at once (RUST-NATIVE HFT surface). Default: fan out to per-order
    /// `submit`, so batching works on every client immediately, stopping at the first refusal (the orders before it
    /// were sent). Override to use a venue batch endpoint (Binance `POST /batchOrders`, OKX/Bybit batch), and to judge
    /// the batch WHOLE where one order of it can be refused (the shared exec actor: one key the table did not give
    /// sends none of them). Each order still produces its own canonical event stream.
    fn submit_batch(
        &mut self,
        requests: &[OrderRequest],
        sessions: &Arc<Self::Sessions>,
    ) -> Result<(), &'static str> {
        for r in requests {
            self.submit(r, sessions)?;
        }
        Ok(())
    }
    /// Cancel many orders at once, saying WHY ([`Self::cancel`]'s intent for each). Default: fan out to per-order
    /// `cancel`, stopping at the first refusal, as [`Self::submit_batch`]. Override for a venue batch/mass-cancel
    /// endpoint: one that DECLARED a bulk lane (`ExecutionClientActor::with_bulk_cancel`) queues the whole batch with
    /// this intent as a single command, so the venue's planner can choose a native mass-cancel over `n` round trips.
    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<Self::Sessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        for &key in keys {
            self.cancel(key, sessions, intent)?;
        }
        Ok(())
    }
    /// ACTIVELY re-confirm the status of the order keyed `key` with the venue (RUST-NATIVE).
    /// Fire-and-forget like `cancel`: the venue's authoritative terminal
    /// (`OrderAccepted`/`OrderFilled`/`OrderRejected`) returns over the ingest lane. The
    /// confirm-grace watchdog issues this so a WEDGED adapter is PRODDED rather than only waited
    /// on. HARD CONTRACT: the re-query MUST run OFF the core fold thread (on the adapter's own
    /// thread) — never block here. DEFAULT no-op (the watchdog's last-resort reject backstops it);
    /// override to run the venue's EXISTING status re-query (the one behind
    /// `resolve_ambiguous_submit`).
    fn confirm(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<Self::Sessions>,
    ) -> Result<(), &'static str> {
        let _ = (key, sessions);
        Ok(())
    }
    /// Raise this client's stop flags and RETURN AT ONCE — join nothing, block on nothing. Phase
    /// one of a teardown across SEVERAL clients: run it on every client first, and each one's
    /// threads are already winding down by the time the first [`ExecutionClient::detach`] join is
    /// entered.
    ///
    /// **Why.** A venue's `detach` costs at least one stop-flag POLL on its user-data pump
    /// (`crates/vike-bridge-core/src/websocket_session/user.rs`'s `USER_DATA_POLL` is 1s, and
    /// `vike_bridge_core::websocket_session::user::run_user` re-checks the flag on that
    /// cadence), so detaching one engine at a time pays that wind-down PER ENGINE; raised on every
    /// client first, the whole mount costs about ONE. The EXACT twin of
    /// `vike_data::DataClient::begin_shutdown` (`crates/vike-recorder/src/runtime.rs`'s `stop_all`
    /// carries the shared cost model). The caller is `vike_core::runtime`'s `CoreThread::run`
    /// teardown, via [`crate::Engine::begin_shutdown`].
    ///
    /// **DEFAULT no-op** (the additive-growth rule of `modify` / `confirm` / `on_bar`): a REQUIRED
    /// method would redden `crates/vike-bridge-core/tests/bridge_conformance.rs` for every roster
    /// venue at once. A client that does not override it is still torn down correctly by
    /// [`ExecutionClient::detach`]; it just pays its wind-down serially — so a WRAPPER that does
    /// not delegate it silently inherits this no-op.
    ///
    /// ⚠ **Two rules an override MUST hold.** It may not JOIN anything (that hands the serial cost
    /// straight back), and it must be IDEMPOTENT with [`ExecutionClient::detach`] — `detach` runs
    /// after it on the same client, re-sending the same stop signal, and is also still called on
    /// its OWN (by `Engine::shutdown`'s other callers and by tests).
    ///
    /// ⚠ It deliberately does NOT cancel, flatten or touch resting orders. The one shutdown policy
    /// that reaches the venue, `CoreConfig::cancel_orders_on_shutdown`, runs BEFORE phase one while
    /// every client is still attached; order traffic here would hit a client whose stop flag is up.
    fn begin_detach(&mut self) {}
    /// symmetric shutdown half; default no-op
    fn detach(&mut self) {}
    /// In-process clients (TestExecutionClient) synthesize venue events; the core loop
    /// pumps them through the bus after each command/event. Real venue clients return
    /// None — their events arrive over the ingest channel.
    fn poll_events(&mut self) -> Option<Event> {
        None
    }

    /// Whether [`Self::poll_events`] may return an event now: `false` only when it certainly returns `None`, so the core's
    /// pump (`vike_core`'s `CoreThread::pump_client`) skips the poll of a client with nothing queued. `true` by default: a
    /// client that does not answer is polled as it always was. The in-process books answer exactly (the paper book, its
    /// multi-symbol wrapper); a wrapper forwards it.
    fn has_events(&self) -> bool {
        true
    }

    /// [`Self::submit`] of an order the core numbered `order` (its `crate::OrderCoreId`, `None` for one it did not):
    /// an in-process book keeps the number with the order and names its own events by it
    /// ([`Self::poll_numbered`]), so the engine's fold finds the order by number, never by its key. `symbol` is
    /// `request.symbol` interned (the order's registry handle's, `OrderHandle::symbol`), by which an in-process
    /// book finds the order's book and knows it its own with no text compared. The default forgets both: every client
    /// that synthesizes no events.
    fn submit_numbered(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        order: Option<crate::OrderCoreId>,
        symbol: vike_marketdata::Symbol,
    ) -> Result<(), &'static str> {
        let _ = (order, symbol);
        self.submit(request, sessions)
    }

    /// [`Self::submit_numbered`] of an order a history core asks its book to answer BY RETURN (plan D's C2, decision
    /// 0310's amendment of 2026-12-05): an in-process book that answers typed hands back the submit's `Submitted` and
    /// `Accepted` instead of queueing them, as the last step it took (`Submitted` alone when it refused the order), for
    /// the core to fold where its pump would have (`Engine::submit_order_owned` hands it on); every other answer (the
    /// refusal, a fill at the standing quote) is queued as `submit_numbered` queues it. `Ok(None)`: nothing was answered
    /// so; `Err`: nothing was sent, as [`Self::submit`]'s. The default is `submit_numbered` and `None`: every client that
    /// is no such book. ⚠ A WRAPPER must forward it.
    fn submit_born(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.submit_numbered(request, sessions, Some(order), symbol).map(|()| None)
    }

    /// [`Self::submit_born`] of an order HELD PLAIN (`vike_model::OrderRequestPlain`: written a market or a limit at
    /// a finite price, `Gtc`, not reduce-only, with no other term; no other request can be handed here), the door
    /// `Engine::submit_order_owned_plain` sends by: the same answer and the same events as `submit_born`, by a book
    /// that can skip every rule a plain order cannot meet (`vike_paper::ExecutionClientPaper`). The default is
    /// `submit_born`: every client with no such shortcut. ⚠ A WRAPPER must forward it, or the book behind it takes
    /// the full door. How often: once per plain order answered by return.
    fn submit_born_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<Self::Sessions>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.submit_born(request.into_inner(), sessions, order, symbol)
    }

    /// [`Self::submit_born_plain`] of a plain order that IS reduce-only (the core's plain market close), the door
    /// `Engine::submit_order_owned_plain` sends it by where its `REDUCE_ONLY` says so: the same answer and the same
    /// events as `submit_born`, by a book that skips every rule a plain order cannot meet and keeps the reduce-only
    /// law. A door of its own, so the plain door of an order that is not reduce-only reads no flag. The default is
    /// `submit_born`. ⚠ A WRAPPER must forward it, or the book behind it takes the full door. How often: once per
    /// plain reduce-only order answered by return.
    fn submit_born_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<Self::Sessions>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.submit_born(request.into_inner(), sessions, order, symbol)
    }

    /// [`Self::poll_events`] with the number of the order the event names, when this client knows it
    /// ([`Self::submit_numbered`]): the same events in the same order, and an in-process book built to answer typed
    /// (`vike_paper::ExecutionClientPaper::answering_typed`) hands its typed answers here ([`crate::Polled::Book`],
    /// decision 0310) where it would hand their `Event`s; the core's pump is the one caller. The default knows no
    /// number and no typed answer.
    fn poll_numbered(&mut self) -> Option<crate::Polled> {
        self.poll_events().map(|event| crate::Polled::Event(event, None))
    }

    /// [`Self::cancel`] of an order the core numbered `order` (decision 0317): an in-process book finds it by the number
    /// its submit gave it ([`Self::submit_numbered`]) and names its answer by it. `cause` is what the cancel is sent
    /// for (decision 0339): a place that answers a cancel itself (the paper book) ends the order by it, and the
    /// gatewayhub's lease keeps it for the venue's plain answer. **The engine sends every cancel through this door
    /// and [`Self::cancel_batch_numbered`]**; the default drops the number and the cause and cancels by the key, as a
    /// venue does. ⚠ A WRAPPER must forward it, or the cause is lost with the number.
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<Self::Sessions>,
        order: Option<crate::OrderCoreId>,
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Result<(), &'static str> {
        let _ = (order, cause);
        self.cancel(key, sessions, intent)
    }

    /// [`Self::cancel_batch`] of orders the core numbered, `orders[i]` the number of `keys[i]`
    /// ([`Self::cancel_numbered`]'s rule for each, its `cause` the one cause of them all). The default sends the keys
    /// as one batch, as a venue does. ⚠ A WRAPPER must forward it.
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<Self::Sessions>,
        orders: &[Option<crate::OrderCoreId>],
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Result<(), &'static str> {
        let _ = (orders, cause);
        self.cancel_batch(keys, sessions, intent)
    }

    /// [`Self::modify`] of an order the core numbered `number` ([`Self::cancel_numbered`]'s rule). The default is
    /// [`Self::modify`]. ⚠ A WRAPPER must forward it.
    fn modify_numbered(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        number: Option<crate::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        let _ = number;
        self.modify(order, sessions, new_qty, new_price)
    }

    /// **[`Self::modify_numbered`] made IN PLACE, owing no answer**: `true` when this client moved the resting order
    /// the core numbered `number` to `new_qty` and `new_price` (in [`Self::modify_numbered`]'s terms) where it rests and
    /// owes no event for it, which the caller then writes into its own record of the order itself
    /// (`crate::Engine::modify_order_numbered_plain`, a history core's plain modify); `false`, nothing done, where it
    /// does not. The default is `false`, so every client but the paper book's takes [`Self::modify_numbered`] and
    /// answers as ever. Kept out of a `dyn` client's vtable (`Self: Sized`): a history core's book is a concrete one
    /// (`vike_paper`'s), and a `dyn` client, a live venue's, makes none.
    ///
    /// How often: once per modify a history core makes by its order's number; never live.
    fn modify_numbered_in_place(
        &mut self,
        order: &OrderRequest,
        number: crate::OrderCoreId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> bool
    where
        Self: Sized,
    {
        let _ = (order, number, new_qty, new_price);
        false
    }

    /// [`Self::modify_trigger`] of an order the core numbered `number` ([`Self::cancel_numbered`]'s rule). The default
    /// is [`Self::modify_trigger`]. ⚠ A WRAPPER must forward it.
    fn modify_trigger_numbered(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        number: Option<crate::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        let _ = number;
        self.modify_trigger(order, sessions, new_qty, new_price, new_trigger_price)
    }

    /// Whether every fill this client emits through [`Self::poll_events`] carries a trade id it MINTED ONCE and never
    /// emits again (the in-process paper book), so no dedup ledger could ever find one of them folded. `false` (the
    /// default) for every venue adapter and test client: a history core skips its trade-id ledgers only for the
    /// fills of a client that says `true` (`Engine::trust_own_book_trade_ids`).
    fn mints_unique_trade_ids(&self) -> bool {
        false
    }

    /// PAPER-MODE seam: the core calls this on each closed bar of the strategy
    /// mount's series BEFORE the strategy runs — an in-process paper exchange fills its
    /// resting book here with the backtest engine's exact next-open semantics. Real
    /// venue clients ignore it.
    fn on_bar(&mut self, _bar: &vike_marketdata::Bar) {}

    /// [`ExecutionClient::on_bar`] with the bar's QUOTE SIDES, the verb the core calls: `Some` with
    /// the bid's and the ask's path over the bar's window when the node folded the venue's quotes
    /// beside it, `None` where none came. The paper exchange judges a buy on the ask's path and a
    /// sell on the bid's (`vike_fills::fill_model::side_bar`, owner 2026-11-16); the default drops the
    /// sides and calls `on_bar`. ⚠ A WRAPPER must forward THIS verb too, or its inner paper book gets
    /// the default and fills at the mid or the print again.
    fn on_bar_sides(
        &mut self,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        let _ = sides;
        self.on_bar(bar);
    }

    /// The POSITION of `symbol`'s book in this client, which [`ExecutionClient::on_bar_sides_at`] takes back: the
    /// core asks it once, when it plans a series (`vike_core`'s moment plan, decision 0308), never per bar.
    /// DEFAULT `None`: a client that keeps no books by position (every venue adapter, a one-book paper exchange).
    /// A position once answered stays that symbol's book's for the client's life. ⚠ A WRAPPER forwards it beside
    /// `on_bar_sides_at`; one that does not answers `None`, and its bars take `on_bar_sides` as before.
    fn book_index(&self, symbol: vike_marketdata::Symbol) -> Option<usize> {
        let _ = symbol;
        None
    }

    /// [`ExecutionClient::on_bar_sides`] with the position [`ExecutionClient::book_index`] answered for the bar's
    /// series (`usize::MAX` where it answered none): the verb a single-account core's moment calls. DEFAULT: the
    /// position is dropped and `on_bar_sides` called. An override CHECKS that the book at `book` is the bar's
    /// symbol's and routes by the symbol where it is not, so a stale or foreign position never hands a bar to
    /// another book. ⚠ A WRAPPER must forward it, as it forwards `on_bar_sides`.
    ///
    /// `inline(always)`: the default is a forwarder, so a one-book client's bar costs what `on_bar_sides` did (the
    /// core's `instr/bar` rule); F0 2026-12-08, this crate's and vike-paper's 17 marks made `#[inline]` together:
    /// core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote.
    #[inline(always)]
    fn on_bar_sides_at(
        &mut self,
        book: usize,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        let _ = book;
        self.on_bar_sides(bar, sides);
    }

    /// **The engine installed `value` as what one unit of `symbol` is worth**, from the venue's facts
    /// (`Engine::admit_symbol`'s mounted arm on a `paper` engine). DEFAULT: nothing, a venue books by its
    /// own unit. The paper exchange keeps it for a symbol whose name fixes no unit (an IG epic: the owner's
    /// ruling of 2026-11-16), so it takes that symbol's orders and its ledger and fills agree. ⚠ A WRAPPER
    /// must forward it, or its inner paper book keeps refusing the symbol.
    fn on_contract_value(
        &mut self,
        symbol: vike_marketdata::Symbol,
        value: vike_model::ContractValue,
    ) {
        let _ = (symbol, value);
    }

    /// **The engine's position in `symbol` is `size`** (signed, the gate's figure: `Engine::gate_position_size_of_key`),
    /// said where the engine changes it other than by this client's own fills: the boot restore
    /// (`Engine::restore_runtime_state`). DEFAULT: nothing, a venue holds its own position. The paper exchange takes
    /// it as its book's position, which its reduce-only law and its bracket cap read (decision 0237's amendment of
    /// 2026-12-09), so a restored position's reduce-only exit closes it instead of meeting a flat book. ⚠ A WRAPPER
    /// must forward it, or the day it wraps a paper book that book judges a restored position as flat.
    fn on_position(&mut self, symbol: vike_marketdata::Symbol, size: f64) {
        let _ = (symbol, size);
    }

    /// **The engine holds its position in `symbol` on `lot`**: a fill's sum within dust of a whole number of lots IS
    /// that number of lots (`vike_model::position_on_lot`, the owner's ruling of 2026-12-22); `0.0`: none. Said where
    /// the lot the gate reads (`grid_for`) can change, and only there: the engine's assembly, a symbol joining it, an
    /// admission (a datahub grid move comes as one; the mount's also re-states each extra symbol that falls back to
    /// it) or its release, and the boot restore (after [`Self::on_position`], for every symbol a restored order or
    /// position names). Never per send or per fill. A book told it before its fills holds every one of them on the lot.
    /// DEFAULT: nothing, a venue holds its own position. The paper exchange holds its book's position on the same lot,
    /// so its reduce-only law reads the position the account holds (0.2, not `0.19999999999999998`).
    /// ⚠ A WRAPPER must forward it, as it forwards [`Self::on_position`].
    fn on_lot(&mut self, symbol: vike_marketdata::Symbol, lot: f64) {
        let _ = (symbol, lot);
    }

    /// **The engine books `symbol`'s money at `rate`**: the account-currency units one unit of its QUOTE currency
    /// is worth (decision 0183's factor, `Account::quote_rate_of`), finite and positive. Said where the rate a
    /// symbol quoted in another currency than the account's is booked at changes, and only there: an admitted rate
    /// (`Engine::admit_quote_rate`: once per bar of the rate pair on history, the node's rate timer live) and the
    /// boot restore. Never per send or per fill, and never for a symbol quoted in the account's own currency.
    /// DEFAULT: nothing, a venue charges its own commission. The paper exchange writes a commission schedule whose
    /// money amount is the ACCOUNT's in quote money at it (`vike_model::CommissionSchedule::in_quote`, the owner's
    /// word of 2026-12-27), so its fill law still reads one schedule and the account still books the answer times
    /// this rate. ⚠ A WRAPPER must forward it, as it forwards [`Self::on_lot`].
    fn on_quote_rate(&mut self, symbol: vike_marketdata::Symbol, rate: f64) {
        let _ = (symbol, rate);
    }

    /// **Rest `order`, a journaled resting order, again**: asked once per such order at the boot restore
    /// (`vike_core`'s `rest_restored_orders`), never on the fold; `mark` is the journaled last price of its symbol, `None`
    /// when the journal holds none; `last_fill_n` is the highest `n` of a `paper-<order>-<n>` fill id of this order that
    /// the engine's restored fill ledgers hold (0: none), so the order's next fill is minted past it and not refused as
    /// one already folded. `true` = it rests here now, at its remaining size and with no event, and the engine
    /// takes the record back into its registry. DEFAULT: `false`, a venue holds its own orders and its first reconcile
    /// pass adopts them (decision 0120). The paper exchange, whose book died with the process, rests it (decision 0127's
    /// amendment of 2026-12-09). ⚠ A WRAPPER must forward it, or the paper book it wraps loses its orders at a restart.
    fn rest_restored(
        &mut self,
        order: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        let _ = (order, mark, last_fill_n);
        false
    }

    /// PAPER-MODE seam: one QUOTE of `symbol` (the venue's bid and ask at `timestamp`; a side that is not a
    /// finite price above zero is one the quote does not state), the clock a paper book fills its resting
    /// orders on the moment the market reaches them (decision 0285's amendment of 2026-11-16), and the
    /// current market a paper market order meets or is refused by (its amendment of 2026-11-17). The core calls it for a stated `paper` engine only, so a node
    /// with none does nothing per quote. Real venue clients ignore it (the default). The symbol is its INTERNED
    /// handle (the core's tick row holds it): a paper book matches its own symbol by handle, no text compared.
    /// ⚠ A WRAPPER must forward it, as it forwards [`ExecutionClient::on_bar_sides`].
    fn on_tick_quote_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        bid: f64,
        ask: f64,
        timestamp: i64,
    ) {
        let _ = (symbol, bid, ask, timestamp);
    }

    /// PAPER-MODE seam: one TRADE PRINT of `symbol` (its price and size at `timestamp`), the market context a paper
    /// book's impact model measures a fill on a QUOTE against (`vike_fills::market_impact::ImpactModelTickWindow`, the
    /// simulator's tick-lane window). It judges no order. The core calls it for a stated `paper` engine only; a book
    /// with no impact model keeps nothing. Real venue clients ignore it (the default). ⚠ A WRAPPER of a paper book
    /// must forward it, as it forwards [`ExecutionClient::on_tick_quote_key`], or the book's quote fills measure no print.
    fn on_tick_trade_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        price: f64,
        size: f64,
        timestamp: i64,
    ) {
        let _ = (symbol, price, size, timestamp);
    }

    /// PAPER-MODE seam: whether this client folds the L2 books [`Self::on_l2_book`] hands it. The core asks it ONCE, where
    /// its engine set changes (`vike_core`'s `refresh_paper_engines`), never per book, so a node none of whose stated
    /// `paper` engines says `true` does no work per book message. DEFAULT `false`: every venue adapter and a paper book
    /// with no book option. ⚠ A WRAPPER of a paper book must forward it beside [`Self::on_l2_book`].
    fn takes_l2_books(&self) -> bool {
        false
    }

    /// PAPER-MODE seam: one L2 BOOK of `symbol`, as the core's book lane folded it (the `Ingest::Book` arm, BEFORE the
    /// strategies hear it), handed by its `Arc` so a book keeping it pays a refcount, never a copy. A paper book with
    /// its book options on keeps it as the depth its fills walk and its queue estimates move by (`vike_paper`'s
    /// `client/book_fill.rs`); a book judges NO order on it, as the simulator's tick replay fills nothing on a book
    /// event. The core calls it only for a stated `paper` engine and only while one says [`Self::takes_l2_books`].
    /// DEFAULT: nothing. ⚠ A WRAPPER of a paper book must forward it.
    fn on_l2_book(&mut self, symbol: vike_marketdata::Symbol, book: &Arc<vike_marketdata::L2Book>) {
        let _ = (symbol, book);
    }

    /// PAPER-MODE seam: whether this client wants [`Self::in_bar_facts`] told. The core asks it ONCE per engine, where
    /// its engine set changes (`vike_core`'s `refresh_paper_engines`), never per order, so a node none of whose engines
    /// says `true` tells nothing and pays nothing. DEFAULT `false`. ⚠ A WRAPPER must forward it beside
    /// [`Self::in_bar_facts`].
    fn wants_in_bar_facts(&self) -> bool {
        false
    }

    /// PAPER-MODE seam: what the core knows of the order keyed `order` and no `OrderResting` carries (the exit a
    /// reduce-only leg belongs to, the fill whose hook placed it: [`vike_model::InBarOrderFacts`]), told right BEFORE
    /// that order's submit, only to a client that says [`Self::wants_in_bar_facts`] and only for an order with a fact
    /// to tell. ⚠ The tell comes BEFORE the engine's risk gate: an order the gate refuses after it never reaches
    /// [`Self::submit`], so its fact is never followed by its order. A book keys what it keeps by the order and drops
    /// a fact no submit claimed (at the next one, or the bar's end); it never keeps one waiting for an order. Nothing
    /// is told again after a restart: an order the boot restore rests again ([`Self::rest_restored`]) carries no facts.
    /// DEFAULT: nothing. ⚠ A WRAPPER must forward it.
    fn in_bar_facts(
        &mut self,
        symbol: vike_marketdata::Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        let _ = (symbol, order, facts);
    }

    /// PAPER-MODE seam: fill the resting orders keyed `keys` at the CLOSE of the last bar
    /// the book was shown (its quote sides' closes where it had them), stamped with that bar's END: its
    /// window's start (what its sides state, else the bar's own stamp) plus `bar_width_ms`. They are the
    /// orders a strategy whose file declares `fill = "close"` placed on that bar (a rebalance's
    /// children). The core calls it right after their boundary placed them, for a stated `paper` engine
    /// or any engine of a history core (`vike_core`'s `core_simulates_fills`). Real venue clients ignore
    /// it (the default). ⚠ A WRAPPER must forward it.
    fn fill_at_close(&mut self, keys: &[OrderIdKey], bar_width_ms: i64) {
        let _ = (keys, bar_width_ms);
    }

    /// [`Self::fill_at_close`] of the orders the core numbered `orders` (their submits' numbers,
    /// [`Self::submit_numbered`]): a book finds them by number. The core calls it for a stated `paper`
    /// engine, or any engine of a history core (a backtest's, whose engine nobody tells a tier:
    /// `vike_core`'s `closes_on_paper`). Real venue clients ignore it (the default). ⚠ A WRAPPER must
    /// forward it.
    fn fill_at_close_numbered(&mut self, orders: &[crate::OrderCoreId], bar_width_ms: i64) {
        let _ = (orders, bar_width_ms);
    }

    /// PAPER-MODE seam, [`ExecutionClient::fill_at_close`]'s twin: fill the resting orders keyed `keys` at
    /// the OPEN of the last bar the book was shown (its quote sides' opens where it had them), stamped with that bar's
    /// window start. They are the increases a rebalance RELEASED once its reductions filled at that same open (spec
    /// §3.4: the simulator fills both at one open), placed after the bar closed, which a bar-clock book would
    /// otherwise meet on the NEXT bar, one bar late. The core calls it right after such a release's children drained,
    /// for a stated `paper` engine or any engine of a history core (`vike_core`'s `core_simulates_fills`). On a
    /// quote-clock book the children met the standing quote at their submit,
    /// so nothing named is resting and the call does nothing. Real venue clients ignore it (the default). ⚠ A WRAPPER
    /// must forward it.
    fn fill_at_open(&mut self, keys: &[OrderIdKey]) {
        let _ = keys;
    }

    /// PAPER-MODE seam: while `hold` is `true`, an order submitted is a `fill = "close"` strategy's bar
    /// order that [`ExecutionClient::fill_at_close`] fills at its bar's close next, so the book does not
    /// meet it at the standing quote, whatever quote came after that bar (a sandboxed strategy's reply
    /// arrives after some). The core raises it around such a drain, for a stated `paper` engine, or any
    /// engine of a history core ([`Self::fill_at_close_numbered`]'s). Real venue clients ignore it (the default).
    /// ⚠ A WRAPPER must forward it.
    fn hold_for_close(&mut self, hold: bool) {
        let _ = hold;
    }

    /// PAPER-MODE seam: the core's word that the bars closing at `close_ms` have ARRIVED and wait for their live
    /// moment (decision 0307, the moments spec's §3.8). An order submitted from now on takes part in no bar that
    /// OPENED before `close_ms`: such a bar's path holds prices from before the order, so the order waits for the
    /// next bar (or a quote). The core says it as a live moment starts to wait, for a stated `paper` engine only; a
    /// backtest never says it. Real venue clients ignore it (the default). ⚠ A WRAPPER must forward it.
    fn bars_closed(&mut self, close_ms: i64) {
        let _ = close_ms;
    }

    /// PAPER-MODE seam: the core's word that the bar it hands this book next closes at `close_ms`, the close of the
    /// moment it folds (decision 0307), said before each member's fills at the open, a late bar's too, while a combo
    /// was lowered on the core. A paper book clocks its resting COMBOS' leg marks by it: a mark is stamped with it and
    /// a combo fills only on marks of one close, so legs whose series have different intervals (a `1h` leg beside a
    /// `1m` one) meet on their bars of ONE moment, whichever ranks first, and the fill is stamped at the latest open
    /// of the legs' bars. Nothing else reads it. A direct driver that never says it keeps each bar's open as the clock. Real
    /// venue clients ignore it (the default). ⚠ A WRAPPER of a book that rests combos must forward it.
    fn moment_close(&mut self, close_ms: i64) {
        let _ = close_ms;
    }

    /// What THIS client's [`ExecutionClient::modify`] does to a resting order's outstanding size —
    /// what `Engine::modify_order` needs before it may net a partially filled order's
    /// executed lots out of the pre-trade projection.
    ///
    /// **DEFAULT `None` = "ask the venue table"** (`vike_venues::modify_semantics` on the engine's
    /// venue string), what every real venue adapter wants. Override ONLY when this client is not
    /// the venue it is mounted under.
    ///
    /// ⚠ **The one override is the paper exchange.** `vike_tradehub_core::make_engine` (and
    /// `vike_tradehub_core::build_paper_strategy_core_with`) label a `vike_paper::ExecutionClientPaper` mount with
    /// the REAL venue string, so a paper mount on binance/okx/bybit looks up `InPlaceTotal`, while
    /// the paper book's `modify` assigns the modify's quantity to the REMAINING size — netting there
    /// would let the gate assume `q − filled` while the book executes `q`. Declared on the CLIENT,
    /// the convention travels with the object that implements it and no mount can forget it.
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        None
    }

    /// The KEY, in `sessions`, of the id THIS venue's reports carry for the order keyed `key`, when that id is a pure
    /// function of the order's text and NOT the text itself — Hyperliquid's `cloid` is `keccak(order client id)`. The
    /// client keys the venue's text where it enters (a bridge where it computes it, the gateway client where the
    /// daemon's answer arrives), so the core reads no text here (decision 0317's amendment of 2026-12-28). `None` too
    /// for a key the table did not give.
    ///
    /// **DEFAULT `None` = "the venue echoes our order client id verbatim (or carries none)"**, which is every
    /// other roster venue: their reports already name the order client id, so nothing needs translating.
    ///
    /// **The contract.** `Some(w)` promises that an open-order report or a fill report of the
    /// venue names this order by exactly `w` in `order_client_id` (the key its text has in `sessions`), in this process
    /// and after a restart alike, and that `w` can be computed without any state the restart lost. It is the
    /// one input of the restore's translation step
    /// (`crates/vike-core/src/runtime/cold/restore.rs`'s module doc): vike-core, which sits ABOVE every
    /// bridge and cannot compute a venue hash, asks the client for the wire id of each restored
    /// order, rewrites the pass's reports from wire id back to order client id, and only then plans. The bridge
    /// answers a pure question and never reads the ownership file (it is a lower layer than the
    /// core and knows no mounts).
    ///
    /// Pure and cheap, called at pass cadence only, never per market message. It must not block,
    /// touch the network or allocate registry state.
    fn wire_id_for(&self, key: OrderIdKey, sessions: &Arc<Self::Sessions>) -> Option<OrderIdKey> {
        let _ = (key, sessions);
        None
    }

    /// Tell this client that orders a PREVIOUS session left resting are about to be live again:
    /// each [`RestoredOrder`] names the order the engine registry now holds by its key in `sessions`, the symbol it
    /// rests on and, when the core holds one, the id the venue acknowledged it under. Called by the restore
    /// step AFTER the planner adopted them, on the fold thread, and by the tradehub's re-teaching
    /// after a gatewayhub restart (`crates/vike-tradehub/src/venue_backend/gateway/reteach.rs`).
    ///
    /// **DEFAULT no-op**: a client whose cancel, modify and event paths need no state the restart
    /// lost (every venue whose cancel is keyed by the order client id alone) has nothing to learn. A client
    /// that keeps per-order state in memory (Hyperliquid's `OrderClientIdVenueRegistry` and its order client id -> asset
    /// map, fxcm's venue-order-id routes, IG's `dealId`s) overrides this to rebuild exactly that, so
    /// a later `cancel`, a WS event or a fill of the restored order resolves as it would have in the
    /// session that placed it. A client that needs no venue id ignores
    /// [`RestoredOrder::venue_order_id`]; one that needs it treats `None` as today's answer (nothing
    /// to rebuild by).
    ///
    /// ⚠ **Must return at once.** Like `cancel` it runs on the single-writer fold: hand the work to
    /// the adapter's own thread through the command lane it already has (FIFO with later
    /// commands, so a `cancel` sent after this one sees the state) and never touch the network
    /// here. Idempotent: the same order may be announced again by a later pass.
    fn adopt_restored(&mut self, orders: &[RestoredOrder], sessions: &Arc<Self::Sessions>) {
        let _ = (orders, sessions);
    }

    /// **The table the engine's keys are under** (`Engine::share_sessions`, and once at `Engine::new`): an in-process
    /// book (`vike_paper`'s) keeps it, so it names its orders by their requests' keys. A venue's client names its
    /// orders under its host's table and keeps none (this default).
    fn share_order_sessions(&mut self, sessions: &Arc<Self::Sessions>) {
        let _ = sessions;
    }
}

/// What an order door of [`ExecutionClient`] (and of `vike_bridge_core::rest::VenueRest`) answers for a key its session
/// table did not give (decision 0317's N5″ amendment; plan D §9.6): such a key renders EMPTY, and an empty id at a
/// venue is an order with no name. The caller turns it into the order's terminal `OrderRejected` (a submit) or the
/// non-terminal advisory (a cancel, a modify). [`super::RefusalExecutionOrder::OrderKeyNotInTable`]'s words.
pub const ORDER_KEY_NOT_IN_TABLE: &str =
    super::RefusalExecutionOrderId::OrderKeyNotInTable.template();

/// `key`'s text in `sessions`, or [`ORDER_KEY_NOT_IN_TABLE`] for a key the table did not give (it renders empty): the
/// one check a client that sends an order's text runs before it sends.
pub fn render_order_key<S: OrderSessionsRender + ?Sized>(
    sessions: &S,
    key: OrderIdKey,
) -> Result<OrderClientId, &'static str> {
    let order_client_id = sessions.render(key);
    if order_client_id.is_empty() { Err(ORDER_KEY_NOT_IN_TABLE) } else { Ok(order_client_id) }
}

/// One order a previous session left resting, as [`ExecutionClient::adopt_restored`] teaches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredOrder {
    /// The order client id the engine registry holds it under, as its key in the table of whoever holds the order
    /// (the core's, or the bridge host's after the lease handed it over).
    pub order_client_id: OrderIdKey,
    /// The unified symbol it rests on.
    pub symbol: String,
    /// The id the venue acknowledged it under, as the core holds it (the accept's, or the one a
    /// modify replaced it with); `None` when the core holds none (never acknowledged, or an older
    /// peer's frame). Only a client that keys its own state by the venue's id reads it.
    pub venue_order_id: Option<OrderVenueId>,
}

impl RestoredOrder {
    /// A restored order the core holds no venue order id for.
    pub fn new(order_client_id: OrderIdKey, symbol: impl Into<String>) -> Self {
        Self { order_client_id, symbol: symbol.into(), venue_order_id: None }
    }

    /// The order a venue report names by our order client id, with the report's venue order id (an empty one is
    /// none); `None` for a report that carries no order client id.
    pub fn of_report(report: &vike_model::OrderStatusReport) -> Option<Self> {
        Some(Self {
            order_client_id: report.order_client_id?,
            symbol: report.symbol.to_string(),
            venue_order_id: (!report.venue_order_id.is_empty())
                .then(|| report.venue_order_id.clone()),
        })
    }
}

/// Heterogeneous-venue support (cross-venue runtime): a boxed client IS a client, so one
/// `CoreThread<Box<dyn ExecutionClient<Sessions = S> + Send>>` can drive N different venue adapters.
/// Every method delegates explicitly — trait-object defaults would otherwise shadow a
/// concrete client's overrides (batch endpoints, paper on_bar).
impl<S: OrderSessionsNew> ExecutionClient for Box<dyn ExecutionClient<Sessions = S> + Send> {
    type Sessions = S;

    fn submit(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
    ) -> Result<(), &'static str> {
        (**self).submit(request, sessions)
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<Self::Sessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        (**self).cancel(key, sessions, intent)
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        (**self).modify(order, sessions, new_qty, new_price)
    }
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        (**self).modify_trigger(order, sessions, new_qty, new_price, new_trigger_price)
    }
    fn submit_batch(
        &mut self,
        requests: &[OrderRequest],
        sessions: &Arc<Self::Sessions>,
    ) -> Result<(), &'static str> {
        (**self).submit_batch(requests, sessions)
    }
    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<Self::Sessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        (**self).cancel_batch(keys, sessions, intent)
    }
    fn confirm(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<Self::Sessions>,
    ) -> Result<(), &'static str> {
        (**self).confirm(key, sessions)
    }
    fn begin_detach(&mut self) {
        (**self).begin_detach();
    }
    fn detach(&mut self) {
        (**self).detach();
    }
    fn poll_events(&mut self) -> Option<Event> {
        (**self).poll_events()
    }
    fn has_events(&self) -> bool {
        (**self).has_events()
    }
    fn submit_numbered(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        order: Option<crate::OrderCoreId>,
        symbol: vike_marketdata::Symbol,
    ) -> Result<(), &'static str> {
        (**self).submit_numbered(request, sessions, order, symbol)
    }
    fn submit_born(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        (**self).submit_born(request, sessions, order, symbol)
    }
    fn submit_born_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<Self::Sessions>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        (**self).submit_born_plain(request, sessions, order, symbol)
    }
    fn submit_born_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<Self::Sessions>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        (**self).submit_born_plain_reduce_only(request, sessions, order, symbol)
    }
    fn poll_numbered(&mut self) -> Option<crate::Polled> {
        (**self).poll_numbered()
    }
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<Self::Sessions>,
        order: Option<crate::OrderCoreId>,
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Result<(), &'static str> {
        (**self).cancel_numbered(key, sessions, order, intent, cause)
    }
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<Self::Sessions>,
        orders: &[Option<crate::OrderCoreId>],
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Result<(), &'static str> {
        (**self).cancel_batch_numbered(keys, sessions, orders, intent, cause)
    }
    fn modify_numbered(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        number: Option<crate::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        (**self).modify_numbered(order, sessions, number, new_qty, new_price)
    }
    fn modify_trigger_numbered(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<Self::Sessions>,
        number: Option<crate::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        (**self).modify_trigger_numbered(
            order,
            sessions,
            number,
            new_qty,
            new_price,
            new_trigger_price,
        )
    }
    fn mints_unique_trade_ids(&self) -> bool {
        (**self).mints_unique_trade_ids()
    }
    fn on_bar(&mut self, bar: &vike_marketdata::Bar) {
        (**self).on_bar(bar);
    }
    fn on_bar_sides(
        &mut self,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        (**self).on_bar_sides(bar, sides);
    }
    fn book_index(&self, symbol: vike_marketdata::Symbol) -> Option<usize> {
        (**self).book_index(symbol)
    }
    fn on_bar_sides_at(
        &mut self,
        book: usize,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        (**self).on_bar_sides_at(book, bar, sides);
    }
    fn on_contract_value(
        &mut self,
        symbol: vike_marketdata::Symbol,
        value: vike_model::ContractValue,
    ) {
        (**self).on_contract_value(symbol, value);
    }
    fn on_position(&mut self, symbol: vike_marketdata::Symbol, size: f64) {
        (**self).on_position(symbol, size);
    }
    fn on_lot(&mut self, symbol: vike_marketdata::Symbol, lot: f64) {
        (**self).on_lot(symbol, lot);
    }
    fn on_quote_rate(&mut self, symbol: vike_marketdata::Symbol, rate: f64) {
        (**self).on_quote_rate(symbol, rate);
    }
    // inline: built where a boxed engine is, not in this crate, where a new body can move how its hot code
    // compiles (F0 once measured `RiskGate::judged`; `crates/vike-core/CLAUDE.md`'s rule on codegen units)
    #[inline]
    fn rest_restored(
        &mut self,
        order: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        (**self).rest_restored(order, mark, last_fill_n)
    }
    fn on_tick_quote_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        bid: f64,
        ask: f64,
        timestamp: i64,
    ) {
        (**self).on_tick_quote_key(symbol, bid, ask, timestamp);
    }
    fn on_tick_trade_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        price: f64,
        size: f64,
        timestamp: i64,
    ) {
        (**self).on_tick_trade_key(symbol, price, size, timestamp);
    }
    fn takes_l2_books(&self) -> bool {
        (**self).takes_l2_books()
    }
    fn on_l2_book(&mut self, symbol: vike_marketdata::Symbol, book: &Arc<vike_marketdata::L2Book>) {
        (**self).on_l2_book(symbol, book);
    }
    fn wants_in_bar_facts(&self) -> bool {
        (**self).wants_in_bar_facts()
    }
    fn in_bar_facts(
        &mut self,
        symbol: vike_marketdata::Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        (**self).in_bar_facts(symbol, order, facts);
    }
    fn fill_at_close(&mut self, keys: &[OrderIdKey], bar_width_ms: i64) {
        (**self).fill_at_close(keys, bar_width_ms);
    }
    fn fill_at_close_numbered(&mut self, orders: &[crate::OrderCoreId], bar_width_ms: i64) {
        (**self).fill_at_close_numbered(orders, bar_width_ms);
    }
    fn fill_at_open(&mut self, keys: &[OrderIdKey]) {
        (**self).fill_at_open(keys);
    }
    fn hold_for_close(&mut self, hold: bool) {
        (**self).hold_for_close(hold);
    }
    fn bars_closed(&mut self, close_ms: i64) {
        (**self).bars_closed(close_ms);
    }
    fn moment_close(&mut self, close_ms: i64) {
        (**self).moment_close(close_ms);
    }
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        (**self).modify_semantics()
    }
    fn wire_id_for(&self, key: OrderIdKey, sessions: &Arc<Self::Sessions>) -> Option<OrderIdKey> {
        (**self).wire_id_for(key, sessions)
    }
    fn adopt_restored(&mut self, orders: &[RestoredOrder], sessions: &Arc<Self::Sessions>) {
        (**self).adopt_restored(orders, sessions);
    }
    fn share_order_sessions(&mut self, sessions: &Arc<Self::Sessions>) {
        (**self).share_order_sessions(sessions);
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
