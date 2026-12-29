//! The `impl` blocks of the lane SENDERS (the `runtime` feature): [`MarketSender`]'s latest-wins publish
//! and the [`BarSender`], [`TickSender`] and [`EventSender`] verbs venue adapters call. The types, the
//! conflation state and the two channel builders stay in the parent, so this file adds no codegen unit
//! (`crates/vike-execution/CLAUDE.md`'s "Layout").

use std::sync::atomic::Ordering;
use vike_marketdata::Bar;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::Event;
use vike_model::{InstrumentKey, SeriesKey};

use crate::execution_engine::{Engine, ExecutionClient};

use super::{
    AccountChange, BarSeed, BarSender, BarUpdate, BookUpdate, Command, CoreGone, DataDelayUpdate,
    EventSender, FlowUpdate, FundingRateUpdate, GatewayEvent, Ingest, MarketConflationState,
    MarketSender, MarketTick, MountReply, PerpMetricSeed, QuoteUpdate, SeriesLaneNo,
    StreamStatusUpdate, TickLaneNo, TickSender, TradeLinkUpdate, TradeUpdate, TradingStatusFact,
};

impl MarketSender {
    /// Latest-wins, WAIT-FREE publish — safe from tokio tasks AND plain threads (no
    /// blocking_send: tokio panics on blocking calls inside a runtime). Overwriting a
    /// pending tick for the same symbol is counted (`market_updates_dropped_conflated`). The marker
    /// rides `try_send`: if the ingest queue is momentarily full the marker is NOT lost —
    /// `marker_in_flight` stays false and the next publish (or the same symbol's next
    /// tick) retries it; ticks refresh continuously, so the slot can never go stale while
    /// the feed is alive.
    pub fn publish(&self, tick: MarketTick) {
        let mut st = self.inner.state.lock().unwrap();
        if st.slots.insert(tick.key, tick).is_some() {
            self.inner.drops.fetch_add(1, Ordering::Relaxed);
        }
        self.arm_marker(st);
    }

    /// Latest-wins CANDLE-CLOSE tick (a kline feed's last-price snapshot — closed or forming
    /// bar). Same wait-free marker protocol as [`MarketSender::publish`], but a separate slot map,
    /// so bar-close and real-mark ticks for one (venue, symbol) never conflate each other away
    /// (they fill different `PriceBoard` slots downstream).
    pub fn publish_bar_close(&self, tick: MarketTick) {
        let mut st = self.inner.state.lock().unwrap();
        if st.bar_close_slots.insert(tick.key, tick).is_some() {
            self.inner.drops.fetch_add(1, Ordering::Relaxed);
        }
        self.arm_marker(st);
    }

    /// Latest-wins TOP of book (`bid`, `ask`) of the instrument `key`: the throttled price of a symbol whose engine
    /// hears no tick of it ([`MarketConflationState::top_slots`]). Same wait-free marker protocol as
    /// [`MarketSender::publish`], its own slot map.
    pub fn publish_top(&self, key: InstrumentKey, bid: f64, ask: f64, timestamp: i64) {
        let mut st = self.inner.state.lock().unwrap();
        if st.top_slots.insert(key, (bid, ask, timestamp)).is_some() {
            self.inner.drops.fetch_add(1, Ordering::Relaxed);
        }
        self.arm_marker(st);
    }

    /// Latest-wins FORMING-bar update (intrabar tick of the still-open kline) of the series `key`. Same
    /// wait-free marker protocol as ticks; a bar CLOSE must use [`BarSender`] instead.
    pub fn publish_forming(&self, key: SeriesKey, bar: Bar) {
        let mut st = self.inner.state.lock().unwrap();
        if st.forming.insert(key, bar).is_some() {
            self.inner.drops.fetch_add(1, Ordering::Relaxed);
        }
        self.arm_marker(st);
    }

    fn arm_marker(&self, mut st: std::sync::MutexGuard<'_, MarketConflationState>) {
        if st.marker_in_flight {
            return; // core will drain the freshest values when it consumes the marker
        }
        if self.ingest.try_send(Ingest::Market).is_ok() {
            st.marker_in_flight = true;
        }
        // try_send Full/Closed: leave marker_in_flight false — retried on the next publish
    }
}

impl BarSender {
    /// `key`'s number on this lane, to stamp on each of its closed bars ([`BarUpdate::lane`]): ask once per series and
    /// keep it (a lock and an insert). Every clone of this sender answers the same.
    pub fn series_no(&self, key: SeriesKey) -> SeriesLaneNo {
        self.lanes.number(key)
    }

    /// Replace the whole series (REST warmup backfill). Blocking-lossless.
    pub fn seed(&self, seed: BarSeed) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::BarSeed(Box::new(seed))).map_err(|_| CoreGone)
    }

    /// Append a CLOSED bar. Blocking-lossless.
    pub fn close(&self, update: BarUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::BarClose(update)).map_err(|_| CoreGone)
    }

    /// The closed bars of one series its feed lost to a reconnect, oldest first ([`Ingest::BarFill`]), each folded
    /// late. Blocking-lossless, on the lane the series' closes take.
    pub fn fill(&self, fill: BarSeed) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::BarFill(Box::new(fill))).map_err(|_| CoreGone)
    }

    /// A perpetual's perp-metrics rows the host read again ([`Ingest::PerpMetricSeed`]), filed into the mount inputs
    /// that read them. Blocking-lossless.
    pub fn perp_metrics(&self, seed: PerpMetricSeed) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::PerpMetricSeed(Box::new(seed))).map_err(|_| CoreGone)
    }

    /// Append a CLOSED trade-count bar that closed at `close_ms` ([`Ingest::CountBarClose`]). Blocking-lossless.
    pub fn close_count(&self, update: BarUpdate, close_ms: i64) -> Result<(), CoreGone> {
        let msg = Ingest::CountBarClose { update: Box::new(update), close_ms };
        self.ingest.blocking_send(msg).map_err(|_| CoreGone)
    }

    /// Replace a TRADE-COUNT series with `seed`, each bar's close in `closes` ([`Ingest::CountBarSeed`]).
    /// Blocking-lossless.
    pub fn seed_count(&self, seed: BarSeed, closes: Vec<i64>) -> Result<(), CoreGone> {
        let msg = Ingest::CountBarSeed { seed: Box::new(seed), closes };
        self.ingest.blocking_send(msg).map_err(|_| CoreGone)
    }
}

impl TickSender {
    /// `key`'s number on this lane, to stamp on each of its quotes, trades and books ([`QuoteUpdate::lane`]): ask once
    /// per pair and keep it (a lock and an insert). Every clone of this sender answers the same.
    pub fn pair_no(&self, key: InstrumentKey) -> TickLaneNo {
        self.lanes.number(key)
    }

    /// Whether nothing on this lane's core reads `key`'s L2 books ([`super::TickLanes::book_unheard`]): a producer that
    /// folds a book for the core alone keeps it rather than send it ([`Self::book`]).
    pub fn book_unheard(&self, key: InstrumentKey) -> bool {
        self.lanes.book_unheard(key)
    }

    /// Blocking-lossless quote update.
    pub fn quote(&self, update: QuoteUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::Quote(update)).map_err(|_| CoreGone)
    }

    /// Blocking-lossless trade update.
    pub fn trade(&self, update: TradeUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::Trade(update)).map_err(|_| CoreGone)
    }

    /// Blocking-lossless L2 book update. The book rides behind an `Arc` — a pump keeping ONE
    /// standing book sends `Arc::clone(&book)` (a refcount bump) and mutates through
    /// `Arc::make_mut`; see [`BookUpdate`] for why.
    pub fn book(&self, update: BookUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::Book(Box::new(update))).map_err(|_| CoreGone)
    }

    /// Feed-health status CHANGE, sent ONLY on a `StreamStatus` transition (disconnect/stale/
    /// recover), so a lossless send costs nothing steady-state. Delivered to the mounted
    /// strategy's `on_feed_status` hook.
    pub fn stream_status(&self, update: StreamStatusUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::StreamStatus(Box::new(update))).map_err(|_| CoreGone)
    }

    /// Per-side FLOW-TOXICITY update, sent at toxicity cadence, NOT per market message. Delivered
    /// to the mounted strategy's `on_flow_toxicity` hook. The twin of [`TickSender::stream_status`].
    pub fn flow(&self, update: FlowUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::Flow(Box::new(update))).map_err(|_| CoreGone)
    }

    /// A stream's delay-label CHANGE (decision 0140), sent only when the label is first known and
    /// when it changes, so a lossless send costs nothing steady-state. The core files it per mount
    /// and in the submit path's stamp table. The twin of [`TickSender::stream_status`].
    pub fn data_delay(&self, update: DataDelayUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::DataDelay(Box::new(update))).map_err(|_| CoreGone)
    }

    /// A venue's public funding rate ([`Ingest::FundingRate`]), at the venue's cadence (about a
    /// second per perpetual): the core books a PAPER engine's funding from it.
    pub fn funding_rate(&self, update: FundingRateUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::FundingRate(Box::new(update))).map_err(|_| CoreGone)
    }
}

impl EventSender {
    /// This lane, scoped to ONE venue ACCOUNT: the returned handle stamps `route_key` onto every
    /// account-wide payload it carries (see `stamp`), so `vike_core`'s `route_event` can
    /// fold it into that account's own engine.
    ///
    /// ⚠ **A venue's DEFAULT account stamps NOTHING** — the byte-identity argument, not an
    /// optimisation. Its key's word is the bare venue id, so the default account (every account on a
    /// single-account box) produces `route_key: None` on the payload, which `skip_serializing_if` omits: a
    /// box with no `[accounts]` table writes the journal bytes it always did, and the mount can call this
    /// unconditionally. Decided by the typed key's label
    /// ([`vike_model::accounts::account_keys::AccountRef::is_default`]), never by text: one mount's lane
    /// carries one venue's frames, so the default account's key is always the payload's own venue.
    ///
    /// Off the fold thread: this runs on the venue adapter's thread/task, on the way IN to the
    /// ingest channel.
    pub fn routed(&self, route_key: AccountRef) -> EventSender {
        EventSender {
            ingest: self.ingest.clone(),
            route_key: Some(route_key),
            sessions: self.sessions.clone(),
            lost_unread: std::sync::Arc::clone(&self.lost_unread),
        }
    }

    /// Stamp [`Self::route_key`] onto an account-wide payload that carries no other routing handle.
    ///
    /// **THE THREE venue-tagged payloads with no order-client-id**: [`Event::AccountState`],
    /// [`Event::Funding`] and [`Event::PositionLiquidated`]. [`Event::Fill`] is deliberately NOT
    /// here — it names its order, which `vike_core`'s `route_event` resolves exactly through its
    /// submit-time `order_client_id_venue` map; stamping it would add a redundant key to the one wire shape
    /// the frozen parity fixtures pin.
    ///
    /// ⚠ **The symbol does NOT disambiguate two accounts**: two accounts on one instrument is an
    /// ordinary SPREAD (the point of the mount `account` field). Funding and liquidation carry no
    /// order client id, so unstamped on a shared symbol they fall to the venue's DEFAULT engine: a labelled
    /// account's funding debit lands on the default account's balance, and its liquidation CLOSES
    /// the default account's position.
    ///
    /// ⚠ **`&mut`, not by-value, for the LATENCY GATE.** `blocking_send` sits inside the measured
    /// core hop (`crates/vike-core/tests/runtime_latency.rs` feeds `Ingest::Event(Event::Fill)`
    /// through exactly this call); a by-value signature would put a move of the largest enum
    /// variant on that path. With `&mut`, an unstamped payload costs one discriminant test.
    #[inline]
    fn stamp(&self, event: &mut Event) {
        // ONE `Option` test guards all three arms (every payload on a single-account box has
        // `route_key: None`); a default account's key says nothing ([`Self::routed`]).
        let Some(key) = self.route_key.filter(|key| !key.is_default()) else { return };
        // `is_none`: the stamp answers "nobody said", never overrides a producer that named an
        // account, and is idempotent under a re-send. The match SELECTS the slot and the rule is
        // applied once below, not copied per arm.
        let slot: Option<&mut Option<AccountRef>> = match event {
            Event::AccountState(a) => Some(&mut a.route_key),
            Event::Funding(f) => Some(&mut f.route_key),
            Event::PositionLiquidated(p) => Some(&mut p.route_key),
            Event::Fill(_)
            | Event::OrderSubmitted(_)
            | Event::OrderAccepted(_)
            | Event::OrderRejected(_)
            | Event::OrderDenied(_)
            | Event::OrderTriggered(_)
            | Event::OrderPartiallyFilled(_)
            | Event::OrderFilled(_)
            | Event::OrderCanceled(_)
            | Event::OrderExpired(_)
            | Event::OrderLiquidated(_)
            | Event::OrderModified(_)
            | Event::PositionOpened(_)
            | Event::PositionChanged(_)
            | Event::PositionClosed(_)
            | Event::OrderCancelRejected(_)
            | Event::OrderModifyRejected(_)
            // names its order like a fill (routed by its order client id), so it carries no key to stamp
            | Event::CommissionCorrection(_)
            | Event::OrderResized(_) => None,
        };
        if let Some(slot) = slot
            && slot.is_none()
        {
            *slot = Some(key);
        }
    }

    /// Async lossless send (venue WS tasks) — back-pressures the task, never drops.
    pub async fn send(&self, mut event: Event) -> Result<(), CoreGone> {
        self.stamp(&mut event);
        self.ingest.send(Ingest::Event(event)).await.map_err(|_| CoreGone)
    }

    /// Blocking lossless send (non-async producers, tests).
    pub fn blocking_send(&self, mut event: Event) -> Result<(), CoreGone> {
        self.stamp(&mut event);
        self.ingest.blocking_send(Ingest::Event(event)).map_err(|_| CoreGone)
    }

    /// Blocking lossless send of an event that arrived over a gateway's trade link, with its ring
    /// position ([`Ingest::GatewayEvent`]): the twin of [`Self::blocking_send`] for the remote
    /// execution client's reader (and the forwarder that relays it to the core). The same
    /// [`Self::route_key`] stamp applies to the payload, so a labelled account's account-wide
    /// event reaches its own engine whichever door it came through; `gw.route_key` is the ring's
    /// account and is NOT touched here (see [`GatewayEvent::route_key`]). The event already names its order by its key
    /// in the core's table ([`Self::sessions`]): its sender put it there.
    pub fn blocking_send_gateway(&self, mut gw: GatewayEvent) -> Result<(), CoreGone> {
        self.stamp(&mut gw.event);
        self.ingest.blocking_send(Ingest::GatewayEvent(Box::new(gw))).map_err(|_| CoreGone)
    }

    /// Blocking lossless disclosure that an account's trade link went down or came back
    /// ([`Ingest::TradeLink`]). Sent ONLY on a transition, so it costs nothing steady-state. The
    /// payload names its account itself ([`TradeLinkUpdate::route_key`]); this handle's own
    /// [`Self::route_key`] is not consulted.
    pub fn execution_link(&self, update: TradeLinkUpdate) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::TradeLink(Box::new(update))).map_err(|_| CoreGone)
    }

    /// Blocking lossless hand-over of one trading-status fact ([`Ingest::TradingStatusFact`]), sent on a
    /// transition only, like [`Self::execution_link`].
    pub fn trading_status_fact(&self, fact: TradingStatusFact) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::TradingStatusFact(fact)).map_err(|_| CoreGone)
    }

    /// Blocking lossless hand-over of a started account's ENGINE to the running core
    /// ([`Ingest::Accounts`], decision 0169). `Ok` means the message is QUEUED: every message sent
    /// on this lane after it folds after it (one FIFO), which is the order a caller relies on to
    /// release the new account's own event lane only after this returns. Cold path, once per account.
    pub fn add_account_engine<C: ExecutionClient + Send + 'static>(
        &self,
        seed: f64,
        engine: Engine<C>,
    ) -> Result<(), CoreGone> {
        self.add_account_engine_with_facts(seed, engine, Vec::new())
    }

    /// [`Self::add_account_engine`] with the account's trading-status `facts` from its start, folded in the same
    /// message as the append ([`AccountChange::AddEngine`]'s `facts`).
    pub fn add_account_engine_with_facts<C: ExecutionClient + Send + 'static>(
        &self,
        seed: f64,
        engine: Engine<C>,
        facts: Vec<TradingStatusFact>,
    ) -> Result<(), CoreGone> {
        self.ingest
            .blocking_send(Ingest::Accounts(Box::new(AccountChange::AddEngine {
                seed,
                engine: Box::new(engine),
                facts,
            })))
            .map_err(|_| CoreGone)
    }

    /// Blocking lossless hand-over of the strategy mounts the boot deactivated for an account that has just
    /// started ([`AccountChange::AddMounts`]): `mounts` is a `Vec<vike_core::Mount>`. Sent after that account's
    /// [`Self::add_account_engine`], so it folds after the engine exists. Cold path, once per such start.
    pub fn add_account_mounts(
        &self,
        mounts: Box<dyn std::any::Any + Send>,
    ) -> Result<(), CoreGone> {
        self.ingest
            .blocking_send(Ingest::Accounts(Box::new(AccountChange::AddMounts { mounts })))
            .map_err(|_| CoreGone)
    }

    /// Blocking lossless request that the running core STOP an account, phase one
    /// ([`AccountChange::StopEngine`], decision 0169, slice S2). `Ok` means the message is QUEUED behind
    /// everything already sent on this lane. Cold path, once per stop.
    pub fn stop_account_engine(
        &self,
        not_running: crate::read_model::ArmingNotRunningView,
    ) -> Result<(), CoreGone> {
        self.ingest
            .blocking_send(Ingest::Accounts(Box::new(AccountChange::StopEngine { not_running })))
            .map_err(|_| CoreGone)
    }

    /// Blocking lossless [`Command::HoldAccount`] on this lane: hold ONE account's engine `Reducing`, or
    /// release it. `Ok` means the message is QUEUED behind everything already sent on this lane, journaled
    /// like any command. The account watcher's door (a lane twin kept up only to be closed, so a mount on
    /// it cannot open exposure). Cold path, once per edge.
    pub fn hold_account(&self, route_key: AccountRef, hold: bool) -> Result<(), CoreGone> {
        self.ingest
            .blocking_send(Ingest::Command(Command::HoldAccount { route_key, hold }))
            .map_err(|_| CoreGone)
    }

    /// Blocking lossless request that the running core begin the detach of a stopped account's client, phase
    /// two of the stop ([`AccountChange::DetachEngine`]). Cold path, once per stop.
    pub fn detach_account_engine(&self, route_key: AccountRef) -> Result<(), CoreGone> {
        self.ingest
            .blocking_send(Ingest::Accounts(Box::new(AccountChange::DetachEngine { route_key })))
            .map_err(|_| CoreGone)
    }

    /// Blocking lossless [`AccountChange::PriceSource`]: `venue`'s price-only feed now dials `tier`'s network. Cold
    /// path, once per move of a feed.
    pub fn set_price_source(
        &self,
        venue: vike_model::Venue,
        tier: vike_model::AccountTier,
    ) -> Result<(), CoreGone> {
        self.ingest
            .blocking_send(Ingest::Accounts(Box::new(AccountChange::PriceSource { venue, tier })))
            .map_err(|_| CoreGone)
    }

    /// Blocking lossless [`Ingest::MountReply`]: a sandboxed strategy's answer to one hook, queued behind
    /// everything already sent on this lane. Sent by a mount's supervisor thread, never the fold's.
    pub fn mount_reply(&self, reply: MountReply) -> Result<(), CoreGone> {
        self.ingest.blocking_send(Ingest::MountReply(Box::new(reply))).map_err(|_| CoreGone)
    }
}
