//! COLD: venue-event ingest past the backtest path: the route of a live venue event to its engine (`route_event_by`),
//! the market slot (`drain_market`), the pump of a core that journals or reports (`pump_published`), a pump inside a
//! lent lowering or the primary's fill scope, a trade print's and an L2 book's paper books, the close fills of a
//! `fill = "close"` mount (`fill_held_closes`), the contingency book's held work, a born order folded step by step
//! (`fold_born_general`), and a panic's lost answers. The
//! role's contract: `crates/vike-core/src/runtime/ingest.rs`; the backtest path:
//! `crates/vike-core/src/runtime/hot/ingest.rs`.

use crate::runtime::hot::ingest::made_in;
#[cfg(test)]
use crate::runtime::hot::ingest::panic_if_asked;
use crate::runtime::ingest::{Born, InFlight};

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Publish one event to the engine at `index` through the bus.
    ///
    /// How often: once per event published through the bus outside an in-place fold (`publish_to_numbered`'s other
    /// path): an execution report's, a denied leg's.
    pub(crate) fn publish_to(
        &mut self,
        index: usize,
        event: Event,
    ) -> vike_execution::EventBusFold {
        if index == 0 {
            self.hot.bus.publish(event, &mut self.hot.engine)
        } else {
            self.hot.bus.publish(event, &mut self.hot.extra_engines[index - 1].1)
        }
    }

    /// [`Self::publish_to`] of an event about the order the core numbered `order`: on a bus that would fold it at once
    /// and drop it (a history core's, `EventBus::folds_in_place`), folded where it lies by that number
    /// (`vike_execution::Engine::fold_numbered`), as [`Self::fold_own_book_in_place`] folds a book's event, so its
    /// name is not asked (plan D's N2); everywhere else, and for an `OrderCancelRejected` (which the bus keeps for the
    /// core's record of the cancel), the bus as ever. The event is LENT in the slot its caller holds it in: the bus
    /// takes it out of the slot, an in-place fold drops it there, so it is not moved to be handed down.
    ///
    /// How often: once per execution report's event (`publish_reported`) and per denied leg of an order list
    /// (`deny_legs_as_parts`).
    pub(crate) fn publish_to_numbered(
        &mut self,
        index: usize,
        event: &mut Option<Event>,
        order: Option<vike_execution::OrderCoreId>,
    ) -> vike_execution::EventBusFold {
        if order.is_none()
            || !self.hot.bus.folds_in_place()
            || matches!(event, Some(Event::OrderCancelRejected(_)))
        {
            return match event.take() {
                Some(event) => self.publish_to(index, event),
                None => vike_execution::EventBusFold::Dropped,
            };
        }
        let engine = match index {
            0 => &mut self.hot.engine,
            i => &mut self.hot.extra_engines[i - 1].1,
        };
        let folding = InFlight { bus: &mut self.hot.bus, event };
        let fold = match &folding.event {
            Some(event) => engine.fold_numbered(event, order),
            None => vike_execution::EventBusFold::Dropped,
        };
        drop(folding.event.take());
        fold
    }

    /// Route an inbound venue event: venue-tagged payloads by venue, order-lifecycle
    /// replies via the order client id map, everything else (and every lifecycle miss) to the primary —
    /// exactly today's behavior when every venue runs its default account. A venue-tagged
    /// payload of a venue that runs none is never given to the primary (see
    /// [`Self::route_event_via`]).
    ///
    /// The venue-tagged arms ask the venue's DEFAULT account ([`Self::engine_index_for_sole_account_of`],
    /// the venue typed), which is correct while every engine's route key IS its canonical venue. The
    /// order client id arm below is the shape that already survives a second account without a wire
    /// change: the order's engine row (`OrderFacts::row`, read through [`Self::engine_of_order_key`]),
    /// resolved at SUBMIT time when the engine was unambiguous, so an order-lifecycle reply needs nothing
    /// on the payload to find its engine.
    ///
    /// A venue-tagged payload reaches that row only through the two-account branch below,
    /// which closes the gap with the THREE answers a payload can carry, in order of exactness:
    ///
    /// 1. its own stamped route key ([`event_route_key`] — [`Event::AccountState`],
    ///    [`Event::Funding`] and [`Event::PositionLiquidated`]: every venue-tagged payload with no
    ///    ORDER-CLIENT-ID, which is that function's membership rule);
    /// 2. its ORDER-CLIENT-ID ([`Event::order_client_id`], which answers for [`Event::Fill`] for exactly this reason),
    ///    resolved through its engine row — exact for every order this process placed;
    /// 3. its symbol ([`event_symbol`]), and ONLY when exactly one engine of the venue claims it.
    ///
    /// ⚠ Funding and liquidations DO carry a symbol, yet they are stamped: on a shared symbol step 3
    /// cannot place them ([`event_route_key`]'s own doc says what that cost). The membership rule lives
    /// there, so this list must never restate it as a narrower one.
    ///
    /// ⚠ The symbol is the LAST resort: two active accounts of one venue on one instrument is an ordinary
    /// spread (`vike_config::venue_accounts`), so [`Self::engine_index_for_venue_symbol`] answers `None`
    /// on ambiguity rather than taking the first match. That function's own doc carries the one
    /// residual this leaves (a FOREIGN fill on a shared symbol).
    ///
    /// This is [`Self::route_event_via`] for an event with NO ring behind it, which only a test asks since every
    /// door of the core routes by key or through `route_event_via`.
    ///
    /// How often: test builds only: a test's door to `route_event_via`.
    #[cfg(test)]
    pub(crate) fn route_event(&self, event: &Event) -> Option<usize> {
        self.route_event_via(event, None)
    }

    /// [`Self::route_event`] for an event that may have come out of one gateway's ring
    /// (`Ingest::GatewayEvent`), whose `ring` is that ring's account, typed as an engine's `route_key` is.
    ///
    /// ⚠ The ring is a FOURTH answer, for `Event::Fill` only, sitting between the order client id (rung 2) and
    /// the symbol (rung 3): a FOREIGN fill (a manual trade, no order client id of ours) is the one payload no
    /// other rung can attribute exactly, and the ring it arrived on names its account. The ring's own
    /// engine takes it, and drops it when it does not trade the symbol; by the symbol, a manual fill in
    /// the LIVE hyperliquid ring on a symbol only the TESTNET engine claims would fold into the testnet
    /// book (and the reverse). A ring that names no mounted engine of the fill's venue falls through to
    /// the symbol; the order client id rung stays first, so a fill of an order this process placed
    /// routes by its order.
    ///
    /// The boot refold (`crates/vike-core/src/replay/refold.rs`) replays a gateway event as the
    /// plain event on a base of engines the venue alone tells apart, where it needs no ring: its
    /// core is never `multi_account` and this rung is never reached there. On a base holding a
    /// labelled engine or two engines of one venue it replays the gateway event itself, so the ring
    /// reaches this rung exactly as it did live.
    ///
    /// ⚠ **`None` also means FOREIGN VENUE, and the answer is never an engine of another exchange.**
    /// A venue-tagged payload whose venue runs no DEFAULT account here (every account of it
    /// labelled, or none at all) is answered by [`Self::route_venue_without_default`], on a
    /// single-account node as on a multi-account one: its stamped key, order client id or ring, else the
    /// venue's only live engine, else `None`.
    ///
    /// How often: never on a history core (`CoreStepper`); once per live venue event (`fold_venue_event`).
    pub(crate) fn route_event_via(&self, event: &Event, ring: Option<AccountRef>) -> Option<usize> {
        self.route_event_by(event, event.order_client_id().copied(), ring)
    }

    /// **A keyed answer's engine and its order's number there** (decision 0317, the `Ingest::GatewayEvent` arm):
    /// [`Self::route_event_by`] by the key, then the registry of the engine it routes to numbers the order (`None`: no
    /// order of ours there). The core thread reads no name of it.
    ///
    /// How often: never on a history core (`CoreStepper`); once per keyed gateway event (`fold_venue_event`).
    pub(crate) fn route_keyed(
        &self,
        event: &Event,
        key: OrderIdKey,
        ring: Option<AccountRef>,
    ) -> (Option<usize>, Option<OrderCoreId>) {
        let routed = self.route_event_by(event, Some(key), ring);
        (routed, routed.and_then(|i| self.number_on_key(i, key)))
    }

    /// [`Self::route_event_via`] with the event's order named by its key `order` (decision 0317), so the rungs that
    /// read the order ask the registries by key and the core thread parses nothing.
    ///
    /// How often: never on a history core (`CoreStepper`); once per live venue event (`route_event_via`,
    /// `route_keyed`).
    pub(crate) fn route_event_by(
        &self,
        event: &Event,
        order: Option<OrderIdKey>,
        ring: Option<AccountRef>,
    ) -> Option<usize> {
        // The payload's venue, typed: the default-account lookup below compares it with each engine's own, so no
        // venue text is read on the fold.
        let venue = match event {
            Event::Fill(f) => Some(f.venue),
            Event::CommissionCorrection(f) => Some(f.venue),
            Event::AccountState(a) => Some(a.venue),
            Event::Funding(f) => Some(f.venue),
            Event::PositionLiquidated(p) => Some(p.venue),
            Event::OrderSubmitted(_)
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
            | Event::OrderResized(_) => None,
        };
        if let Some(venue) = venue {
            // ⚠ TWO ACCOUNTS OF ONE EXCHANGE: the venue lookup below resolves the venue's DEFAULT
            // account, and a second account's route key is `venue#LABEL`, so every
            // venue-tagged payload of BOTH accounts would fold into the default account's book —
            // the exact defect `Engine::route_key`'s own doc names as the reason the field
            // exists. The wire cannot help: a `FillEvent` labelled `"binance"` says nothing about
            // WHICH binance account it belongs to.
            //
            // The symbol is no exact account key: two ACTIVE accounts of one venue on one
            // instrument is an ordinary spread. So it is the last resort rather than the answer:
            //
            //   1. the payload's own stamped route key — `AccountState`, `Funding` and
            //      `PositionLiquidated`, i.e. EVERY payload with no order client id, all stamped by the mount;
            //   2. its ORDER-CLIENT-ID, resolved through its engine row (`engine_of_order_key`) — recorded at
            //      SUBMIT, when the engine was unambiguous. `Event::Fill` carries one, and this is exact with
            //      nothing added to any wire, which is why it is preferred over the symbol rather
            //      than added beside it;
            //   3. the symbol, and only when EXACTLY ONE engine of the venue claims it
            //      (`engine_index_for_venue_symbol` answers `None` on ambiguity).
            //
            // Guarded by `RARE_MULTI_ACCOUNT`: a single-account process pays one predictable compare.
            if self.rare & RARE_MULTI_ACCOUNT != 0 {
                // THE PAYLOAD'S OWN ANSWER, consulted first because it is the only EXACT one that
                // needs no rule held elsewhere to stay sound. `AccountState` is the one venue-tagged
                // payload with no symbol — an account-wide balance snapshot — so without its key a
                // second account's balances would fold into the default account's book.
                //
                // The key is stamped by the MOUNT (`vike_tradehub_core::account_event_sender`), not by a
                // bridge: a venue adapter holds one credential set and cannot name an account. A
                // key that names no mounted engine falls through to the symbol/venue lookup rather
                // than being dropped here — the same unknown-key affordance
                // `engine_index_for_route_key` has everywhere else.
                //
                // ⚠ It covers `Funding` and `PositionLiquidated` as well as `AccountState`, and
                // that is the whole of what makes step 3 a genuine last resort rather than the
                // ONLY answer for two of the three order-client-id-less payloads. See `event_route_key`.
                if let Some(key) = event_route_key(event)
                    && let Some(i) = self.engine_index_for_route_key(key)
                {
                    return Some(i);
                }
                // THE ORDER'S OWN ANSWER. Its engine row (`OrderFacts::row`) maps an order to a routing INDEX,
                // recorded at SUBMIT time when the engine was unambiguous, so a venue-tagged
                // payload naming one of OUR orders needs nothing on the wire to find its engine.
                // `Event::Fill` is the payload that carries an order client id, and it is the one whose
                // misrouting moves a position into the wrong book.
                // One id on two accounts' engines names neither by its text: the engine of the ring it came
                // out of does.
                if let Some(o) = order
                    && let Some(i) =
                        self.engine_of_order_key(o).or_else(|| self.engine_of_key_in_ring(o, ring))
                {
                    return Some(i);
                }
                // THE RING'S OWN ANSWER (see `route_event_via`): the account whose ring delivered
                // this FOREIGN fill, asked before the symbol because a symbol two accounts' venues
                // share says nothing about which of them traded. The venue guard keeps a ring of
                // another exchange from claiming it.
                if let Some(key) = ring
                    && matches!(event, Event::Fill(_))
                    && let Some(i) = self.engine_index_for_route_key(key)
                    && self.engine(i).venue == venue
                {
                    return Some(i);
                }
                if let Some(symbol) = event_symbol(event)
                    && let Some(i) = self.engine_index_for_venue_symbol(venue, symbol)
                {
                    return Some(i);
                }
                // **THE LAST RUNG, AND THE ONLY PAYLOAD IT REFUSES TO FOLD.**
                //
                // A `Fill` that has fallen through all three rungs on a venue this process runs
                // SEVERAL accounts of is, by construction, a fill naming no order this process
                // placed (`engine_of_order_key` answers for every one), on an instrument two of this venue's
                // accounts both trade. It is a FOREIGN fill, and
                // [`Self::engine_index_for_venue_symbol`]'s own doc already declared it and already
                // assigned it — *"that is reconcile's territory, not this lane's"*. Folding it into
                // the venue's DEFAULT account writes a position and a realized PnL into a book that
                // never traded it, which is worse than reporting it unattributed.
                //
                // ⚠ **A FILL, AND ONLY A FILL — the other three venue-tagged payloads keep the
                // venue default, and dropping them here would be a catastrophic regression rather
                // than a safety fix.** `vike_execution::EventSender::stamp` stamps the route key onto
                // exactly `AccountState`, `Funding` and `PositionLiquidated` for every non-default
                // account, and stamps NOTHING when the key equals the payload's venue — which is
                // the default account's key by construction. So for those three an UNSTAMPED
                // payload reaching this rung IS the default account's, exactly, and refusing it
                // would stop the default account's balances, funding debits and liquidations from
                // folding at all on any multi-account venue. `Fill` is deliberately outside that
                // stamp (its order client id is the exact handle), so it is the one payload whose arrival here
                // says nothing about which account it belongs to.
                //
                // Guarded by `RARE_MULTI_ACCOUNT` and then by the per-venue count, so a
                // single-account process — and a multi-account process's OTHER venues — keep the
                // venue default below.
                // A commission ADJUSTMENT of such a fill is the same case: its order client id is one this process
                // never placed, so nothing says which account folded the fill. The engine would drop
                // it for want of the fill anyway (`CommissionFold::UnknownFill`); refusing it here says so.
                if matches!(event, Event::Fill(_) | Event::CommissionCorrection(_))
                    && self.accounts_of_venue(venue) > 1
                {
                    return None;
                }
            }
            // The venue's DEFAULT account, if one runs: its route key IS the bare venue, so the engine
            // is of the payload's venue by construction. Only a venue with no default account gets
            // past this lookup, to its own engines alone, never to engine 0 of whichever exchange that is.
            return self
                .engine_index_for_sole_account_of(venue)
                .or_else(|| self.route_venue_without_default(event, order, venue, ring));
        }
        if let Some(o) = order {
            if let Some(i) =
                self.engine_of_order_key(o).or_else(|| self.engine_of_key_in_ring(o, ring))
            {
                return Some(i);
            }
            // two accounts' orders under one id and no ring naming one of them: neither is this event's
            if !self.hot.extra_engines.is_empty() && self.engines_holding_key(o).nth(1).is_some() {
                return None;
            }
        }
        Some(0)
    }

    /// **A venue-tagged payload of a venue that has NO default account here** — the accounts it runs
    /// are all labelled (`bybit#DEMO`), or it runs none. The answer is an engine of the payload's OWN
    /// venue or `None` (FOREIGN: the `dispatch` fold logs it as UNATTRIBUTED and folds it nowhere); it is
    /// never "engine 0", which is some other exchange's whenever this venue's engine is not the
    /// first. A bybit fill handed to a binance engine is refused by `Account::apply_fill`'s venue
    /// check, so nothing folds it; an UNSTAMPED funding payment or liquidation would be booked into
    /// the wrong exchange's book (the engine has no venue check there), and a STAMPED one dropped by
    /// the engine's own key check, so a labelled-only venue would lose all of its funding,
    /// liquidations and balances.
    ///
    /// The handles a payload can carry, in the order [`Self::route_event_via`] asks them on a
    /// multi-account node:
    ///
    /// 1. its stamped route key (`AccountState`, `Funding`, `PositionLiquidated`). A stamped payload
    ///    says which account it belongs to, so the key is the whole answer: an engine of `v`, or
    ///    `None` when the key names none (nothing below may give it to another account);
    /// 2. its order client id through its engine row (`OrderFacts::row`, which a labelled account's order always
    ///    gets, [`Self::order_client_id_row_needed`]). It is not filtered by a stopped engine: a late fill of a
    ///    stopped account's own order follows its order client id to that engine;
    /// 3. for a fill, the gateway ring it arrived on, a stopped engine included. A ring that names a
    ///    DIFFERENT account of `v` (this core runs no engine for it) says the fill is that account's,
    ///    so it is `None` and nothing below may book it into the venue's only engine;
    /// 4. **the venue's ONLY live engine**, for an event that names nothing. An unlabelled event that
    ///    no handle resolved can belong to one account only when the venue has exactly one, so that
    ///    account takes it: it is no guess. With none, or with several (nothing says which), it
    ///    stays `None`. A STOPPED account (decision 0169) is no account of the exchange here, as in
    ///    [`Self::accounts_of_venue`].
    ///
    /// Each answer must itself be an engine of `v`, so a key or ring of another exchange claims
    /// nothing.
    ///
    /// `#[cold]` and out of line: the engine lookup above finds a default account on every node the
    /// latency gate measures, so none of this is on the fold's path, and a multi-account node asked
    /// the same questions before it got here (the repeat is the price of one body for both).
    ///
    /// How often: never on a history core (`CoreStepper`); once per venue-tagged payload of a venue with no default
    /// account here.
    #[cold]
    #[inline(never)]
    fn route_venue_without_default(
        &self,
        event: &Event,
        order: Option<OrderIdKey>,
        v: vike_model::Venue,
        ring: Option<AccountRef>,
    ) -> Option<usize> {
        let of_venue = |i: usize| self.engine(i).venue == v;
        if let Some(key) = event_route_key(event) {
            return self.engine_index_for_route_key(key).filter(|&i| of_venue(i));
        }
        if let Some(o) = order
            && let Some(i) =
                self.engine_of_order_key(o).or_else(|| self.engine_of_key_in_ring(o, ring))
            && of_venue(i)
        {
            return Some(i);
        }
        if matches!(event, Event::Fill(_))
            && let Some(key) = ring
            && let Some(i) = self.engine_index_for_route_key(key)
            && of_venue(i)
        {
            return Some(i);
        }
        // The ring names an account of THIS venue that no engine here runs: the key's venue says so.
        if matches!(event, Event::Fill(_))
            && let Some(key) = ring
            && key.venue == v
        {
            return None;
        }
        let mut only = None;
        for i in 0..=self.hot.extra_engines.len() {
            if of_venue(i) && !self.is_retired(i) {
                if only.is_some() {
                    return None;
                }
                only = Some(i);
            }
        }
        only
    }

    /// Drain every conflated slot (bar closes, per-symbol freshest ticks and tops, freshest forming bars) and clear the
    /// marker so the next publish re-arms it. One marker can carry many symbols' updates.
    ///
    /// How often: never on a history core (`CoreStepper`); once per `Ingest::Market` (one a burst of the mark lane),
    /// and once at teardown.
    pub(crate) fn drain_market(&mut self) {
        let (bar_close_ticks, ticks, tops, forming) = {
            let mut st = self.hot.market.state.lock().unwrap();
            st.marker_in_flight = false;
            (
                st.bar_close_slots.drain(..).map(|(_, t)| t).collect::<Vec<_>>(),
                st.slots.drain(..).map(|(_, t)| t).collect::<Vec<_>>(),
                st.top_slots.drain(..).collect::<Vec<_>>(),
                st.forming.drain(..).collect::<Vec<_>>(),
            )
        };
        // ONE PRICE CONCEPT IN THE ACCOUNT MARK. The `PriceBoard` keeps a candle close and a
        // venue mark in DIFFERENT slots, so the resolver sees each under its true source — but the
        // account mark is a single untagged scalar `LiveBroker.price`'s hooks and the published marks
        // read, so it must not alternate between concepts at whatever cadence the feeds interleave. The
        // precedence law lives in `MarkSource` (`Account::set_mark_from`, and at read `Account::mark_over`) —
        // not here — precisely so no lane can route around it; this arm just names the concept it carries
        // through its engine door. Board slots are unconditional: they are source-tagged.
        let now = self.hot.engine.now_ms;
        // Whether a mark or a top below left the core clean: the conflation counter it published may have moved since.
        let mut unpriced = false;
        // Each price goes to `account_of`'s engine (the venue's default account, else its first running account that
        // takes the symbol), never to engine 0 for a venue with no default: that is another exchange's (decision 0190).
        for t in bar_close_ticks {
            if let Some(i) = self.account_of(t.key) {
                let engine = if i == 0 {
                    &mut self.hot.engine
                } else {
                    &mut self.hot.extra_engines[i - 1].1
                };
                // the bar close's one door (`Engine::write_bar_close`), keeping no indices; the tick's instrument was
                // typed where it entered the lane (`vike_execution::MarketTick`), so nothing is read here
                engine.write_bar_close(t.key, &mut Default::default(), t.price, t.timestamp, now);
            }
            self.mirror_venue_price(t.key, t.price, MarkSource::BarClose, now, Some(t.timestamp));
            self.hot.dirty = true;
        }
        for t in ticks {
            // the tick's instrument was typed where it entered the lane (`vike_execution::MarketTick`)
            let (key, venue) = (t.key, t.key.venue);
            if let Some(i) = self.account_of(key) {
                let engine = if i == 0 {
                    &mut self.hot.engine
                } else {
                    &mut self.hot.extra_engines[i - 1].1
                };
                engine.write_venue_mark(key, t.price, MarkSource::VenueMark, now);
                // a cell made: the valuation table catches up (`Engine::sync_valuation_slots`' list of writers)
                if engine.price_board.set_mark(key, t.price, t.timestamp) {
                    engine.sync_valuation_slots();
                }
            }
            self.mirror_venue_price(key, t.price, MarkSource::VenueMark, now, Some(t.timestamp));
            // the prices moved only for a pair whose price moves a published figure (`cold/tick_rows.rs`' `PricedPairs`)
            let priced = self.prices_a_figure(key);
            self.hot.prices_moved |= priced;
            unpriced |= !priced;
            // Cross-symbol underlying-mark routing: a drained venue mark is ALSO the
            // underlying-spot feed for any maker mounted on a DIFFERENT (e.g. PM token) symbol that
            // declares THIS (venue, symbol) as its `underlying_symbol`. Early-returns inside when no
            // mount does, so a run with no underlying-anchored maker never leaves the mark write above.
            self.drive_strategy_mark(venue, key.symbol, t.price, t.timestamp);
            // Mark-lane conditional triggering (`trigger_by`): a `Some(Mark)` arm evaluates
            // ONLY here, off the mark tick — the one lane that reproduces a mark-triggering
            // venue's (hyperliquid) SL/TP timing. Guarded by `has_mark_arms` inside, so a book
            // with no Mark arms costs one integer compare on this hot mark drain.
            self.fire_conditionals_at_mark(
                key,
                t.price,
                t.price,
                t.timestamp,
                crate::emulator::LaneOrder::VENUE_MARK,
            );
        }
        // The node's price tap's throttled TOP of book for a symbol whose engine hears no tick of it (a lane twin's
        // or a labelled account's own symbol, decision 0208). Owner, 2026-11-15: a position is valued at the price it
        // can be closed at, so the board takes it as a side-aware QUOTE (a long at the bid, a short at the ask) on
        // every engine of the venue, never in the mark slot (where the mid outranked even a default engine's own
        // bid and ask on a shared symbol), and a stop armed on the mark lane triggers on its side (a sell on the
        // bid, a buy on the ask). The account slot, the underlying lane and the published `marks` keep the mid:
        // none of them values a position.
        for (key, (bid, ask, ts)) in tops {
            let mid = (bid + ask) / 2.0;
            // the top's instrument was typed where it entered the lane (`MarketSender::publish_top`)
            let venue = key.venue;
            if let Some(i) = self.account_of(key) {
                let engine = if i == 0 {
                    &mut self.hot.engine
                } else {
                    &mut self.hot.extra_engines[i - 1].1
                };
                engine.write_venue_mark(key, mid, MarkSource::VenueMark, now);
                if engine.price_board.set_quote(key, bid, ask, ts) {
                    engine.sync_valuation_slots();
                }
            }
            self.mirror_venue_price(key, mid, MarkSource::VenueMark, now, None);
            self.mirror_venue_quote(key, bid, ask, ts);
            let priced = self.prices_a_figure(key);
            self.hot.prices_moved |= priced;
            unpriced |= !priced;
            self.drive_strategy_mark(venue, key.symbol, mid, ts);
            // ranked below the venue's own mark in the book's mark lane order (`crate::emulator::LaneOrder`)
            self.fire_conditionals_at_mark(key, bid, ask, ts, crate::emulator::LaneOrder::TAP_TOP);
        }
        for (key, bar) in forming {
            // an input's forming bar files no series: its first close or seed does when it is its symbol's main series
            // (`input_only`), so no symbol's book is a filed series with no closed bar (`CoreThread::book_bar`)
            if self.rare & RARE_INPUTS != 0
                && self.is_input_key(&key)
                && !self.hot.bars.contains_key(&key)
            {
                continue;
            }
            let id = self.series_id(key);
            let series = &mut self.hot.bars[id];
            // ignore a forming update older than the last close (reconnect race)
            if series.closed.last().is_none_or(|last| bar.timestamp > last.timestamp) {
                series.forming = Some(bar);
                self.hot.dirty = true;
            }
        }
        if unpriced && !self.hot.prices_moved {
            self.hot.prices_moved = self.conflation_moved();
        }
    }

    /// Whether the market lane's conflation counter moved since the last publish carried it
    /// (`CoreCounters::market_updates_dropped_conflated`): a drain whose marks priced nothing publishes it on the price
    /// cadence all the same.
    ///
    /// How often: never on a history core (`CoreStepper`); once per market drain whose marks priced nothing.
    #[cold]
    #[inline(never)]
    fn conflation_moved(&self) -> bool {
        self.hot.market.drops.load(Ordering::Relaxed) != self.cold.drops_published
    }

    /// [`Self::pump_client_events`] inside a lowering that lent its buffer: the drain, then what a fold numbered into
    /// that buffer cut off. A lowering a fold here makes is not the lowering that pumped: what it numbers into that
    /// one's buffer is cut off after (`Self::number_lowered`'s positional rule), so the buffer holds the outer
    /// lowering's numbers alone. That bookkeeping is the lent buffer's alone: a length kept across every pump cost each
    /// +7 instr, the buffer moved out and back +17 (callgrind 2026-12-22, core and xv-core).
    /// `#[cold]` keeps the plain drain the trampoline's fall-through.
    ///
    /// How often: once per pump inside a lowering that lent its buffer (a paper order pumped inside its lowering).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn pump_client_events_lent(&mut self, mode: vike_model::FillMode) {
        let lent = self.hot.lowered.as_ref().map_or(0, Vec::len);
        self.drain_client_events(mode);
        if let Some(lowered) = self.hot.lowered.as_mut() {
            lowered.truncate(lent);
        }
    }

    /// **One own-book event of engine `index` on a core whose hooks around a fold are live** (the pumps' other path
    /// than [`Self::fold_own_book_in_place`]): journaled, classified for the contingency, published by its order's
    /// number and reported, all at engine `index`'s clock ([`Self::core_clock_of`]): the journaled event and the child
    /// its fill releases share it, so a replay stamps that child as the live core did. ONE body both pumps call, so
    /// neither carries it in its own line.
    ///
    /// How often: never on a history core (`CoreStepper`); once per pumped event on a core that journals, reports or
    /// keeps its bus's events (a paper node).
    pub(in crate::runtime) fn pump_published(
        &mut self,
        index: usize,
        event: Event,
        order: Option<vike_execution::OrderCoreId>,
    ) {
        let now_ms = self.core_clock_of(index);
        let event = self.journal_pumped_event(now_ms, event);
        // Live-runtime OTO/OCO: client-SYNTHESIZED fills (the paper exchange, and any in-process
        // client that emits via `poll_events`) surface HERE, not on the `Ingest::Event` lane — so
        // the contingency drive must run here too or a bracket never resolves on a paper book (a
        // history core drives it in `fold_own_book_in_place`). Classify BEFORE the bus consumes `event`;
        // drive AFTER it folds. The drive's own submits/cancels queue further client events that THIS
        // loop then drains (the drive itself never pumps — see its doc). Gated on a non-empty book.
        //
        // ⚠ DELIBERATELY NOT GATED on the fold verdict, unlike the `Ingest::Event` venue lane.
        // `poll_events` is the IN-PROCESS client seam (the paper exchange and test clients);
        // real venue clients return `None` here, so nothing an attacker controls arrives on this
        // path and the hardening buys nothing. It would cost something, though:
        // `crates/vike-simulator/tests/r7_gate.rs` pins backtest == paper BIT-FOR-BIT, and this
        // is the paper side of that equality.
        let drive = self.contingency_terminal(index, order, &event);
        // Its report is written right after the fold, before the cadence `Snapshot` below can follow its cause.
        let report = self.kept_for_report(&event);
        // the engine's own book's event: a history core's engine folds its fill past the trade-id ledgers
        // (`Engine::trust_own_book_trade_ids`; inert on a live engine)
        let engine = match index {
            0 => &mut self.hot.engine,
            i => &mut self.hot.extra_engines[i - 1].1,
        };
        engine.fold_own_book(true);
        let fold = self.hot.bus.publish_numbered(event, order, engine);
        engine.fold_own_book(false);
        self.journal_pumped_report(index, report, fold, now_ms);
        if let Some((leg, d)) = drive {
            self.drive_contingency(leg, d, now_ms);
        }
        self.maybe_cadence_snap(now_ms);
    }

    /// **[`Self::pump_client_as`] inside the primary's fill scope** (`vike_execution::Engine::open_fill_scope`: a
    /// moment's fills at the open, `run_moment_plain_rest`, `fold_run_moment`), on a core of one engine: the same drain,
    /// each typed answer the in-place fold takes folded by [`Self::fold_book_in_place`]'s `SCOPED` copy, every other
    /// answer as [`Self::pump_polled`] folds it. Its own copy so the unscoped pump carries no test for a scope (one
    /// there measured +2 instructions a fill).
    ///
    /// How often: once per pump inside the primary's fill scope (`run_fill_at_open_scoped`, `run_moment_plain_rest`): a
    /// moment whose open filled, on a core of one engine.
    #[cold]
    #[inline(never)]
    pub(crate) fn pump_client_scoped(&mut self, mode: vike_model::FillMode) {
        debug_assert!(
            self.hot.extra_engines.is_empty(),
            "a fill scope is opened on a core of one engine"
        );
        if !self.hot.engine.client.has_events() {
            return;
        }
        let in_place = self.folds_own_books_in_place();
        while let Some(polled) = self.next_polled(0) {
            let from = self.hot.engine.applied_fills.len();
            match polled {
                vike_execution::Polled::Book(answer) if in_place => {
                    // the same one fork as the unscoped pump's (`polled_event`)
                    if self.rare & RARE_CONTINGENCY == 0
                        || !matches!(answer.kind, vike_execution::BookEventKind::Fill(_))
                    {
                        self.fold_book_in_place::<true, true>(0, answer);
                    } else {
                        self.fold_book_in_place::<false, true>(0, answer);
                    }
                }
                polled => self.pump_polled(polled),
            }
            made_in(&mut self.hot.engine.applied_fills, from, mode);
        }
    }

    /// Close every engine's own-book bracket ([`Self::pump_client`]'s `fold_own_book`) that a panic inside a pumped
    /// fold left open, so an event from any other source folds through the trade-id ledgers again.
    ///
    /// How often: once per panic inside a pumped fold (`drain_poisoned`).
    #[cold]
    #[inline(never)]
    pub(crate) fn close_own_book_folds(&mut self) {
        self.hot.engine.fold_own_book(false);
        for (_, extra) in &mut self.hot.extra_engines {
            extra.fold_own_book(false);
        }
    }

    /// The report of one pumped event engine `index` folded with `fold`, when [`Self::kept_for_report`] kept one; its
    /// order is the one its key names (decision 0317).
    ///
    /// How often: never on a history core (`CoreStepper`); once per pumped event on a core with a journal or execution
    /// reports.
    fn journal_pumped_report(
        &mut self,
        index: usize,
        report: Option<Box<Event>>,
        fold: EventBusFold,
        now_ms: i64,
    ) {
        if let Some(event) = report {
            let cause = crate::runtime::execution_report::ExecutionReportCause::Event {
                event: &event,
                fold,
                request: None,
            };
            self.journal_execution_report(Some(index), cause, None, now_ms);
        }
    }

    /// [`Self::quote_paper_books`]' check when it skips the pump: no engine STATED paper holds an event in its book (a
    /// paper book answers `ExecutionClient::has_events` exactly; another client may say it holds one when it holds
    /// none, so it is not asked).
    ///
    /// How often: debug builds only, once per quote whose pump `pump_row_books` skips.
    #[cfg(debug_assertions)]
    pub(in crate::runtime) fn debug_check_no_book_event(&self) {
        for i in 0..=self.hot.extra_engines.len() {
            let engine = self.engine(i);
            debug_assert!(
                engine.stated_tier() != Some(vike_model::AccountTier::Paper)
                    || !engine.client.has_events(),
                "engine {i}'s paper book holds an event no pump took before this quote"
            );
        }
    }

    /// **A trade print is the market context of the paper books it reaches**: the same engines as
    /// [`Self::quote_paper_books`]'s hand the print to their book (`ExecutionClient::on_tick_trade_key`), which keeps it
    /// for the impact model a fill on a later quote is charged by (`vike_fills::market_impact::ImpactModelTickWindow`,
    /// the simulator's tick-lane window). The `Ingest::Trade` arm calls this only while [`CoreHot::any_paper_engine`].
    /// A plain book judges no order on a print, so nothing is pumped; a book that folds L2 books
    /// (`ExecutionClient::takes_l2_books`: its book options on) judges its resting orders on the print too, as the
    /// simulator's tick replay does, so while one runs ([`Self::l2_book_paper_books`]' bit) the fills it made fold here,
    /// before the strategies hear the print.
    ///
    /// How often: once per trade print while a paper engine runs (`Ingest::Trade`).
    #[cold]
    #[inline(never)]
    pub(crate) fn trade_paper_books(&mut self, row: usize, price: f64, size: f64, ts: i64) {
        let symbol = self.hot.tick_rows[row].symbol;
        let mut k = 0;
        while let Some(&engine_index) = self.hot.tick_rows[row].paper.get(k) {
            k += 1;
            self.engine_mut(engine_index).client.on_tick_trade_key(symbol, price, size, ts);
        }
        if k > 0 && self.rare & RARE_PAPER_BOOKS != 0 {
            self.pump_client();
            self.dispatch_applied_fills();
        }
    }

    /// **An L2 book is the depth of the paper books that fold books**: the `Ingest::Book` arm calls this only while a
    /// stated `paper` engine's client says `ExecutionClient::takes_l2_books` (`CoreCold::paper_book_engines`' bit of
    /// `CoreThread::rare`), BEFORE the strategies hear the book, and each such engine of the pair's tick row
    /// (`TickRow::paper`) is handed it by its `Arc` (`ExecutionClient::on_l2_book`). It judges no order (the simulator's
    /// replay fills nothing on a book event), so nothing is pumped. Cold and out of line: the fold of a node with no
    /// such engine reads the one byte and never calls it.
    ///
    /// How often: once per L2 book while a paper engine's book folds books (`Ingest::Book`).
    #[cold]
    #[inline(never)]
    pub(crate) fn l2_book_paper_books(
        &mut self,
        at: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        book: &Arc<vike_marketdata::L2Book>,
    ) {
        let row = self.tick_row(at, venue, symbol);
        let mut k = 0;
        while let Some(&engine_index) = self.hot.tick_rows[row].paper.get(k) {
            k += 1;
            if self.cold.paper_book_engines.contains(&engine_index) {
                self.engine_mut(engine_index).client.on_l2_book(symbol, book);
            }
        }
    }

    /// Whether mount `mount_slot` is a `fill = "close"` mount ([`CoreConfig::mount_fills_at_close`]) trading on
    /// an engine whose fills the core itself makes ([`Self::core_simulates_fills`]). Its bar orders then fill at that
    /// bar's close ([`Self::fill_held_closes`]). The mount's word is read by slot first
    /// ([`CoreCold::mount_closes_at_close`]: one read for a slot that fills at the open, the common case), then the
    /// engine's; the id is hashed only for a slot that table does not hold yet. Read where a step plan is made
    /// (`StepPlan::closes_on_paper`), not per bar.
    ///
    /// How often: once per step plan made (`step_plan_now`), per sandboxed mount's bar reply and per rebalance; never
    /// per bar of an in-process step.
    pub(crate) fn closes_on_paper(&self, mount_slot: usize) -> bool {
        self.cold.mount_closes_at_close.get(mount_slot).is_none_or(|closes| *closes)
            && self.core_simulates_fills(self.mount_engine(mount_slot))
            && self.cold.mount_closes_at_close.get(mount_slot).copied().unwrap_or_else(|| {
                self.hot.config.mount_fills_at_close.contains(&self.hot.mount_ids.slot(mount_slot))
            })
    }

    /// Whether the core itself makes engine `engine_index`'s fills at a bar's points: a stated `paper` engine, or any
    /// engine of a history core (a backtest's, which nobody tells a tier: [`CoreCold::history_rejections`] is armed by
    /// `crate::history::CoreStepper::new` alone). The one question the close gate ([`Self::closes_on_paper`]), a
    /// rebalance's hand-over to its book (`rebalance.rs`'s `fill_children_on_paper`), a four-bar close
    /// (`moment.rs`'s `close_bars_missing`) and a funding settlement's timer (`funding.rs`'s `settle_due_funding`) ask.
    /// Only these open for a history core: what else keys on the `paper` tier (the funding-rate lane, the L2-book lane)
    /// stays off there. Asked in that order: whether the core is a history one, then whether the node has a paper
    /// engine, then the engine's tier.
    ///
    /// How often: once per `closes_on_paper` ask, per rebalance's hand-over to its book, per open row a four-bar
    /// close walks and per engine a funding timer walks.
    pub(crate) fn core_simulates_fills(&self, engine_index: usize) -> bool {
        self.cold.history_rejections.is_some()
            || (self.hot.any_paper_engine
                && self.engine(engine_index).stated_tier() == Some(vike_model::AccountTier::Paper))
    }

    /// Open the drain of a `fill = "close"` mount's bar orders on a paper engine ([`Self::closes_on_paper`]), or do
    /// nothing: `lower_strategy_intent` files the ids it mints (`closing_ids`), and its engine's book is held
    /// (`ExecutionClient::hold_for_close`), so an order it takes waits for its bar's close whatever quote came after
    /// that bar (a sandboxed strategy's reply lands after some). [`Self::end_paper_hold`] ends it at the step's end.
    /// `#[inline]`: a sandboxed mount's every bar reply asks it (`apply_mount_reply`); an in-process bar step reads its
    /// step plan instead ([`Self::hold_paper_close_now`]).
    ///
    /// How often: once per sandboxed mount's bar reply (`apply_mount_reply`); never on an in-process step.
    #[inline]
    pub(crate) fn hold_paper_close(&mut self, mount_slot: usize) {
        if self.closes_on_paper(mount_slot) {
            self.hold_paper_close_now(mount_slot);
        }
    }

    /// [`Self::hold_paper_close`]'s hold, for a slot already known to close on paper: what a bar step whose plan says
    /// so calls (`StepPlan::closes_on_paper`, `runtime/plans.rs`). Out of line: most slots fill at the open.
    ///
    /// How often: once per bar step of a `fill = "close"` mount on a paper engine (`open_step_tail`,
    /// `deliver_bar_step`, a sandboxed reply); never for a mount that fills at the open.
    #[inline(never)]
    pub(crate) fn hold_paper_close_now(&mut self, mount_slot: usize) {
        self.cold.closing_ids.with(&mut self.rare, |c| *c = Some((mount_slot, Vec::new())));
        self.rare |= RARE_STEP_TAIL;
        let engine_index = self.mount_engine(mount_slot);
        self.engine_mut(engine_index).client.hold_for_close(true);
    }

    /// What a bar step whose plan has a tail (`StepPlan::tail`, `runtime/plans.rs`) opens after its strategy's
    /// `on_bar`: the close hold of a `fill = "close"` mount on a paper engine, and the mark of the step a mount whose
    /// strategy hears steps may end with (on series `id`, whose bar opened at `open_ms`), both answered at the step's end
    /// ([`Self::end_paper_hold`]). Out of line: most slots do neither.
    ///
    /// How often: once per bar step whose plan has a tail (a `fill = "close"` mount on a paper engine, a strategy that
    /// hears steps: `end_bar_step_rare`).
    #[inline(never)]
    pub(crate) fn open_step_tail(
        &mut self,
        mount_slot: usize,
        plan: crate::runtime::plans::StepPlan,
        id: usize,
        open_ms: i64,
    ) {
        if plan.closes_on_paper {
            self.hold_paper_close_now(mount_slot);
        }
        if plan.bar_step {
            self.cold.bar_step_due = Some((mount_slot, id, open_ms));
            self.rare |= RARE_STEP_TAIL;
        }
    }

    /// [`Self::end_paper_hold`]'s work for `mount_slot`: the release, then the step it marked.
    ///
    /// How often: once per bar step with a tail open (`RARE_STEP_TAIL`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn end_step_tail(&mut self, mount_slot: usize) {
        if self.cold.closing_ids.as_ref().is_some_and(|(held, _)| *held == mount_slot) {
            self.release_paper_hold(mount_slot);
        }
        let due = self.cold.bar_step_due.take_if(|(slot, ..)| *slot == mount_slot);
        // another slot's hold or mark (a step's end asked out of turn) stays for its own step's end
        let tail = self.cold.closing_ids.is_some() || self.cold.bar_step_due.is_some();
        set_rare_flag(&mut self.rare, RARE_STEP_TAIL, tail);
        if let Some((slot, id, open_ms)) = due {
            self.deliver_bar_step(slot, id, open_ms);
        }
    }

    /// [`Self::end_paper_hold`]'s release of the hold `mount_slot`'s step opened.
    ///
    /// How often: once per bar step of a `fill = "close"` mount on a paper engine, at its end.
    #[cold]
    #[inline(never)]
    fn release_paper_hold(&mut self, mount_slot: usize) {
        let Some((_, ids)) = self.cold.closing_ids.with(&mut self.rare, Option::take) else {
            return;
        };
        let engine_index = self.mount_engine(mount_slot);
        self.engine_mut(engine_index).client.hold_for_close(false);
        if !ids.is_empty() && self.hot.mounts[mount_slot].is_some() {
            self.cold.closes_held.push((mount_slot, ids));
            self.rare |= RARE_MOMENT_TAIL;
        }
    }

    /// [`Self::moment_tail`]'s work, out of line.
    ///
    /// How often: once per moment with a close held (`RARE_MOMENT_TAIL`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn moment_tail_now(&mut self, members: &[super::MomentBar<'_>]) {
        self.rare &= !RARE_MOMENT_TAIL;
        self.fill_held_closes(members);
        // a hook may have held more: the next moment's end takes it
        let held = !self.cold.closes_held.is_empty();
        set_rare_flag(&mut self.rare, RARE_MOMENT_TAIL, held);
    }

    /// **P7 of a moment**: the bar orders every `fill = "close"` step of it placed ([`CoreCold::closes_held`]) fill
    /// at the close of their bar, step by step, stamped with the bar's end (the book reads the bar's window off its own
    /// last bar; the core hands it the width, `ExecutionClient::fill_at_close`), as the backtest's
    /// `InBarRules::fill_at_close` fills them after all of a step's decisions, and the fills fold. The width is the
    /// mount's bar length, or the length of the shorter bar of the same symbol the moment's paper book took, or the span
    /// to the moment's close from the book's last bar where it took none (`members`, `MomentBar::book_ms`), so the stamp
    /// is the moment's close either way. One `is_empty()` read while
    /// none is held.
    ///
    /// How often: once per moment with a close held (`moment_tail_now`) and per sandboxed mount's bar reply.
    #[inline]
    pub(crate) fn fill_held_closes(&mut self, members: &[super::MomentBar<'_>]) {
        if !self.cold.closes_held.is_empty() {
            self.fill_held_closes_now(members);
        }
    }

    /// [`Self::fill_held_closes`]'s fills, out of line.
    ///
    /// How often: once per moment with a `fill = "close"` step's orders held.
    #[cold]
    #[inline(never)]
    fn fill_held_closes_now(&mut self, members: &[super::MomentBar<'_>]) {
        let mut held = std::mem::take(&mut self.cold.closes_held);
        for (slot, ids) in held.drain(..) {
            // a mount unmounted since its step leaves its orders resting
            if self.hot.mounts.get(slot).is_none_or(Option::is_none) {
                continue;
            }
            let own = self.mount_series_id(slot);
            let width = members
                .iter()
                .find(|m| m.appends() && Some(m.id) == own)
                .map_or_else(|| self.mount_bar_ms(slot), |m| m.book_ms);
            let engine_index = self.mount_engine(slot);
            self.engine_mut(engine_index).client.fill_at_close_numbered(&ids, width);
            self.pump_client_as(vike_model::FillMode::Close);
            self.dispatch_applied_fills();
        }
        // the buffer goes back for the next moment, unless a fill's hook held a step of its own meanwhile
        if self.cold.closes_held.is_empty() {
            self.cold.closes_held = held;
        }
    }

    /// [`Self::contingency_terminal`] while the book holds a leg, out of line.
    ///
    /// How often: once per order event a fold classifies while the contingency book holds a leg (`RARE_CONTINGENCY`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn contingency_terminal_held(
        &self,
        engine: usize,
        order: Option<OrderCoreId>,
        event: &Event,
    ) -> Option<(OrderCoreId, ContingencyDrive)> {
        let name = match event {
            Event::OrderFilled(e) => {
                let (q, px) = (e.fill.last_qty, e.fill.last_price);
                return self.contingency_fill(engine, order, &e.order_client_id, q, px, true);
            }
            Event::OrderPartiallyFilled(e) => {
                let (q, px) = (e.fill.last_qty, e.fill.last_price);
                return self.contingency_fill(engine, order, &e.order_client_id, q, px, false);
            }
            Event::OrderCanceled(e) => &e.order_client_id,
            Event::OrderRejected(e) => &e.order_client_id,
            Event::OrderDenied(e) => &e.order_client_id,
            Event::OrderExpired(e) => &e.order_client_id,
            Event::Fill(_)
            | Event::OrderSubmitted(_)
            | Event::OrderAccepted(_)
            | Event::OrderTriggered(_)
            | Event::OrderLiquidated(_)
            | Event::OrderModified(_)
            | Event::PositionOpened(_)
            | Event::PositionChanged(_)
            | Event::PositionClosed(_)
            | Event::AccountState(_)
            | Event::Funding(_)
            | Event::PositionLiquidated(_)
            | Event::OrderCancelRejected(_)
            | Event::OrderModifyRejected(_)
            | Event::CommissionCorrection(_)
            | Event::OrderResized(_) => return None,
        };
        let leg = self.leg_named(engine, order, name)?;
        Some((leg, ContingencyDrive::Ended))
    }

    /// [`Self::contingency_terminal`]'s answer to a fill of `qty` at `price` of the order `order_client_id` (numbered
    /// `order` when the caller knows it), `full` when it ends the order (`OrderFilled`, else `OrderPartiallyFilled`):
    /// every full fill drives the book, a partial one only an OUO leg's. The one classifier of a fill, the event's and a
    /// typed fill's (`fold_book_in_place`, which read the bit itself and calls [`Self::contingency_fill_held`]).
    ///
    /// How often: once per fill event classified while the contingency book holds a leg (`contingency_terminal_held`).
    pub(crate) fn contingency_fill(
        &self,
        engine: usize,
        order: Option<OrderCoreId>,
        order_client_id: &OrderIdKey,
        qty: f64,
        price: f64,
        full: bool,
    ) -> Option<(OrderCoreId, ContingencyDrive)> {
        if self.rare & RARE_CONTINGENCY == 0 {
            return None;
        }
        self.contingency_fill_held(engine, order, order_client_id, qty, price, full)
    }

    /// [`Self::contingency_fill`] while the book holds a leg, out of line. A modify's OLD order after a new-first re-key
    /// is no leg of the book but fills for one: its partial fill drives the replacement's leg when that is an OUO leg
    /// (`cold/modify.rs`'s `rekeyed_leg_of`, asked only while a modify is in flight), as its full fill drives any.
    ///
    /// How often: once per fill, typed or an event, while the contingency book holds a leg.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn contingency_fill_held(
        &self,
        engine: usize,
        order: Option<OrderCoreId>,
        order_client_id: &OrderIdKey,
        qty: f64,
        price: f64,
        full: bool,
    ) -> Option<(OrderCoreId, ContingencyDrive)> {
        let leg = self.leg_named(engine, order, order_client_id)?;
        let ouo = |l| self.cold.contingency.kind_of(l) == Some(vike_model::ContingencyType::Ouo);
        if !full
            && !ouo(leg)
            && !(self.rare & RARE_MODIFIES != 0 && self.rekeyed_leg_of(leg).is_some_and(ouo))
        {
            return None;
        }
        Some((leg, ContingencyDrive::Fill { qty, price, full }))
    }

    /// The number of engine `engine`'s order keyed `order_client_id`: `order` when it still names an order, else the
    /// one lookup by name (a venue's answer, its key rendered only then). `None` for an order the core never numbered
    /// (no leg of the book).
    ///
    /// How often: once per event classified while the contingency book holds a leg.
    fn leg_named(
        &self,
        engine: usize,
        order: Option<OrderCoreId>,
        order_client_id: &OrderIdKey,
    ) -> Option<OrderCoreId> {
        self.order_of(order, Some(engine), order_client_id)
    }

    /// **[`Self::fold_born`] step by step**, for a born order whose row the one write does not take (an order its
    /// registry does not hold, a row past `Initialized`, a record holding a kept event) and for a test that forces a
    /// fold to panic: each step through the
    /// general fold (`vike_execution::Engine::fold_book_at`), in the book's order, as [`Self::fold_book_in_place`]
    /// folds it. A fold that panics leaves the answer it was folding on [`CoreCold::lost_book_answers`], as the pump's
    /// does, and the `Accepted` after a `Submitted` that panicked beside it: the core holds it as it holds a pumped
    /// wrap, which the panic's drain says lost too. Each step is folded by its own call, its kind written there: no
    /// answer is moved whole through an iterator.
    ///
    /// How often: rare: none in a run's usual births (each takes the one write, a registry filed by key's too), and a
    /// test's forced panic.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fold_born_general(&mut self, index: usize, born: Born) {
        #[cfg(test)]
        BORN_STEPS.with(|steps| steps.set(steps.get() + 1));
        let engine = match index {
            0 => &mut self.hot.engine,
            i => &mut self.hot.extra_engines[i - 1].1,
        };
        let mut folding = BornInFlight { cold: &mut self.cold, index, born: Some(born), folded: 0 };
        let answer = |kind| vike_execution::BookEvent { order: born.order, at: born.at, kind };
        // the order found once for both steps: neither moves it
        let at = engine.registry.position_of(born.order);
        #[cfg(test)]
        panic_if_asked(
            &mut folding.cold.panic_folding,
            &answer(vike_execution::BookEventKind::Submitted),
        );
        engine.fold_book_at(at, answer(vike_execution::BookEventKind::Submitted));
        folding.folded = 1;
        if born.last == vike_model::LifecycleStep::Accepted {
            #[cfg(test)]
            panic_if_asked(
                &mut folding.cold.panic_folding,
                &answer(vike_execution::BookEventKind::Accepted),
            );
            engine.fold_book_at(at, answer(vike_execution::BookEventKind::Accepted));
        }
        folding.born = None;
    }
}

/// A born order's answers being folded step by step ([`CoreThread::fold_born_general`]), `folded` of them done: a fold
/// that panics leaves the rest, the one it was folding first, on the core's list of lost answers, as
/// `crates/vike-core/src/runtime/hot/ingest.rs`'s `AnswerInFlight` leaves its one.
struct BornInFlight<'a, C: ExecutionClient> {
    cold: &'a mut Box<CoreCold<C>>,
    index: usize,
    born: Option<Born>,
    folded: usize,
}

impl<C: ExecutionClient> Drop for BornInFlight<'_, C> {
    /// How often: once per born order folded step by step (`fold_born_general`), a panic's unwind included.
    fn drop(&mut self) {
        if let Some(born) = self.born.take() {
            lose_answers(self.cold, self.index, born.answers().skip(self.folded));
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many born orders this thread's cores folded step by step ([`CoreThread::fold_born_general`]), not by the one
    /// write: a test's proof that a usual session's births all took the one write.
    pub(in crate::runtime) static BORN_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The answers a panicked fold left unfolded ([`AnswerInFlight`], [`BornInFlight`]), engine `index`'s, put on
/// `CoreCold::lost_book_answers` for the panic's drain (`drain_poisoned`). Out of line: a panic's path only.
///
/// How often: once per panic inside the fold of a typed or born answer.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn lose_answers<C: ExecutionClient>(
    cold: &mut CoreCold<C>,
    index: usize,
    answers: impl Iterator<Item = vike_execution::BookEvent>,
) {
    cold.lost_book_answers.extend(answers.map(|answer| (index, answer)));
}
