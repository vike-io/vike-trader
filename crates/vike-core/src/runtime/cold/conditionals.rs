//! COLD: conditional-order firing past the rare word's test: the bar's armed walk (`fire_armed_conditionals_on_bar`),
//! the stops a quote judges (`tick_kinds_fire_at_quote`), the tick, paper and mark triggers, and the fired order's
//! submit. The closed bar's gate every bar pays: `crates/vike-core/src/runtime/hot/conditionals.rs`.

use super::*;
use vike_errors::List;

impl<C: ExecutionClient> CoreThread<C> {
    /// [`Self::fire_conditionals_on_bar`] for a bar with no quote sides: the tests' door.
    ///
    /// How often: never outside the white-box tests (`#[cfg(test)]`).
    #[cfg(test)]
    pub(crate) fn fire_conditionals_bar(&mut self, venue: &str, symbol: &str, bar: &Bar) {
        let venue = vike_model::Venue::from_word(venue).expect("a venue word");
        self.fire_conditionals_on_bar(vike_model::InstrumentKey::new(venue, symbol), bar, None);
    }

    /// Whether a book is filed in `CoreCold::emulated`'s `order_emulation_arms`: asked past a set
    /// [`RARE_EMULATED_ARMS`], whose arm side also counts an arm's route and an operator's spent id.
    ///
    /// How often: once per moment fold of several series past a set `RARE_EMULATED_ARMS` (`fold_moment`,
    /// `fold_run_moment`); never on a core with nothing armed.
    #[cold]
    #[inline(never)]
    pub(crate) fn arms_filed(&self) -> bool {
        !self.cold.emulated.order_emulation_arms.is_empty()
    }

    /// [`Self::fire_conditionals_on_bar`] while some conditional is armed. The fires land on the core's own list, kept
    /// across bars (`OrderEmulationBook::fired`), which goes back emptied once they are submitted: a bar that fires
    /// allocates no list, and a bar that fires nothing submits nothing.
    ///
    /// How often: once per closed bar while some conditional is armed (`RARE_EMULATED_ARMS`); never on a core with
    /// nothing armed.
    #[inline(never)]
    pub(in crate::runtime) fn fire_armed_conditionals_on_bar(
        &mut self,
        key: vike_model::InstrumentKey,
        bar: &Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        let mut fired = match self.cold.emulated.book_and_fired_mut(key) {
            Some((book, fired)) if !book.is_empty() => {
                book.check_bar_into(bar, sides, fired);
                if fired.is_empty() {
                    return;
                }
                std::mem::take(fired)
            }
            _ => return,
        };
        self.submit_bar_fired(key, &mut fired, bar.timestamp);
        self.cold.emulated.fired_kept(fired);
    }

    /// **The stops a quote judges, past [`RARE_TICK_KINDS`]' one test** (`hot/dispatch.rs`'s `fold_quote` and
    /// `hot/hooks.rs`'s `quote_plain_rest`, each after its paper books' pump), on tick row `row`, in this order: the
    /// armed stops of the row's PAPER books ([`Self::fire_paper_conditionals`]: only a row a paper book took the quote
    /// on), then the stops judged on ticks
    /// ([`Self::fire_conditionals_at_quote`], `drive_strategy_tick`'s first step), each behind its own bit, the second
    /// read after the first fired.
    ///
    /// How often: never on a core with nothing armed and no stop judged on ticks; once per quote on one with either,
    /// in a backtest and live.
    #[cold]
    #[inline(never)]
    pub(crate) fn tick_kinds_fire_at_quote(&mut self, row: usize, bid: f64, ask: f64, now: i64) {
        let r = &self.hot.tick_rows[row];
        let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
        // a row's paper engines are paper engines: `quote_paper_books` ran exactly when the row lists one
        debug_assert!(
            self.hot.any_paper_engine || r.paper.is_empty(),
            "tick row {row} lists a paper book on a core with no paper engine"
        );
        if self.rare & RARE_EMULATED_ARMS != 0 && !r.paper.is_empty() {
            self.fire_paper_conditionals(key, bid, ask, now);
        }
        if self.rare & RARE_TICK_CONDITIONALS != 0 {
            let lane = <crate::emulator::QuoteTick as crate::emulator::TickLane>::LANE;
            self.fire_conditionals_at_quote(key, bid, ask, now, lane);
        }
    }

    /// [`Self::fire_conditionals_at_quote`] at ONE price for both sides (a trade print's): the tests' door.
    ///
    /// How often: never outside the white-box tests (`#[cfg(test)]`).
    #[cfg(test)]
    pub(crate) fn fire_conditionals_at_price(
        &mut self,
        venue: &str,
        symbol: &str,
        px: f64,
        now: i64,
    ) {
        let venue = vike_model::Venue::from_word(venue).expect("a venue word");
        let key = vike_model::InstrumentKey::new(venue, symbol);
        self.fire_conditionals_at_quote(key, px, px, now, vike_model::StreamLabel::Quotes);
    }

    /// Tick-price twin (`CoreConfig::conditionals_on_ticks`, or a core-held
    /// reduce-only stop resting: `RARE_TICK_CONDITIONALS`): the same book checked against a
    /// degenerate bar at the tick price — the Last lane. SIDE-AWARE (owner, 2026-11-15): a SELL arm
    /// triggers on `bid` and a BUY arm on `ask` (a quote's or a book's top; a trade print passes its
    /// price twice), never on the mid ([`crate::emulator::ConditionalArms::check_quote`]).
    ///
    /// The lane judges an arm by the ARM: a core-held reduce-only one always, any other only under the profile's
    /// knob, so a strategy's or an operator's plain arm keeps its bar-close law whatever core-held arm rests on the
    /// node, on this symbol or another ([`crate::emulator::ConditionalArms::check_tick`], which says why the filter
    /// lives there).
    ///
    /// `lane` is the tick's lane: the book is judged by ONE lane at a time (`crate::emulator::LaneOrder`, the venue's
    /// lead first), so a price of a lower lane, which may be older than the one the arms were just judged on, reaches no
    /// arm and sets no mark while the higher lane speaks.
    ///
    /// `#[inline(never)]`, like the crate's other cold helpers a hot function calls: this body (the book
    /// walk, `submit_fired`) runs only when `RARE_TICK_CONDITIONALS` is set, so it must not be absorbed into
    /// `drive_strategy_tick`, which every quote, trade and book message runs.
    ///
    /// How often: once per tick while stops are judged on ticks (`RARE_TICK_CONDITIONALS`), in a backtest and live;
    /// never on any other core.
    #[inline(never)]
    pub(crate) fn fire_conditionals_at_quote(
        &mut self,
        key: vike_model::InstrumentKey,
        bid: f64,
        ask: f64,
        now: i64,
        lane: vike_model::StreamLabel,
    ) {
        // THE PER-TICK PATH. The book is found by comparing the typed key in place (a byte and a handle), so a
        // tick that finds nothing armed for its instrument (the common case: no arm anywhere, or one on another
        // symbol) hashes and allocates NOTHING. O(armed books), a handful; zero steps for an empty map.
        let Some((book, routes)) =
            self.cold.emulated.book_and_routes_mut(key).filter(|(b, _)| !b.is_empty())
        else {
            return;
        };
        // The lane order's clock is the dispatch stamp, which no order resets (a paper fire on this quote resets
        // `engine.now_ms` to the quote's venue time).
        let fired = book.check_tick(
            bid,
            ask,
            now,
            key.venue,
            lane,
            self.hot.order_windows.now_ms(),
            self.hot.config.conditionals_on_ticks,
            routes,
        );
        self.submit_fired(key, &fired, now);
    }

    /// **A PAPER engine's emulated stop meets every quote** (decision 0285's amendment of 2026-11-16): the
    /// `(venue, symbol)` book's Last-lane arms that fire onto a stated `paper` engine are checked against this
    /// quote, a sell on the bid and a buy on the ask, so a strategy's stop-loss sells the moment the bid
    /// reaches it and the market it releases fills at that quote (the paper book's standing quote, `submit`).
    /// The book's other arms keep their law (the bar close, or the tick lane for a core-held arm or under the
    /// profile's knob: [`Self::fire_conditionals_at_quote`]). Called by [`Self::tick_kinds_fire_at_quote`] alone, on a
    /// row whose paper book took the quote; it allocates nothing
    /// and hashes nothing: the book is found by comparing the typed key in place (a handful of books), and an arm's
    /// engine tier is read from the engine itself, per arm judged.
    ///
    /// How often: once per quote a paper book took while some conditional is armed (`RARE_EMULATED_ARMS`), in a
    /// backtest and live; never on a core with nothing armed.
    pub(crate) fn fire_paper_conditionals(
        &mut self,
        key: vike_model::InstrumentKey,
        bid: f64,
        ask: f64,
        now: i64,
    ) {
        if !self.cold.emulated.order_emulation_arms.iter().any(|(k, b)| *k == key && !b.is_empty())
        {
            return;
        }
        // An arm with no recorded engine fires onto the venue's default one (`submit_fired`'s payload route), asked
        // out of line: this runs on every paper quote, and the lookup inlined costs its caller's registers.
        let fallback = self.engine_index_for_route_key(
            vike_model::accounts::account_keys::AccountRef::sole_account_of(key.venue),
        );
        // `Self::engine`'s two homes, borrowed apart from the book: an index past the engines is no paper engine
        let (primary, extra) = (&self.hot.engine, &self.hot.extra_engines);
        let paper = |e: usize| {
            let engine = if e == 0 { Some(primary) } else { extra.get(e - 1).map(|(_, x)| x) };
            engine.is_some_and(|x| x.stated_tier() == Some(vike_model::AccountTier::Paper))
        };
        let Some((book, routes)) = self.cold.emulated.book_and_routes_mut(key) else {
            return;
        };
        let on_paper =
            |arm: OrderIdKey| routes.get(arm).map(|r| r.engine).or(fallback).is_some_and(paper);
        let fired = book.check_quote_of(bid, ask, now, on_paper);
        if !fired.is_empty() {
            self.submit_fired(key, &fired, now);
        }
    }

    /// MARK-lane twin: a mark tick evaluates ONLY the `Some(Mark)` arms of the
    /// book (their trailing extremes ratchet on this lane too). Called off the conflated mark
    /// drain for EVERY mark tick — deliberately NOT behind `conditionals_on_ticks` (that knob
    /// gates the Last lane's sub-bar upgrade over the oracle's bar-close law; the mark lane has
    /// no bar-close equivalent at all, so gating it would mean a Mark arm could never fire).
    ///
    /// Because it is ungated it sits on the mark drain, so the no-Mark-arm path must cost
    /// nothing: the `has_mark_arms` scan runs FIRST, and the book is looked up by the mark's typed key
    /// (read where the lane's word entered) only once some book actually holds a Mark arm. The scan is
    /// O(books) over the instruments carrying conditionals (zero when none are armed, a handful
    /// otherwise), never a walk of the arms themselves.
    ///
    /// A venue's REAL mark passes its price as both `bid` and `ask` (one price, both sides); the price tap's top of
    /// book for a symbol whose engine hears no tick of it passes its two sides, so a sell arm triggers on the bid
    /// and a buy arm on the ask (owner, 2026-11-15). `rank` is the source's in the book's mark lane order
    /// (`crate::emulator::LaneOrder::VENUE_MARK`, `TAP_TOP`): a key that hears both is judged by the venue's mark, and
    /// by the tap's top only once the venue's has been silent (decision 0245, verdict 3).
    ///
    /// How often: never on a history core (it drains no venue mark); live, once per venue mark and per tap top the
    /// market drain takes, one test of the rare word before anything else.
    pub(crate) fn fire_conditionals_at_mark(
        &mut self,
        key: vike_model::InstrumentKey,
        bid: f64,
        ask: f64,
        now: i64,
        rank: u8,
    ) {
        // one read of a bit on a core with nothing armed (this sits on the mark drain)
        if self.rare & RARE_EMULATED_ARMS == 0
            || !self.cold.emulated.order_emulation_arms.values().any(|b| b.has_mark_arms())
        {
            return;
        }
        let fired = match self.cold.emulated.book_mut(key) {
            Some(book) if book.has_mark_arms() => {
                book.check_mark_lane(bid, ask, now, rank, self.hot.order_windows.now_ms())
            }
            _ => return,
        };
        self.submit_fired(key, &fired, now);
    }

    /// Release each fired conditional as a MARKET, or as the LIMIT a stop-limit, a limit-if-touched or
    /// a trailing-limit releases ([`fired_request`]), through the ONE live path, WRITE-AHEAD
    /// journaled as a [`vike_journal::JournalRecord::OrderEmulationFire`].
    ///
    /// The write-ahead record is what makes an emulated trigger replayable at all. The FIRE is a
    /// runtime reaction to a bar/tick, and market data is deliberately never journaled — so without
    /// this record a replay would re-fold a fired session WITHOUT its release and the determinism
    /// fence would catch it as a `HashMismatch`. Journaling the
    /// DECISION (not the tick behind it) is the same trick `apply_strategy_intent` plays for a
    /// mounted strategy's orders: replay re-applies the recorded request through `apply_intent`
    /// and never re-evaluates a trigger, so a fire can neither double nor vanish.
    ///
    /// The record goes down BEFORE `apply_intent_numbered` (write-ahead: a crash between the two loses the
    /// release, never hides it) and carries the request with its order client id still EMPTY — the mint
    /// happens inside `apply_intent_numbered`, which then writes its own `MintedSubmit`, exactly as for any
    /// other server-minted submit. Gated on journaling being on.
    ///
    /// How often: once per bar, tick or mark on which some conditional fired; never on one that fires none.
    pub(crate) fn submit_fired(
        &mut self,
        key: vike_model::InstrumentKey,
        fired: &[crate::emulator::OrderEmulationFire],
        now: i64,
    ) {
        // the closes in flight below name the book's symbol by its word
        let symbol = key.symbol.as_str();
        // each fire is read where it lies: taken by value it was moved out of the list and once more, per fire
        for f in fired {
            // A RESTORED core-held stop whose account has had no reconcile pass yet is put back in its
            // book, not fired (`core_held.rs`). One `is_empty` test per fire on every other node.
            if !self.cold.stop_holds.is_empty() && self.hold_restored_stop(key, f) {
                continue;
            }
            // A core-held stop whose account's trade link is DOWN is put back with its crossing, fired when the link
            // is up (`core_held.rs`). One `is_empty` test per fire on a node whose trade links never dropped.
            if !self.cold.trade_link.is_empty() && self.hold_for_trade_link(key, f) {
                continue;
            }
            // The arm's side record is spent FIRST: a core-held reduce-only stop's request is the CAPPED one, and the
            // write-ahead record must carry exactly what is sent, because replay re-applies it.
            // The arm is spent at its fire, and its tie with it; the operator's id stays SPENT and rides the fired
            // stop's record, so a re-arm after a failed close is tied to it again (`core_held.rs`).
            let armed = self.cold.emulated.with(&mut self.rare, |e| e.forget_arm(f.arm));
            let named = armed.and_then(|a| a.named);
            let (qty, core_held) = match armed.filter(|a| a.reduce_only) {
                None => (f.qty, false),
                Some(a) => {
                    // A core-held arm left `cond_engine`: the tick lane it kept on may go back off.
                    self.refresh_tick_conditionals();
                    match self.core_held_fire_quantity(a.engine, key.symbol, f.side, f.qty) {
                        Ok(qty) => (qty, true),
                        Err(why) => {
                            self.drop_core_held_fire(key, f, why, now);
                            continue;
                        }
                    }
                }
            };
            // ⚠ THE ARM'S OWN ACCOUNT, not the venue's default one. `order_emulation_arms` is keyed by
            // `(venue, symbol)` — an EXCHANGE fact — so two accounts of one venue arm into one book
            // and a `OrderEmulationFire` names no account; routed by the payload's venue, this release
            // would resolve the venue's DEFAULT engine. A labelled mount's `LiveBrokerState::submit_stop`
            // armed against its own book would, on trigger, sell into the default account's: the protective
            // exit OPENS a naked position on an account that never asked for one while the position it was
            // armed to close stays open — silently, both books wrong, and it is the exact shape the spread
            // configuration makes routine (long on one account, short on the other).
            //
            // `cond_engine` recorded the index at ARM time; a MISS keeps the payload
            // route, which is what a book seeded from a restored `Snapshot` still takes
            // (`CoreConfig::order_emulation_arms` carries `(venue, symbol)` and no route key — the declared
            // residual on that field).
            let route = match armed {
                Some(armed) => EngineRoute::Engine(armed.engine),
                None => EngineRoute::Payload,
            };
            // ⚠ WHAT THE POSITION COVERS IS A CLOSE, and says so: the stop is spent at this fire and nothing
            // asks again, so a queue's age check (`vike_bridge_core::exec_actor`'s `closes_at_once`) refusing
            // it would leave the position open. A venue with the flag on its wire trims it to what is still
            // held. On a flat book or on the position's own side it can only open (an entry stop) and stays
            // plain. Larger than the position it is a close and an opening, and they go as two orders: the
            // gate reads a flagged order above the position as an overshoot, and it denied the plain whole
            // under a halt or for its size, with the position open.
            //
            // ⚠ ONLY ONE PLAIN STOP CLOSES (owner ruling of 2026-11-08: "only 1 can close, other will open new
            // opposite position"; perps, futures, shortable stocks, CFDs and forex alike). What the closes
            // already in flight cover (`core_held_closes_in_flight`: market closes, crossing limits and the
            // limits a fire released) is no longer this stop's to close, so that part goes as the plain opening
            // order behind the close, judged as one: of two stops of the position's size the first closes it
            // and the second opens the opposite position, on a venue with the reduce-only flag and on one
            // without alike. The close stays flagged: on ig, an fxcm hedging and an oanda hedging account the
            // flag is what makes it CLOSE instead of opening a hedge.
            let engine_index = self.route_of_venue(route, key.venue);
            let position =
                engine_index.map_or(0.0, |e| self.engine(e).gate_position_size_of_key(key.symbol));
            let (sent, past_position, reduce_only) = if core_held {
                (qty, 0.0, true)
            } else if vike_model::is_reducing_direction(f.side, position) {
                let in_flight = engine_index
                    .map_or(0.0, |e| self.core_held_closes_in_flight(e, symbol, f.side));
                let closing = qty.min((position.abs() - in_flight).max(0.0));
                (closing, qty - closing, true)
            } else {
                (qty, 0.0, false)
            };
            if sent <= 1e-12 {
                // The closes in flight cover the whole position: the stop is all opening order.
                if !self.release_past_position(key, f, armed, route, engine_index, qty, now) {
                    // Nothing was sent, so no `OrderEmulationFire` removes the arm: the disarm does, or a
                    // restart would resurrect a spent stop (and the replay fence would see it).
                    self.journal_conditional_disarmed(now, f.arm);
                }
                self.hot.dirty = true;
                continue;
            }
            let req = fired_request(key, f, sent, reduce_only, now);
            let (order_client_ids, closes) = self.release_fired(f, armed, route, req, now);
            if core_held {
                // The stop is spent whatever becomes of its close: say which order carries it.
                let engine_index = armed.map_or(0, |a| a.engine);
                self.note_core_held_fire(key, f, qty, (&order_client_ids, &closes), engine_index);
                // …and the sweep reads how that order ended: a refused or part-filled close re-arms the
                // stop (`core_held.rs`).
                self.track_fired_stop(key, f, &closes, armed, named);
            }
            if past_position > 1e-12 {
                self.release_past_position(key, f, armed, route, engine_index, past_position, now);
            }
            self.hot.dirty = true;
        }
    }

    /// Send one order of a fire: the write-ahead record, which carries exactly what is sent because replay
    /// re-applies it, then the ONE live path, and the arming mount owns what it minted. The order client ids it minted,
    /// and their numbers.
    ///
    /// How often: once per order a fired conditional sends.
    fn release_fired(
        &mut self,
        f: &crate::emulator::OrderEmulationFire,
        armed: Option<OrderEmulationArmRoute>,
        route: EngineRoute,
        mut req: Box<OrderRequest>,
        now: i64,
    ) -> (Vec<OrderClientId>, Vec<OrderCoreId>) {
        // A strategy's arm on ANOTHER account than its mount's route resolves (a leg named by its account,
        // decision 0293) names that account on the order it releases: a replay lowers a mount's fire as the
        // mount's (`replay_tail`), and the account is what lands it on the arm's engine there too. Every other
        // fire's order is what it was.
        if let Some(a) = armed
            && let Some(m) = a.mount
            && req.account.is_none()
            && m < self.hot.mounts.len()
        {
            req.account = self.mount_row_account(m, req.venue, a.engine);
        }
        // The engine the arm fires onto (`None` for an arm with no recorded engine, which fires
        // through the payload route below and replays through it, and for no journal).
        let rk = if self.cold.journal.is_some() {
            armed.and_then(|a| self.journal_replay_route_key(a.engine))
        } else {
            None
        };
        // the record names the arm by its key: nothing is rendered
        if let Some(j) = self.cold.journal.get_mut() {
            j.append_conditional_fire(now, f.arm, f.trigger_price, &req, rk)
                .expect("journal append");
            self.cold.journaled_since_snap += 1;
        }
        let limit_close = (req.reduce_only && req.order_type == vike_model::OrderType::Limit)
            .then(|| self.route_of_venue(route, req.venue))
            .flatten();
        // A strategy's fire is the strategy's order in its id too (`S` and its code, decision 0270), though it
        // lowers on its arm's engine: the arm's mount is the mint's owner for this one submit.
        self.hot.order_client_id_owner = armed.and_then(|a| a.mount);
        let (order_client_ids, numbers) = self.apply_intent_numbered(
            OrderIntent::Submit(req),
            now,
            OrderCancelIntent::Unspecified,
            route,
        );
        self.hot.order_client_id_owner = None;
        // A reduce-only LIMIT this fire released is netted by the next core-held fire on its position
        // whether or not it crosses (`core_held_closes_in_flight`). Pruned to the live ones here.
        if limit_close.is_some() {
            self.note_fired_limit_closes(&numbers);
        }
        // ⚠ THE ARMING MOUNT OWNS THE ORDER IT RELEASED. A stop is the strategy's own order
        // exactly as a `Submit` is, but it lowers through `apply_intent_routed` with no mount,
        // so `apply_strategy_intent`'s mount write (`OrderFacts::mount`) never sees it: without this write
        // its fill books into no ledger and `mount_for_order` misses. The arm remembered its mount
        // (`OrderEmulationArmRoute::mount`) for this write; an
        // operator's arm has none and stays unattributed. The same write
        // `vike_journal::fold::fold_order_client_id_mounts` reproduces from the journal's `OrderEmulationArmed`.
        if let Some(mount) = armed.and_then(|a| a.mount) {
            // what an arm a placing verb made releases is filed under the id the strategy holds for the stop
            // (decision 0313), so its events and fills are heard as the stop's
            let owned = armed.and_then(|a| a.id).map(|id| (id, ""));
            // by number: the submit's numbers are its returned orders', by position (`lower_strategy_with`'s rule; a
            // lowering nested in its pump numbers into none of them). A test-build check of the rule.
            debug_assert!(
                numbers.len() >= order_client_ids.len(),
                "every order a fire returns is numbered"
            );
            for &order in numbers.iter().take(order_client_ids.len()) {
                self.own_order_client_id(order, mount, owned);
            }
        }
        (order_client_ids, numbers)
    }

    /// Remember the `orders` (by number) of a reduce-only LIMIT a fire released ([`CoreCold::fired_limit_closes`]),
    /// dropping the remembered ones that are no longer live.
    ///
    /// How often: once per fire that released a reduce-only limit.
    #[cold]
    #[inline(never)]
    fn note_fired_limit_closes(&mut self, orders: &[OrderCoreId]) {
        let mut kept = std::mem::take(&mut self.cold.fired_limit_closes);
        kept.retain(&mut |order| self.status_of_number(order).is_some_and(|s| s.is_live()));
        for &order in orders {
            kept.insert(order);
        }
        self.cold.fired_limit_closes = kept;
    }

    /// The part of a stop larger than its position, which opens the other way: a plain market behind the close,
    /// so a queue's age check can still refuse it, and alone. The gate at the send cannot judge it: it still reads the whole
    /// position (the close has not filled), so it takes this for a covered reduce up to the position's size and for too small
    /// a flip past it. So the engine asks the gate first, on the flat book the close leaves
    /// (`Engine::denial_past_close`): every ceiling of an opening order, a halted or reducing account among them. A
    /// refused part is left out and said. The close has already gone, and no record is written, so a replay, which never
    /// re-decides a fire, sends the close alone too. The same judgement takes a stop whose position the closes already in
    /// flight cover WHOLE (`submit_fired`: it sent no close, so the opening order is all of it). `true` = sent.
    ///
    /// How often: once per fired stop larger than its position, or whose position the closes in flight cover whole.
    #[inline(never)]
    fn release_past_position(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &crate::emulator::OrderEmulationFire,
        armed: Option<OrderEmulationArmRoute>,
        route: EngineRoute,
        engine_index: Option<usize>,
        qty: f64,
        now: i64,
    ) -> bool {
        let req = fired_request(key, f, qty, false, now);
        let Some(why) = engine_index.and_then(|e| self.engine_mut(e).denial_past_close(&req, now))
        else {
            self.release_fired(f, armed, route, req, now);
            return true;
        };
        // a denied verdict always carries its refusal (`vike_risk::RiskVerdict::denied`)
        let refusal = why.refusal.unwrap_or(vike_risk::RefusalExecutionRisk::Plain {
            denial: vike_model::RefusalOrderDenial::Unstated,
        });
        let arm_id = self.name_of_key(f.arm);
        let (arm, venue, symbol) = (arm_id.clone(), key.venue, key.symbol);
        let note = if qty + 1e-12 >= f.qty {
            NoteCoreHeldStopArm::FirePastPositionClosing { arm, venue, symbol, qty, refusal }
        } else {
            NoteCoreHeldStopArm::FirePastPositionLarger { arm, venue, symbol, qty, refusal }
        };
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        tracing::warn!(target: "vike_core::core", arm_id = %arm_id, venue, symbol, "{note}");
        self.say_held_stop_arm(&note);
        false
    }

    /// The quantity a core-held reduce-only stop sends when it fires, or why there is nothing to send:
    /// `min(armed qty, |position| less the reduce-only MARKET closes already out)` of `engine`'s book in
    /// `symbol`, and only while a position is open on the side the stop closes
    /// ([`vike_model::closed_or_turned`]: a flat book, a dust one, or a position on the side the
    /// stop would add to, reduces nothing). The room is [`vike_model::reduce_only_room`], the paper
    /// book's too; both read the one dust boundary, `vike_model::POSITION_TOLERANCE`.
    ///
    /// **The closes already in flight are taken off** ([`Self::closes_in_flight`], the netting the margin
    /// call and the budget latch's flatten do). The position is the node's FOLDED book, so a flatten, a
    /// margin call's liquidation or a first fired stop still waiting for its fill leaves it whole, and a
    /// second full-size close beside it is admitted (the gate nets in-flight closes only against a FLAT
    /// book); on a venue that sends no reduce-only flag (dukascopy, fxcm netting, polymarket) the two
    /// closes add up to more than the position and the position flips.
    ///
    /// **Why a cap and not the bare flag.** `vike_risk::RiskGate` trusts a bare `reduce_only` while an
    /// engine is `Reducing` (the drawdown latch), and five venues (fxcm, ibkr, alpaca, dukascopy,
    /// polymarket) put no such flag on the wire while oanda's `REDUCE_ONLY` is cut at the SIDE it closes
    /// (on a hedging account not the node's net), so a flagged stop on a flat or smaller book would be
    /// admitted and then OPEN a position. With the quantity clamped to the book, the order IS a covered
    /// reduce (`vike_model::is_covered_reduce`) on merit under `Reducing` and `Halted`, whatever the
    /// venue does with the flag, and it is the figure the gate judges with
    /// (`Engine::gate_position_size_of_key`). It also stops a STALE stop (the position was closed by
    /// another order) from opening one. The book is the arm's own account's: venue-agnostic.
    ///
    /// How often: once per fired core-held reduce-only stop.
    fn core_held_fire_quantity(
        &self,
        engine: usize,
        symbol: vike_marketdata::Symbol,
        side: i32,
        armed_quantity: f64,
    ) -> Result<f64, NoteCoreHeldStopArmId> {
        let position = self.engine(engine).gate_position_size_of_key(symbol);
        // the two drops are told apart before the closes in flight are gathered: nothing faces the stop, or they cover it
        if vike_model::closed_or_turned(side, position) {
            return Err(NoteCoreHeldStopArmId::FireDroppedNoPosition);
        }
        let in_flight = self.core_held_closes_in_flight(engine, &symbol, side);
        let room = vike_model::reduce_only_room(side, position, in_flight)
            .ok_or(NoteCoreHeldStopArmId::FireDroppedClosesCover)?;
        Ok(armed_quantity.min(room))
    }

    /// A core-held reduce-only stop fired with nothing to send (`why`, the id of the drop's line): nothing is sent.
    /// Journals the existing [`vike_journal::JournalRecord::OrderEmulationDisarmed`] (the arm already left its book
    /// at the fire, and `vike_journal::fold::fold_conditionals` removes an arm on that record, so a restart cannot resurrect it)
    /// and says so on the ring and the log, naming the arm.
    ///
    /// How often: once per fired core-held stop with nothing to send.
    #[inline(never)]
    fn drop_core_held_fire(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &crate::emulator::OrderEmulationFire,
        why: NoteCoreHeldStopArmId,
        now: i64,
    ) {
        self.journal_conditional_disarmed(now, f.arm);
        let arm_id = self.name_of_key(f.arm);
        let (arm, venue, symbol, trigger) =
            (arm_id.clone(), key.venue, key.symbol, f.trigger_price);
        let note = if why == NoteCoreHeldStopArmId::FireDroppedNoPosition {
            NoteCoreHeldStopArm::FireDroppedNoPosition { arm, venue, symbol, trigger }
        } else {
            NoteCoreHeldStopArm::FireDroppedClosesCover { arm, venue, symbol, trigger }
        };
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        tracing::warn!(
            target: "vike_core::core",
            arm_id = %arm_id,
            venue,
            symbol,
            "{note}"
        );
        self.say_held_stop_arm(&note);
        self.hot.dirty = true;
    }

    /// A core-held reduce-only stop FIRED and its capped market (`qty`) was handed to engine `engine_index`:
    /// say so on the ring and the log, naming the arm and the order (`sent`: the texts the submit returned, for the
    /// words, and its numbers, which lead with the returned orders' own and are what is asked), because the arm is spent
    /// from this instant and the order's own refusal line (a gate veto, a stopped account, the venue's
    /// reject) names only the order client id. If the order is ALREADY terminal (refused synchronously) the line
    /// says the position is UNPROTECTED; a refusal that comes later is the order client id's own line, and a
    /// partial fill leaves the rest bare in the same way.
    ///
    /// How often: once per fired core-held stop that sent its close.
    #[inline(never)]
    fn note_core_held_fire(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &crate::emulator::OrderEmulationFire,
        qty: f64,
        (order_client_ids, numbers): (&[OrderClientId], &[OrderCoreId]),
        engine_index: usize,
    ) {
        let registry = &self.engine(engine_index).registry;
        let refused = order_client_ids.is_empty()
            || numbers.iter().take(order_client_ids.len()).any(|&order| {
                registry.status_of(&self.key_of_leg(order)).is_some_and(|s| !s.is_live())
            });
        let arm_id = self.name_of_key(f.arm);
        let (arm, trigger, side) = (arm_id.clone(), f.trigger_price, vike_model::side_word(f.side));
        let (venue, symbol) = (key.venue, key.symbol);
        // the order it sent (none: refused at once), and whether that order is already refused
        let sent = (!order_client_ids.is_empty()).then(|| List::texts(order_client_ids));
        let note = match (f.limit, sent) {
            (None, None) => {
                NoteCoreHeldStopArm::FiredNoOrder { arm, trigger, side, qty, venue, symbol }
            }
            (None, Some(sent)) if refused => {
                NoteCoreHeldStopArm::FiredRefused { arm, trigger, side, qty, venue, symbol, sent }
            }
            (None, Some(sent)) => {
                NoteCoreHeldStopArm::FiredSpent { arm, trigger, side, qty, venue, symbol, sent }
            }
            (Some(limit), None) => NoteCoreHeldStopArm::FiredLimitNoOrder {
                arm,
                trigger,
                side,
                qty,
                venue,
                symbol,
                limit,
            },
            (Some(limit), Some(sent)) if refused => NoteCoreHeldStopArm::FiredLimitRefused {
                arm,
                trigger,
                side,
                qty,
                venue,
                symbol,
                limit,
                sent,
            },
            (Some(limit), Some(sent)) => NoteCoreHeldStopArm::FiredLimitSpent {
                arm,
                trigger,
                side,
                qty,
                venue,
                symbol,
                limit,
                sent,
            },
        };
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        tracing::warn!(
            target: "vike_core::core",
            arm_id = %arm_id,
            venue,
            symbol,
            "{note}"
        );
        self.say_held_stop_arm(&note);
    }
}

/// One order of a fire: a MARKET, or the LIMIT at [`crate::emulator::OrderEmulationFire::limit`] a
/// stop-limit, a limit-if-touched or a trailing-limit releases (never a market for those); its order client id
/// still empty because the mint is `apply_intent_numbered`'s. Built in the box `OrderIntent::Submit` carries it in, so the
/// request is never copied by value on its way to the submit.
///
/// How often: once per order a fired conditional builds (`submit_fired`, `release_past_position`).
fn fired_request(
    key: vike_model::InstrumentKey,
    f: &crate::emulator::OrderEmulationFire,
    qty: f64,
    reduce_only: bool,
    now: i64,
) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        order_client_id: OrderIdKey::EMPTY,
        venue: key.venue,
        symbol: key.symbol,
        side: f.side,
        qty,
        order_type: if f.limit.is_some() {
            vike_model::OrderType::Limit
        } else {
            vike_model::OrderType::Market
        },
        price: f.limit,
        reduce_only,
        timestamp: now,
        ..Default::default()
    })
}
