//! HOT: runs on every step and quote of a usual run (`step_mount_hook`); kept whole: no split without an F0.
//! The non-bar strategy hooks: tick, feed status, flow, mark, reference quote, params.

use super::*;
use vike_errors::List;

/// **A tick step's strategy call**, ONE text for the two tick step bodies, [`CoreThread::step_mount_on_tick`] and a tick
/// run's plain step ([`CoreThread::tick_step_plain`]), expanded in each, as `bar_step_call!` is for the bar's: mount slot
/// `$slot`'s mount and step broker borrowed (`$mounts`, `$mount_brokers`, apart from `$engine`, the `&` engine the
/// strategy reads) under the slot's hold (`broker/slot.rs`'s `SlotHold`: an unwind out of the
/// strategy's call empties the slot, decision 0302), the per-tick figures written, `$call` past warmup (the slot's
/// mount bound as `$mount`, its broker as `$broker`) on `$lane` (`broker/slot.rs`'s `StepLane`: `TickAsked`, or a declared
/// mount's `DeclaredTick` with its legs' quotes), the hold let go. `None` when the slot holds no mount or no broker;
/// else whether the step was quiet (it buffered nothing and read no input: `drain_broker`'s quiet answer, read in place).
macro_rules! tick_step_call {
    (
        $mounts:ident,
        $mount_brokers:ident,
        $engine:ident,
        $cold:ident,
        $slot:ident,
        $symbol:ident,
        $price:ident,
        $now:ident,
        $history:ident,
        $lane:expr,
        |$mount:ident, $broker:ident| $call:expr
    ) => {{
        let (mounts, mount_brokers, engine) = ($mounts, $mount_brokers, $engine);
        let (slot, symbol): (usize, vike_marketdata::Symbol) = ($slot, $symbol);
        let (price, now, history) = ($price, $now, $history);
        let hold = crate::runtime::broker::slot::SlotHold {
            mount: &mut mounts[slot],
            broker: &mut mount_brokers[slot],
        };
        let stepped = match (hold.mount.as_deref_mut(), hold.broker.as_deref_mut()) {
            (Some($mount), Some(mb)) => {
                let b = &mut *mb.broker;
                // the equity is valued when the strategy asks (`$lane`): the field is no answer of this hook's
                b.equity = f64::NAN;
                b.price = price;
                debug_assert!(b.bars.is_empty(), "a parked mount broker holds a series' history");
                let index = history.map_or(0, |h| h.len().saturating_sub(1));
                b.index = index;
                b.now = now;
                // the delay label is the slot's copy, taken when a new label moved the copies (`ready_mount_broker`)
                debug_assert_eq!(b.data_delay, $cold.mount_delays[slot], "slot {slot}'s delay label");
                // what a debug build also writes, as the bar step does, so every read on demand is asserted equal to
                // its field
                if cfg!(debug_assertions) {
                    let (position, average) = engine.position_and_average_of_key(
                        symbol,
                        vike_model::events::PositionSide::Both,
                    );
                    b.set_position(position, average);
                    let value_key = (engine.account.values_epoch(), symbol);
                    if mb.value_seen != Some(value_key) {
                        b.set_contract_value(engine.account.base_value_of_key(symbol));
                        mb.value_seen = Some(value_key);
                    }
                    b.set_quote_rate(engine.account.quote_rate_of(symbol));
                }
                #[cfg(debug_assertions)]
                let lent = mb.broker.ids;
                if index >= *mb.warmup.get_or_insert_with(|| $mount.strategy.warmup()) {
                    let reads = crate::runtime::broker::slot::StepReads {
                        account: &engine.account,
                        limits: &engine.gate.limits,
                        position_key: (
                            vike_model::InstrumentKey { venue: engine.venue, symbol },
                            vike_model::events::PositionSide::Both,
                        ),

                        seen: &mb.position_seen,
                        // a tick's strategy reads the tick's time as `now()`, not a bar's close (`LiveBroker::now`)
                        lane: $lane,
                        history,
                    };
                    let mut $broker = LiveBroker::stepping(&mut mb.broker, reads);
                    #[cfg(debug_assertions)]
                    $broker.debug_check_step_reads();
                    $call;
                }
                // `drain_broker`'s quiet answer, read in place: a step that buffered nothing and read no input
                let b = &*mb.broker;
                #[cfg(debug_assertions)]
                b.debug_check_buffered(lent);
                Some(b.inputs.is_none() && !b.buffers_anything())
            }
            // checked by the caller (the slot's mount) and made by it (its broker, `ready_mount_broker`)
            _ => None,
        };
        // The strategy returned: the slot keeps its mount and its broker (`end_step_drain` takes a broker to drain out
        // of the slot).
        std::mem::forget(hold);
        stepped
    }};
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The tick-lane twin of [`Self::fold_moment`] for a SUB-BAR update (quote/trade/book): `bid` and `ask`
    /// are the quote's or the book's top, a trade print's price twice (the arm wrote the pair's price into its
    /// account first, `CoreThread::write_tick_price`); fires the tick-lane conditionals on their SIDES (a sell on the
    /// bid, a buy on the ask: owner, 2026-11-15), then — for EVERY mount on this (venue, symbol), in mount order — runs `dispatch`
    /// over that mount's own `LiveBroker` snapshot and drains its submissions through the one live
    /// path before the next mount steps. No bar is appended and the OMS event-fold path is
    /// untouched, so this is parity-neutral (net-new Rust surface, no Python twin). Mirrors
    /// `MseCore`'s tick dispatch on the backtest side.
    ///
    /// The pair is its tick ROW (`runtime/tick_rows.rs`, the caller's [`Self::tick_row`]): its account, its kept board
    /// cell and its audience, read by number, so a tick compares no venue or symbol text. `_lane` is the tick's lane, a
    /// zero-sized tag ([`crate::emulator::TickLane`]): the armed book's lane order reads it, and the fold pays nothing.
    pub(crate) fn drive_strategy_tick<L: crate::emulator::TickLane>(
        &mut self,
        row: usize,
        bid: f64,
        ask: f64,
        now: i64,
        _lane: L,
        mut dispatch: impl FnMut(&mut Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, &mut LiveBroker),
    ) {
        // The mid the account mark and the strategies' price read: `TickQuote::mid`'s and `L2Book::mid`'s own
        // `(bid + ask) / 2`, and exactly a print's price when the two are one.
        let price = (bid + ask) / 2.0;
        // The tick's price is already in its account's one store (the arm's `write_tick_price`, before anything read it).
        // Phase C (opt-in): intra-bar conditional triggering off the tick lanes —
        // the fidelity upgrade Python's bar-close book lacks (conditionals.py). `tick_conditionals`
        // is the profile's `guards.conditionals_on_ticks` OR an operator's core-held stop resting
        // (a stop checked per closed bar is no protection): one bool load, as the config read was.
        // ⚠ Not under the row's account on purpose: the account is the venue's DEFAULT engine taking the
        // price (it must accept the symbol), but the books are keyed `(venue, symbol)` and an arm
        // fires onto ITS OWN account (`cond_engine`), so a stop armed onto a labelled account for a
        // symbol the default engine does not hold (an admitted one, decision 0174) must still see
        // the venue's tick. Under it such a stop never fired, silently.
        if self.rare & RARE_TICK_CONDITIONALS != 0 {
            let r = &self.hot.tick_rows[row];
            let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
            self.fire_conditionals_at_quote(key, bid, ask, now, L::LANE);
        }
        // EVERY mount that hears this tick (`Audience::Tick` says who and why), in mount order, not
        // the first: two mounts may share one (venue, symbol), and a first-match lookup here ran only
        // the first mount's tick hook (bug D in
        // `crates/vike-core/src/runtime/tests/multi_mount.rs`).
        //
        // The hearers are the row's (`TickRow::audience`), the tick table's row (`tick_audience_of`, which
        // `rebuild_tick_audience` builds from that same rule) as it stood at the row's plan, rather than the rule asked of
        // every slot: this lane runs per market message on the fold thread, and a row costs the same at any mount count
        // while a scan pays for every mount that does NOT hear the tick (decision 0110's measurement). No `p99 < 10µs`
        // gate harness reaches this lane (the gated harnesses feed only fills, with nothing mounted);
        // `crates/vike-core/tests/runtime_latency.rs`'s `book_lane_hop_mounted` and `book_lane_burst_n` are its ungated
        // instruments. Read by index, so the loop steps mounts through `&mut self`: nothing in a step moves a row (only
        // the row's next tick resolves it again).
        //
        // ⚠ The `is_some()` re-check is LOAD-BEARING, not redundant. A strategy that panics inside
        // `step_mount_on_tick` unwinds through the slot's hold (`broker/slot.rs`'s `SlotHold`), which
        // empties the slot; `run_loop.rs`'s `handle` catches it, enters safe-state, and the core keeps
        // dispatching with that slot `None` and NO table rebuild, so the table lists a slot the rule
        // rejects. The re-check keeps the empty slot out of the step, so every mount listed after it still
        // hears the tick (and safe-state is not re-entered on every tick). Do not remove it
        // (`the_tick_lane_skips_a_slot_left_empty_by_a_hook_panic` pins it).
        //
        // A core where some mount declared a leg steps its hearers out of this line (`drive_declared_tick`), so the
        // loop below carries no declared copy: its call inside the loop laid the fold out anew (F0 2026-12-15:
        // tick-core-msg-streams +2.00 instructions a quote).
        if self.rare & RARE_MOUNT_MULTI != 0 {
            self.drive_declared_tick(row, price, now, &mut dispatch);
            return;
        }
        let mut k = 0;
        while let Some(&index) = self.hot.tick_rows[row].audience.get(k) {
            k += 1;
            if self.hot.mounts[index].is_some() {
                self.step_mount_on_tick(index, row, k - 1, price, now, &mut dispatch);
            }
        }
    }

    /// [`Self::drive_strategy_tick`] for an L2 book, the book lent by its `Arc` to the row's hearers meanwhile
    /// ([`LiveBroker::lending_l2_book`]: a hearer that keeps it, a sandboxed mount, copies no level). Once per book, and
    /// only when the row has a hearer. Out of line and called as the book arm called the drive: a lend around the drive
    /// inside `dispatch` moved its registers (+2 instructions a message-door quote, F0 2026-12-17), and a lend inside
    /// each hearer's call cost every hearer two atomics (+170 ns a book at 20 hearers, latency A/B 2026-12-17).
    #[inline(never)]
    pub(crate) fn drive_book_tick(
        &mut self,
        row: usize,
        bid: f64,
        ask: f64,
        now: i64,
        book: &std::sync::Arc<vike_marketdata::L2Book>,
    ) {
        let drive = |core: &mut Self| {
            core.drive_strategy_tick(row, bid, ask, now, crate::emulator::BookTick, |s, ctx| {
                s.on_l2_book(ctx, book)
            })
        };
        if self.hot.tick_rows[row].audience.is_empty() {
            drive(self)
        } else {
            LiveBroker::lending_l2_book(book, || drive(self))
        }
    }

    /// [`Self::drive_strategy_tick`]'s hearers on a core where some mount declared a leg: the same loop, each slot's
    /// own declaration picking its step's copy ([`Self::step_declared_on_tick`]). Cold: out of every single-symbol
    /// core's tick.
    #[cold]
    #[inline(never)]
    fn drive_declared_tick(
        &mut self,
        row: usize,
        price: f64,
        now: i64,
        dispatch: &mut impl FnMut(
            &mut Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
            &mut LiveBroker,
        ),
    ) {
        let mut k = 0;
        while let Some(&index) = self.hot.tick_rows[row].audience.get(k) {
            k += 1;
            if self.hot.mounts[index].is_some() {
                self.step_declared_on_tick(index, row, k - 1, price, now, dispatch);
            }
        }
    }

    /// [`Self::drive_strategy_tick`] by the pair's TEXT, for the white-box suites that drive the lane directly: the
    /// names typed, the row found and the price written as a quote's arm does both.
    #[cfg(test)]
    pub(crate) fn drive_strategy_tick_named(
        &mut self,
        venue: &str,
        symbol: &str,
        bid: f64,
        ask: f64,
        now: i64,
        dispatch: impl FnMut(&mut Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, &mut LiveBroker),
    ) {
        let venue = vike_model::Venue::from_word(venue).expect("a venue word");
        let row =
            self.tick_row(self.hot.tick_row_last, venue, vike_marketdata::Symbol::from(symbol));
        self.write_tick_price(row, vike_execution::price_board::TickPrice::Quote { bid, ask }, now);
        self.drive_strategy_tick(row, bid, ask, now, crate::emulator::QuoteTick, dispatch);
    }

    /// [`Self::drive_strategy_tick`]'s step for ONE subscribed mount, the bar step's twin
    /// (`CoreThread::step_mount_on_bar_over`): the slot's own kept broker, borrowed IN its slot with the slot's mount
    /// (`ready_mount_broker`: its copies and ledger taken again only when they moved), over the mount's own engine and
    /// the closed-bar history `on_bar` would see for the pair at the mount's interval (lent by borrow,
    /// `StepReads::history`), `dispatch` past warmup, then its orders drained (`end_step_drain`, a tick that
    /// buffered something or read an input, or a declared mount's). The
    /// strategy's `warmup()` is read ONCE per broker, as a bar step reads it (the owner's «warmup тики да»,
    /// 2026-11-30); the position, the contract value and the quote rate are read when the strategy asks
    /// (`StepReads`, as a bar step's), the grid is the slot's copy (`refresh_mount_trading`), and the equity is read
    /// when asked too (`StepLane::TickAsked`). `row` is the pair's tick row.
    /// As the bar step, what it does on every tick is field reads and writes and what it does rarely is out of its line
    /// (`lend_step_extras`, `end_step_drain`; F0 2026-12-02: +2 instructions a quote the register allocator's to give
    /// as edits elsewhere moved it). `hearer` is the slot's place in the row's audience, where the row keeps the
    /// series it lends (`runtime/tick_rows.rs`'s `TickRow::series`): read by number, no map asked per tick. A
    /// DECLARED mount's step (its tables and its legs' quotes) is its own copy, out of line
    /// ([`Self::step_declared_on_tick`], on a core where some mount declared a leg), so every other mount's carries
    /// none of it.
    fn step_mount_on_tick(
        &mut self,
        slot: usize,
        row: usize,
        hearer: usize,
        price: f64,
        now: i64,
        dispatch: &mut impl FnMut(
            &mut Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
            &mut LiveBroker,
        ),
    ) {
        debug_assert!(
            self.rare & RARE_MOUNT_MULTI == 0,
            "a declared core steps its ticks out of line"
        );
        self.step_mount_on_tick_as::<false>(slot, row, hearer, price, now, dispatch);
    }

    /// [`Self::step_mount_on_tick`] on a core where some mount declared a leg (`drive_declared_tick`): the slot's own
    /// declaration picks its copy. Cold: out of every single-symbol core's tick.
    #[cold]
    #[inline(never)]
    fn step_declared_on_tick(
        &mut self,
        slot: usize,
        row: usize,
        hearer: usize,
        price: f64,
        now: i64,
        dispatch: &mut impl FnMut(
            &mut Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
            &mut LiveBroker,
        ),
    ) {
        if self.hot.mount_symbols[slot].is_empty() {
            self.step_mount_on_tick_as::<false>(slot, row, hearer, price, now, dispatch);
        } else {
            self.step_mount_on_tick_as::<true>(slot, row, hearer, price, now, dispatch);
        }
    }

    /// [`Self::step_mount_on_tick`]'s body, `DECLARED` whether the slot's mount declared legs: its bar rows and leg
    /// values lent, and its legs' positions and prices answered at the ask (`StepLane::DeclaredTick`).
    /// `inline(always)`: the body of its one caller each copy, as before; with the declared copy's legs in the one body
    /// F0 2026-12-14 read tick-core-msg 0 +8.00 instr/quote.
    #[inline(always)]
    fn step_mount_on_tick_as<const DECLARED: bool>(
        &mut self,
        slot: usize,
        row: usize,
        hearer: usize,
        price: f64,
        now: i64,
        dispatch: &mut impl FnMut(
            &mut Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
            &mut LiveBroker,
        ),
    ) {
        if self.mount_is_stopped(slot) || self.hot.mounts[slot].is_none() {
            return;
        }
        // start, status, hook (decision 0305): the tell's policy may stop the mount, its hook may empty the slot (a
        // start asks for the tell, so a mount neither started nor told is as it was)
        self.ensure_mount_started(slot, now);
        let told = self.rare & RARE_STATUS_TELL != 0;
        self.tell_status_if_due(now);
        // (a start asks for the tell, so `told` holds after one): a mount deaf to ticks is in the tick table only to be
        // started and told on its first tick (`rebuild_tick_audience`), never stepped
        if told && (self.mount_is_stopped(slot) || !self.mount_hears_ticks(slot)) {
            return;
        }
        // the slot as the tell left it: an emptied one steps nothing
        if self.hot.mounts[slot].is_none() {
            return;
        }
        let (venue, symbol) = (self.hot.tick_rows[row].venue, self.hot.tick_rows[row].symbol);
        // the mount's OWN engine (`EngineRoute::Mount`), else the venue's (`route_of`'s rule), by the venue's value
        let engine_index = self.route_of_venue(EngineRoute::Mount(slot), venue).unwrap_or(0);
        // the step sees the SAME closed-bar history on_bar would (the pair's series at the mount's interval): read off
        // the row's plan by number (`TickRow::series`), only once a series is filed
        let series = if self.hot.bars.is_empty() {
            None
        } else {
            let id = self.hot.tick_rows[row].series[hearer];
            (id != u32::MAX).then_some(id as usize)
        };
        let declared = DECLARED;
        debug_assert_eq!(
            declared,
            self.rare & RARE_MOUNT_MULTI != 0 && !self.hot.mount_symbols[slot].is_empty(),
            "slot {slot}'s tick step copy"
        );
        // a tick's hearer sits on the tick's venue (`Audience::Tick`): the drain's is the mount's own
        debug_assert_eq!(
            self.hot.mounts[slot].as_ref().map(|m| m.venue),
            Some(venue),
            "a tick steps a mount on its own venue"
        );
        // The slot's own broker, its slow reads current, in its slot; below, what moves per tick.
        self.ready_mount_broker(slot);
        // A DECLARED mount's per-symbol tables and a mount's inputs as of the tick, lent out of this line; a mount with
        // neither keeps its broker's empty.
        if self.step_has_extras(slot, declared) {
            self.lend_step_extras(slot, declared, now, false);
        }
        // The step's borrows, apart, as the bar step's (`step_mount_on_bar_over`): the slot's mount and its broker
        // under the slot's hold (`broker/slot.rs`'s `SlotHold`), the engine the strategy reads and the series' history;
        // a declared mount's legs' positions and prices answered at the ask (`StepLegQuotes`, off the slot's rows the
        // lend made ready).
        let CoreThread {
            hot: CoreHot { mounts, mount_brokers, engine, extra_engines, bars, config, .. },
            cold,
            ..
        } = &mut *self;
        let primary = &*engine;
        let (engine, seed) = if engine_index == 0 {
            (primary, config.seed_cash)
        } else {
            let (seed, engine) = &extra_engines[engine_index - 1];
            (engine, *seed)
        };
        // the step's engine's strategy equity, valued when its strategy asks (`TickAsked`, `DeclaredTick`): valued
        // before every call it cost a quote 43 instructions flat and ~120 holding a position (callgrind, `tick-core`);
        // the broker's `equity` field is left NaN, which a tick step's drain (`DrainVenue::Mount`) reads not
        let asked = StepEquity::of(engine, seed, &config.price_config);
        let legs = declared.then(|| StepLegQuotes {
            equity: StepEquity::of(engine, seed, &config.price_config),
            rows: &cold.mount_view_rows[slot].1[..],
            primary,
            extras: &extra_engines[..],
            config: &config.price_config,
            skip: None,
        });
        // the series' history is lent to the call by borrow (`StepReads::history`); before the series' first bar, or
        // with none, the broker's own empty history stands
        let history = series.map(|id| &bars[id].closed);
        let stepped = tick_step_call!(
            mounts,
            mount_brokers,
            engine,
            cold,
            slot,
            symbol,
            price,
            now,
            history,
            match &legs {
                Some(legs) => crate::runtime::broker::slot::StepLane::DeclaredTick(legs),
                None => crate::runtime::broker::slot::StepLane::TickAsked(&asked),
            },
            |mount, broker| dispatch(mount.strategy.boxed_mut(), &mut broker)
        );
        // A quiet step (it buffered nothing and read no input) leaves nothing to publish, as a quiet tell leaves none
        // (`tell_statuses`): the tick's price marked the core as its pair asks (`write_tick_price`), and nothing else
        // moved. Anything else drains, which marks the core.
        let Some(quiet) = stepped else { return };
        if !quiet || declared {
            self.end_step_drain(
                slot,
                quiet,
                declared,
                DrainVenue::Mount,
                None,
                symbol,
                move |_, _| now,
            );
        }
    }

    /// [`Self::step_mount_on_tick`] for a hearer of a tick run's PLAIN quote (`runtime/dispatch.rs`'s
    /// `fold_quote_plain`, while the run's word `run_quote_owes` is zero): the mount started and told, on the primary
    /// engine, no series filed, no tables or inputs to lend, so the step is the slot's broker made current and the
    /// strategy call (`tick_step_call!`, the same text), the account's strategy equity valued when its strategy asks
    /// (`StepLane::TickAsked`, as a plain bar step's `BarAsked`): valued before every call it cost a quote 43
    /// instructions flat and ~120 holding a position (callgrind, `tick-core`). The broker's `equity` field is left NaN,
    /// as `bar_step_call!` leaves a step that asked none: a tick step's drain reads it not. `true` when the step was
    /// quiet and so ended here; `false` when its strategy buffered something, whose end the caller hands to
    /// [`Self::quote_plain_rest`].
    pub(crate) fn tick_step_plain(
        &mut self,
        slot: usize,
        row: usize,
        price: f64,
        quote: &vike_marketdata::TickQuote,
    ) -> bool {
        let now = quote.timestamp;
        let (venue, symbol) = (self.hot.tick_rows[row].venue, self.hot.tick_rows[row].symbol);
        debug_assert!(
            self.hot.mounts[slot].is_some() && !self.mount_is_stopped(slot),
            "a tick step's caller skips an empty or stopped slot"
        );
        debug_assert!(
            self.rare & RARE_STATUS_TELL == 0
                && self.hot.mount_policy.get(slot).is_none_or(|p| p.started),
            "a plain tick step starts and tells nothing"
        );
        debug_assert!(
            self.hot.bars.is_empty()
                && self.rare & RARE_MOUNT_MULTI == 0
                && !self.step_has_extras(slot, false),
            "a plain tick step finds no series and lends nothing"
        );
        debug_assert_eq!(
            self.route_of_venue(EngineRoute::Mount(slot), venue).unwrap_or(0),
            0,
            "a plain tick step's mount trades on the primary"
        );
        debug_assert_eq!(
            self.hot
                .engine
                .sizing_equity(self.hot.config.seed_cash, &self.hot.config.price_config)
                .to_bits(),
            self.broker_equity(0).to_bits(),
            "a plain tick step's equity is the account's"
        );
        debug_assert_eq!(
            self.hot.mounts[slot].as_ref().map(|m| m.venue),
            Some(venue),
            "a tick steps a mount on its own venue"
        );
        self.ready_mount_broker(slot);
        let CoreThread { hot: CoreHot { mounts, mount_brokers, engine, config, .. }, cold, .. } =
            &mut *self;
        let engine = &*engine;
        let history: Option<&BarHistory> = None;
        let asked = StepEquity::of(engine, config.seed_cash, &config.price_config);
        let stepped = tick_step_call!(
            mounts,
            mount_brokers,
            engine,
            cold,
            slot,
            symbol,
            price,
            now,
            history,
            crate::runtime::broker::slot::StepLane::TickAsked(&asked),
            |mount, broker| mount.strategy.on_tick_quote(&mut broker, quote)
        );
        // quiet: nothing to publish, as `step_mount_on_tick`'s quiet step; no mount or no broker: the strategy was not
        // called, as that step returns
        stepped != Some(false)
    }

    /// The rest of a tick run's plain quote that stopped being plain (`runtime/dispatch.rs`'s `fold_quote_plain`),
    /// today's fold from where it stopped: after the primary's paper book made an event on it (`from` `None`:
    /// `quote_paper_books`' pump, deliveries and stops, then every hearer, [`Self::drive_strategy_tick`]), or after
    /// hearer `from`'s strategy buffered something (that step's drain, then the hearers after it, as
    /// `drive_strategy_tick` steps them). ONE function both call, so the plain line copies neither.
    pub(crate) fn quote_plain_rest(
        &mut self,
        row: usize,
        quote: &vike_marketdata::TickQuote,
        from: Option<usize>,
    ) {
        let (bid, ask, ts) = (quote.bid, quote.ask, quote.timestamp);
        let mut dispatch = |s: &mut Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
                            ctx: &mut LiveBroker| {
            s.on_tick_quote(ctx, quote)
        };
        // the reference lane `fold_quote` ends in has no mount (the word), and nothing a quote folds adds one
        debug_assert!(
            self.rare & RARE_MOUNT_REF == 0,
            "a plain quote's pair has no reference lane"
        );
        let Some(k) = from else {
            self.pump_client();
            self.dispatch_applied_fills();
            if self.rare & RARE_EMULATED_ARMS != 0 {
                let r = &self.hot.tick_rows[row];
                let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
                self.fire_paper_conditionals(key, bid, ask, ts);
            }
            self.drive_strategy_tick(row, bid, ask, ts, crate::emulator::QuoteTick, dispatch);
            return;
        };
        let (slot, symbol) = (self.hot.tick_rows[row].audience[k], self.hot.tick_rows[row].symbol);
        self.end_step_drain(slot, false, false, DrainVenue::Mount, None, symbol, move |_, _| ts);
        let price = (bid + ask) / 2.0;
        let mut j = k + 1;
        while let Some(&index) = self.hot.tick_rows[row].audience.get(j) {
            j += 1;
            if self.hot.mounts[index].is_some() {
                self.step_mount_on_tick(index, row, j - 1, price, ts, &mut dispatch);
            }
        }
    }

    /// ONE mount's step on a non-bar lane, the body every hook in this file shares: its
    /// [`LiveBroker`] over the mount's own engine (`EngineRoute::Mount`, else the primary; per
    /// MOUNT, because two mounts on one pair may name two accounts) and the closed-bar history
    /// `on_bar` would see for the mount's own `(venue, symbol)` at its interval, `hook` over the TAKEN
    /// mount, the slot restored, then its orders drained on that pair at `now`. Every hook lane steps a mount on its
    /// own pair, so the pair is the one filed by number where the mount entered ([`Self::mount_v`]): no hook reads its
    /// text. `price: None` is that engine's standing mark of the pair, else 0.0 (no price rides a status
    /// change, a toxicity reading, a mark of another symbol or a re-tune).
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row. The tick lane runs it per market message, and
    /// every caller held this body inline before it was shared (generic over `hook`, so each caller keeps its own
    /// copy).
    ///
    /// A mount its not-active policy STOPPED hears no hook (`mount_policy.rs`): one `Vec` read. Only the hook is
    /// cut: the market message it rode already moved marks, filled paper and fed every input before this.
    /// The mount hears its lazy `on_start` first, then a trading status that moved or one it was never told
    /// ([`Self::tell_status_if_due`]), then the hook.
    #[inline(always)]
    fn step_mount_hook(
        &mut self,
        mount_slot: usize,
        price: Option<f64>,
        now: i64,
        hook: impl FnOnce(&mut Self, &mut Mount, &mut LiveBroker),
    ) {
        if self.mount_is_stopped(mount_slot) || self.hot.mounts[mount_slot].is_none() {
            return;
        }
        // start, status, hook (decision 0305): the tell's policy may stop the mount, its hook may empty the slot
        self.ensure_mount_started(mount_slot, now);
        self.tell_status_if_due(now);
        if self.mount_is_stopped(mount_slot) || self.hot.mounts[mount_slot].is_none() {
            return;
        }
        self.step_mount_hook_any(mount_slot, price, now, hook);
    }

    /// [`Self::step_mount_hook`] whether or not the mount is stopped: the policy's own `on_stop`, the resume's
    /// `on_start`, and a sandboxed mount's answer to a hook it was asked before its stop. Each one's orders meet the
    /// drain as any hook's, and a stopped mount's opening ones are refused there (`broker_drain.rs`'s `OpeningHold`).
    pub(crate) fn step_mount_hook_any(
        &mut self,
        mount_slot: usize,
        price: Option<f64>,
        now: i64,
        hook: impl FnOnce(&mut Self, &mut Mount, &mut LiveBroker),
    ) {
        let own = self.hot.mounts[mount_slot].as_ref().expect("just found");
        // the mount's own venue, typed (every hook lane steps a mount on its own venue: asserted below), routed by value
        let engine_index =
            self.route_of_venue(EngineRoute::Mount(mount_slot), own.venue).unwrap_or(0);
        // the mount's own instrument, filed by number where it mounted: the series, the mark below, the broker's reads
        // and the drain key by it
        let key = self.mount_v(mount_slot);
        // the step sees the SAME closed-bar history on_bar would (the mount's series): a core with none asks nothing
        let series = self.series_of(key, self.mount_interval(mount_slot));
        let bars_arc = series.map(|id| self.hot.bars[id].closed.clone()).unwrap_or_default();
        let index = bars_arc.len().saturating_sub(1);
        // a hook with no price of its own: the account's mark of the lane's instrument
        let price =
            price.unwrap_or_else(|| self.engine(engine_index).account_mark(key).unwrap_or(0.0));
        // BEFORE the take: `declared_views` reads the mount's own (venue, symbol, interval) out of
        // `self.hot.mounts` (empty tables for a single-symbol mount, hence byte-identical).
        let views = self.declared_views(mount_slot, None);
        let equity = self.broker_equity(engine_index);
        // take/replace so the strategy call can't alias the rest of the core state
        let mut mount = self.hot.mounts[mount_slot].take().expect("just found");
        let engine = self.engine(engine_index);
        // the grid the gate rounds the mount's own symbol's orders on
        let [lot_size, tick_size, min_qty, min_notional] =
            crate::runtime::broker::slot::grid_limits(&engine.gate.limits, || key.symbol);
        let (position, average_price_value) =
            engine.position_and_average_of_key(key.symbol, vike_model::events::PositionSide::Both);
        // Read before `reads` is built, not inside it: a call that follows `views` into the literal must drop the moved
        // tables if it unwinds, and for that cleanup alone the step kept a second copy of them (88 bytes, 12
        // instructions a hook) whenever the compiler knew nothing of what their drop does with the copy's address: a
        // regroup of the crate's codegen units decides that (F0 2026-12-25, the sampled bench's `rules` row).
        let contract_value = engine.account.base_value_of_key(key.symbol);
        let quote_rate = engine.account.quote_rate_of(key.symbol);
        let reads = BrokerReads {
            data_delay: self.cold.mount_delays[mount_slot],
            trading_status: self.cold.mount_trading.get(mount_slot).cloned().unwrap_or_default(),
            inputs: self.inputs_at(mount_slot, now),
            closed_trades: self.hot.mount_closed[mount_slot].clone(),
            views,
            position,
            average_price: average_price_value,
            price,
            equity,
            bars: bars_arc,
            index,
            now,
            contract_value,
            quote_rate,
            lot_size,
            tick_size,
            min_qty,
            min_notional,
        };
        // the slot's own broker: it holds the slot's leverage row, so the hook carries nothing for it
        let mut ctx = self.lend_broker(mount_slot, reads);
        // every hook lane steps a mount on its own pair (`Audience`; the reference lane too): the filed key is the
        // mount's own, and so the drain's
        debug_assert_eq!(mount.venue, key.venue, "a hook steps a mount on its own venue");
        debug_assert_eq!(mount.symbol, key.symbol.as_str(), "a hook's mount is its own symbol");
        hook(self, &mut mount, &mut LiveBroker::new(&mut ctx));
        self.hot.mounts[mount_slot] = Some(mount);
        self.drain_broker(&mut ctx, DrainVenue::Lent, key.symbol, now, mount_slot);
        self.park_broker(mount_slot, ctx);
    }

    /// Mount `slot`'s strategy hears `on_stop` (`start: false`) or `on_start` (`start: true`) over its own broker, its
    /// orders drained as any hook's: the not-active policy's `stop`, which marked the mount stopped first (so its
    /// opening orders are refused at the drain, its covered reduce-only exits pass), and the operator's resume, which
    /// cleared the mark first (`mount_policy.rs`), at `now` (a lazy start's, the first hook's own instant). Cold.
    pub(crate) fn drive_strategy_lifecycle(&mut self, slot: usize, start: bool, now: i64) {
        if self.hot.mounts[slot].is_none() {
            return;
        }
        self.step_mount_hook_any(slot, None, now, |_, mount, ctx| {
            if start {
                mount.strategy.on_start(ctx);
            } else {
                mount.strategy.on_stop(ctx);
            }
        });
    }

    /// Dispatch a feed-health status CHANGE to EVERY strategy mounted on `(venue, symbol)` — the
    /// occasional control-event twin of [`Self::drive_strategy_tick`]. The producer fires a
    /// [`Ingest::StreamStatus`] only on a `StreamStatus` transition (feed up↔down), so this path
    /// is NOT per-market-message: the p99<10µs event fold is untouched (a status change touches no
    /// OMS fold — only the mounted strategy's `on_feed_status` hook + any orders it buffers,
    /// drained through the one live path). No mark is set (a status change carries no price); the
    /// broker's `price` is the standing mark if one exists, else 0.0. NOT warmup-gated — a
    /// disconnect is a safety signal a strategy must always hear (mirroring `on_fill`, which is
    /// likewise unconditional). Phase D: iterates ALL mounts on the pair, so e.g. a 1m and a 5m
    /// mount on the same symbol both hear the same feed-death signal. No-op when nothing is mounted
    /// on the pair. The pair arrives typed and is matched typed ([`Self::mount_hears`] with [`Audience::OwnPair`]).
    pub(crate) fn drive_strategy_feed_status(
        &mut self,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        status: FeedStatus,
    ) {
        let key = vike_model::InstrumentKey { venue, symbol };
        let idxs: Vec<usize> = (0..self.hot.mounts.len())
            .filter(|&i| self.mount_hears(i, key, Audience::OwnPair))
            .collect();
        if idxs.is_empty() {
            return;
        }
        let now = self.core_clock();
        for index in idxs {
            // This lane dispatches the MOUNT's own pair, so the declared legs get their own rows,
            // which matters because a feed death is precisely when a two-leg strategy wants to know
            // what inventory it is holding on the OTHER leg.
            self.step_mount_hook(index, None, now, |_, mount, ctx| {
                mount.strategy.on_feed_status(ctx, status);
            });
        }
    }

    /// **The status comes first** (decision 0305): a trading status that moved, or a mount not yet told (a runtime or
    /// hot mount included), is told before the hook or order event about to run, after the not-active policy
    /// answered the change, as the drain-loop boundary would, and after the mount's lazy `on_start`
    /// (`ensure_mount_started`, asked first at every lane): start, status, hook. `now` is that hook's own instant,
    /// the one its `on_start` ran at. One `bool` read on every hook; the pass is cold.
    pub(crate) fn tell_status_if_due(&mut self, now: i64) {
        if self.rare & RARE_STATUS_TELL != 0 {
            self.tell_status_now(now);
        }
    }

    /// Whether mount `slot`'s strategy hears a quote, a trade or a book (`vike_model::StrategyHears::TICKS`): one deaf
    /// to them is in the tick table only to be started and told (`rebuild_tick_audience`). Cold: a tick step asks it
    /// only past a start or a status tell.
    #[cold]
    #[inline(never)]
    fn mount_hears_ticks(&self, slot: usize) -> bool {
        self.hot
            .mounts
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|m| m.strategy.hears().any(vike_model::StrategyHears::TICKS))
    }

    /// [`Self::tell_status_if_due`]'s cold half: the policy for the changes noted, then the tell.
    #[cold]
    #[inline(never)]
    fn tell_status_now(&mut self, now: i64) {
        if self.rare & RARE_MOUNT_POLICY_DUE != 0 {
            if self.hot.config.replay_core {
                self.drop_mount_policy_due();
            } else {
                self.run_mount_policies();
            }
        }
        self.tell_statuses(now);
    }

    /// **Tell every mount the trading status of each route it trades on** (decision 0305,
    /// `Strategy::on_trading_status`): a mount never told hears every route's CURRENT status (right after its
    /// `on_start`, before its first data hook; a mount not started yet is skipped and told then), and a told one hears each
    /// route whose status changed (by value, `since_ms` included), once, in mount order; its own route first,
    /// then each distinct account a declared leg trades on (decision 0293). EVERY change since its last tell is told, in
    /// the order the cache took them ([`CoreCold::status_queue`], `queue_status_changes`), not only the status standing
    /// now: a halt and its resume between two hooks are both heard, as the simulator tells each point (the owner's В4,
    /// 2026-12-01), the read inside each hook answering the status that hook is told. NOT warmup-gated: a safety signal,
    /// as `on_feed_status`. The copy each mount's hooks READ ([`CoreCold::mount_trading`]) is taken here, so
    /// a hook never reads a status it was not told. Orders the hook buffers drain through the one live path
    /// (`drain_broker`), so one the status refuses is `Denied`, never silent. A slot emptied (an unmount, a
    /// hook's panic) is skipped and its record dropped; a slot its not-active policy stopped is skipped and its record
    /// KEPT, so after `Command::ResumeMount` it hears what moved meanwhile. Run when `status_tell_pending` (set by
    /// every `refresh_status` and a resume): before the next hook or order event of any mount, the first included
    /// ([`Self::tell_status_if_due`]), and at the drain-loop boundary, each AFTER the not-active policy answered the
    /// same change (`run_mount_policies`), as the simulator tells it, and each after the core read its clock; cold,
    /// `O(mounts + legs)`, only when a status moved. Nothing is journaled: the replay core runs no strategy.
    #[cold]
    #[inline(never)]
    pub(crate) fn drive_strategy_trading_status(&mut self) {
        self.tell_statuses(self.core_clock());
    }

    /// [`Self::drive_strategy_trading_status`] at `now`: the boundary's clock, or the hook's own instant. With a change
    /// queued ([`CoreCold::status_queued`]) the tell goes change by change ([`Self::tell_queued_statuses`]); with none
    /// (a start, a resume, a mount change) each slot hears what stands now, slot by slot.
    fn tell_statuses(&mut self, now: i64) {
        if self.cold.status_queued {
            self.tell_queued_statuses(now);
        } else {
            self.tell_standing_statuses(now);
        }
        // then the account rules' cuts this tell was asked for (`broker_drain.rs`'s `tell_orders_resized`)
        if !self.cold.resizes_due.is_empty() {
            self.tell_resizes(now);
        }
    }

    /// [`Self::tell_statuses`] with no change queued: each slot hears what stands now, slot by slot.
    fn tell_standing_statuses(&mut self, now: i64) {
        self.rare &= !RARE_STATUS_TELL;
        let count = self.hot.mounts.len();
        // the copies below move: every mount broker takes its slot's again (`CoreHot::mount_trading_gen`)
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
        self.cold.mount_trading.truncate(count);
        self.cold.mount_told.truncate(count);
        // A hook that buffered nothing leaves nothing to publish: the drain marks the core dirty whatever it
        // drained, and the start tell must not publish an unchanged snapshot (a status change dirtied it already).
        let (dirty_before, mut buffered) = (self.hot.dirty, false);
        for slot in 0..count {
            let current = self.mount_trading_of(slot);
            // a stopped mount keeps the copy it was last told: after its resume it reads nothing it has not heard
            let stopped = self.mount_is_stopped(slot);
            match self.cold.mount_trading.get_mut(slot) {
                Some(_) if stopped => {}
                Some(held) => *held = current.clone(),
                None => self.cold.mount_trading.push(current.clone()),
            }
            if self.cold.mount_told.len() <= slot {
                self.cold.mount_told.push(Vec::new());
            }
            if self.hot.mounts[slot].is_none() {
                self.cold.mount_told[slot] = Vec::new();
                continue;
            }
            // stopped: told nothing until its resume; not started: told right after its lazy `on_start`, at its first
            // hook (`start_mount` leaves the tell due). Either keeps its record, so it hears every route afresh.
            if stopped || self.hot.mount_policy.get(slot).is_some_and(|p| !p.started) {
                continue;
            }
            let told = std::mem::take(&mut self.cold.mount_told[slot]);
            let mut heard = Vec::new();
            for status in current.routes() {
                // the load-bearing re-check: a hook's panic or its stop may have emptied the slot
                if !told.contains(&status) && self.hot.mounts[slot].is_some() {
                    // `_any`: the slot's stop was asked above, and a tell never re-enters itself
                    self.step_mount_hook_any(slot, None, now, |_, mount, ctx| {
                        mount.strategy.on_trading_status(ctx, &status);
                        if ctx.buffers_anything() {
                            buffered = true;
                        } else {
                            // a tell that placed nothing decides nothing: its drain must not move the input
                            // hold's judged instant (`input_hold`) to the tell's clock
                            ctx.inputs = None;
                        }
                    });
                }
                heard.push(status);
            }
            self.cold.mount_told[slot] = heard;
        }
        if !buffered {
            self.hot.dirty = dirty_before;
        }
    }

    /// [`Self::tell_statuses`] with a change queued (the owner's В4, 2026-12-01): every status a slot has not heard,
    /// numbered by the refresh that took it, told change by change and mount by mount within one, as the simulator
    /// tells each point to every mount, the read inside each hook answering the status that hook is told. A first tell
    /// begins at the copy the start took (`take_trading_copy`). Cold: only after a status changed.
    #[cold]
    #[inline(never)]
    fn tell_queued_statuses(&mut self, now: i64) {
        self.rare &= !RARE_STATUS_TELL;
        self.cold.status_queued = false;
        let count = self.hot.mounts.len();
        // the copies below move: every mount broker takes its slot's again (`CoreHot::mount_trading_gen`)
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
        self.cold.mount_trading.truncate(count);
        self.cold.mount_told.truncate(count);
        // as `tell_statuses`: a tell whose hooks buffered nothing publishes nothing
        let (dirty_before, mut buffered) = (self.hot.dirty, false);
        self.cold.status_queue.truncate(count);
        // Each slot told now (the routes it was told so far), then every status a slot has not heard, numbered by the
        // refresh that took it: the tells go change by change, and mount by mount within one, as the simulator tells
        // each point to every mount (the owner's В4, 2026-12-01).
        let mut slots: Vec<Option<Vec<vike_model::TradingStatus>>> = vec![None; count];
        let mut steps: Vec<(u64, usize, crate::runtime::broker::state::MountTradingStatus)> =
            Vec::new();
        for slot in 0..count {
            let current = self.mount_trading_of(slot);
            // what the cache took since the slot's last tell, in order (`queue_status_changes`); a slot not told now
            // drops it, a stopped one hearing what moved by value after its resume
            let queued =
                self.cold.status_queue.get_mut(slot).map(std::mem::take).unwrap_or_default();
            if self.cold.mount_told.len() <= slot {
                self.cold.mount_told.push(Vec::new());
            }
            // the copy the slot was last told, or took at its start (`take_trading_copy`): its first tell begins there
            let held = self.cold.mount_trading.get(slot).cloned();
            // a stopped mount keeps the copy it was last told: after its resume it reads nothing it has not heard
            let stopped = self.mount_is_stopped(slot);
            match self.cold.mount_trading.get_mut(slot) {
                Some(_) if stopped => {}
                Some(held) => *held = current.clone(),
                None => self.cold.mount_trading.push(current.clone()),
            }
            if self.hot.mounts[slot].is_none() {
                self.cold.mount_told[slot] = Vec::new();
                continue;
            }
            // stopped: told nothing until its resume; not started: told right after its lazy `on_start`, at its first
            // hook (`start_mount` leaves the tell due). Either keeps its record, so it hears every route afresh.
            if stopped || self.hot.mount_policy.get(slot).is_some_and(|p| !p.started) {
                continue;
            }
            let told = std::mem::take(&mut self.cold.mount_told[slot]);
            // its statuses not heard, in order, the current one last; a first tell begins at the copy the start took
            let mut own = Vec::with_capacity(queued.len() + 2);
            if told.is_empty()
                && let Some(held) = held
            {
                own.push((0, held));
            }
            own.extend(queued);
            if own.last().is_none_or(|(_, last)| !same_told(last, &current)) {
                own.push((u64::MAX, current));
            }
            steps.extend(own.into_iter().map(|(seq, step)| (seq, slot, step)));
            slots[slot] = Some(told);
        }
        steps.sort_by_key(|&(seq, slot, _)| (seq, slot));
        for (_, slot, step) in steps {
            let Some(told) = slots[slot].as_mut() else { continue };
            // the read inside the hook answers the status the hook is told (decision 0305): the slot's broker takes this
            // copy at its lend
            self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
            let routes: Vec<_> = step.routes().collect();
            self.cold.mount_trading[slot] = step;
            for status in &routes {
                // the load-bearing re-check: a hook's panic or its stop may have emptied the slot
                if !told.contains(status) && self.hot.mounts[slot].is_some() {
                    // `_any`: the slot's stop was asked above, and a tell never re-enters itself
                    self.step_mount_hook_any(slot, None, now, |_, mount, ctx| {
                        mount.strategy.on_trading_status(ctx, status);
                        if ctx.buffers_anything() {
                            buffered = true;
                        } else {
                            // a tell that placed nothing decides nothing: its drain must not move the input
                            // hold's judged instant (`input_hold`) to the tell's clock
                            ctx.inputs = None;
                        }
                    });
                }
            }
            *told = routes;
        }
        for (slot, entry) in slots.into_iter().enumerate() {
            if let Some(told) = entry {
                self.cold.mount_told[slot] = told;
            }
        }
        if !buffered {
            self.hot.dirty = dirty_before;
        }
    }

    /// Take mount `slot`'s status copy now, without telling it: what its lazy `on_start` reads, the status it is told
    /// right after (`mount_policy.rs`'s `start_mount`).
    pub(crate) fn take_trading_copy(&mut self, slot: usize) {
        let current = self.mount_trading_of(slot);
        if self.cold.mount_trading.len() <= slot {
            self.cold.mount_trading.resize_with(slot + 1, Default::default);
        }
        self.cold.mount_trading[slot] = current;
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
    }

    /// **Queue each change a mount will hear** (the owner's В4, 2026-12-01): after a refresh that moved a status, every
    /// started mount that is not stopped whose statuses differ from the last one it was told or queued gets the new
    /// ones at the end of its [`CoreCold::status_queue`], so the next tell tells each in order (a halt and its resume
    /// with no hook between them both), where it told only the status standing then. Cold: `refresh_status` calls it
    /// only when a status changed.
    pub(crate) fn queue_status_changes(&mut self) {
        let count = self.hot.mounts.len();
        if self.cold.status_queue.len() < count {
            self.cold.status_queue.resize_with(count, Vec::new);
        }
        // this refresh's number: the tell tells change by change, and mount by mount within one
        self.cold.status_queue_seq += 1;
        let seq = self.cold.status_queue_seq;
        for slot in 0..count {
            // a mount not started is told its start, a stopped one what moved after its resume: neither queues
            let hears = self.hot.mounts[slot].is_some()
                && !self.mount_is_stopped(slot)
                && !self.hot.mount_policy.get(slot).is_some_and(|p| !p.started);
            if !hears {
                continue;
            }
            let current = self.mount_trading_of(slot);
            let last = self.cold.status_queue[slot]
                .last()
                .map(|(_, s)| s)
                .or(self.cold.mount_trading.get(slot));
            // never told: its first tell tells what stands then
            if last.is_some_and(|last| !same_told(last, &current)) {
                self.cold.status_queue[slot].push((seq, current));
                self.cold.status_queued = true;
            }
        }
    }

    /// Mount slot `slot`'s statuses as the status cache holds them now, ONE PER ROUTE (verdict 6): its own account's
    /// ([`CoreThread::leg_status`] of its own engine, its latch folded in) and each leg's account's; what its hooks
    /// read until it is told again. Not [`CoreThread::mount_status`], which folds the legs in too (the worst of the
    /// mount's routes), so a leg's status would stand for the mount's own account.
    fn mount_trading_of(&self, slot: usize) -> crate::runtime::broker::state::MountTradingStatus {
        let own_engine = self.hot.mount_engine.get(slot).copied();
        let own = own_engine
            .and_then(|engine| self.leg_status(slot, engine))
            .or_else(|| self.mount_status(slot))
            .unwrap_or_default();
        // the mount-wide fold (every route and the latch), what the drain judges its every order against
        let mount = self.mount_status(slot).unwrap_or(own);
        let legs = self.hot.mount_symbols.get(slot).filter(|legs| !legs.is_empty());
        let (Some(legs), Some(Some(m))) = (legs, self.hot.mounts.get(slot)) else {
            return crate::runtime::broker::state::MountTradingStatus { own, legs: None, mount };
        };
        let rows: Vec<(vike_marketdata::Symbol, vike_model::TradingStatus)> = legs
            .iter()
            .map(|leg| {
                let venue = self.leg_venue(slot, leg.name_key, m.venue);
                let engine = self.leg_engine(slot, leg.name_key, venue);
                (leg.name_key, self.leg_status(slot, engine).unwrap_or(own))
            })
            .collect();
        crate::runtime::broker::state::MountTradingStatus { own, legs: Some(rows.into()), mount }
    }

    /// Dispatch a per-side FLOW-TOXICITY reading to EVERY strategy mounted on `(venue, symbol)` — the
    /// occasional control-event twin of [`Self::drive_strategy_feed_status`] (RTDS wallet-toxicity
    /// guard). The producer fires an [`Ingest::Flow`] at toxicity cadence (a toxicity update, NOT per
    /// market message), so this path is NOT per-market-message: the p99<10µs event fold is untouched (a
    /// toxicity reading touches no OMS fold — only the mounted strategy's `on_flow_toxicity` hook + any orders it
    /// buffers, drained through the one live path). Routes by the mount's OWN `(venue, symbol)` — the
    /// toxic tape's asset IS the mounted token — exactly the key the feed-status twin routes by, NOT the
    /// `underlying_symbol` indirection [`Self::drive_strategy_mark`] uses. No mark is set (a toxicity
    /// reading carries no price); the broker's `price` is the standing mark if one exists, else 0.0. NOT
    /// warmup-gated — toxic flow is a market fact regardless of bar count (mirroring `on_feed_status`/
    /// `on_tick_mark`, likewise unconditional). Phase D: iterates ALL mounts on the pair, so e.g. a 1m and a
    /// 5m mount on the same symbol both hear the same reading. No-op when nothing is mounted on the pair.
    /// The pair arrives typed and is matched typed ([`Self::mount_hears`] with [`Audience::OwnPair`]).
    pub(crate) fn drive_strategy_flow(
        &mut self,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        flow: FlowToxicity,
    ) {
        let key = vike_model::InstrumentKey { venue, symbol };
        let idxs: Vec<usize> = (0..self.hot.mounts.len())
            .filter(|&i| self.mount_hears(i, key, Audience::OwnPair))
            .collect();
        if idxs.is_empty() {
            return;
        }
        let now = self.core_clock();
        for index in idxs {
            self.step_mount_hook(index, None, now, |_, mount, ctx| {
                mount.strategy.on_flow_toxicity(ctx, flow);
            });
        }
    }

    /// Route an UNDERLYING/reference mark to EVERY mount that WATCHES this `(venue, symbol)` as its
    /// cross-symbol `underlying_symbol` ("Option B") — a DIFFERENT symbol than the mount TRADES on.
    /// The occasional mark-drain twin of [`Self::drive_strategy_feed_status`]: it fires only from
    /// `drain_market`'s venue-mark loop, never the per-market-message hot fold, so the p99<10µs event
    /// fold is untouched (a mark touches no OMS fold — only the matching strategy's `on_tick_mark` hook +
    /// any orders it buffers, drained through the one live path). Distinct from the mark write in
    /// `drain_market` that precedes it: that files the mark for the (venue, symbol) it names; THIS
    /// delivers the SAME mark to any strategy that anchors on it while trading a different token.
    ///
    /// The routing ([`Audience::Underlying`]) is the only real difference from the feed-status twin:
    /// it matches a mount's `underlying_symbol`, not its own `symbol`, and the broker ctx is built on
    /// the matching mount's OWN `(venue, symbol)` — the series it trades — with `now = ts` (the
    /// mark's event time). The underlying rides ONLY in the `TickMark`. NOT warmup-gated (an underlying
    /// observation is a market fact regardless of bar count, mirroring `on_feed_status`). EARLY-RETURN
    /// when no mount declares this underlying — a run with no underlying-anchored mount never allocates
    /// here, so it is byte-identical. The `TickMark` itself is `Copy` (its symbol a [`vike_marketdata::Symbol`] handle):
    /// building it allocates nothing. The pair arrives typed and is matched typed ([`Self::mount_hears`] with
    /// [`Audience::Underlying`]: the mount's underlying handle, typed where it mounted).
    pub(crate) fn drive_strategy_mark(
        &mut self,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        price: f64,
        ts: i64,
    ) {
        let key = vike_model::InstrumentKey { venue, symbol };
        let idxs: Vec<usize> = (0..self.hot.mounts.len())
            .filter(|&i| self.mount_hears(i, key, Audience::Underlying))
            .collect();
        if idxs.is_empty() {
            return;
        }
        let mark = TickMark { symbol, price, timestamp: ts };
        for index in idxs {
            // the mount's OWN series (venue, symbol) — the token it trades, so its standing mark is
            // the broker's price — NOT the underlying it merely watches, which rides only in `mark`
            // and is not a declared leg at all (it is `Mount::underlying_symbol`).
            self.step_mount_hook(index, None, ts, |_, mount, ctx| {
                mount.strategy.on_tick_mark(ctx, &mark);
            });
        }
    }

    /// Route a CROSS-VENUE L1 touch to every mount that DECLARED this exact `(venue, symbol)` as a
    /// leg on a venue OTHER than its own — the xEMM reference-price lane, and the ONLY inbound path
    /// by which a strategy can see a second exchange's book.
    ///
    /// ## What it exists to fix
    ///
    /// #997 routed cross-venue ORDERS: `resolve_intent_key` reads `MountLeg::venue` and
    /// `apply_intent` delivers the request to that venue's engine. But `MountLeg::venue` is read at
    /// that ONE site, on the OUTBOUND path. Every inbound predicate — the bar lane
    /// ([`Self::moment_steps`]), the tick lane ([`Self::drive_strategy_tick`]), feed status
    /// ([`Self::drive_strategy_feed_status`]) and the underlying mark
    /// ([`Self::drive_strategy_mark`]) — asks with the mount's own venue (`Audience::Bar`,
    /// `Audience::Tick`, `Audience::OwnPair`, `Audience::Underlying`), so a message of a FOREIGN
    /// venue never reaches the mount, whatever leg it declares. A leg declared
    /// `MountLeg::at("BTC-USDT-SWAP", vike_model::Venue::Okx)` on a hyperliquid mount therefore had its orders routed
    /// to okx and NEVER received okx's quotes. A cross-exchange maker prices its resting quotes off
    /// the other venue's touch, so without this lane the strategy has no input at all.
    ///
    /// ## The rule, and why it is disjoint from the tick lane rather than a widening of it
    ///
    /// [`Audience::Reference`] is the rule (a mount on ANOTHER venue that declared this exact
    /// `(symbol, venue)` as a leg). It is DISJOINT from [`Audience::Tick`], so one tick can never
    /// reach one mount through both and nothing is dispatched twice. Widening the tick lane instead
    /// — the obvious alternative — was rejected because it would make a foreign-venue tick an
    /// EMISSION surface keyed on the FOREIGN series (see the drain note below), which silently
    /// misroutes the maker's own quotes.
    ///
    /// ## ⚠ The ctx and the drain are the MOUNT'S OWN — this is the safety property
    ///
    /// The [`LiveBroker`] is built on the mount's OWN engine/series and
    /// [`Self::drain_broker`] is called with the mount's own `(venue, symbol)`, NEVER the tick's.
    /// That is what makes it safe for a strategy to place, re-price and pull its maker quotes from
    /// this hook:
    ///
    /// - a maker's quote names `""` (`OrderBroker::place`), so it carries `symbol: None`,
    ///   `resolve_intent_key` yields the DRAIN's symbol on the
    ///   mount's own venue (the mount's own symbol is not a declared leg). Drained on the tick's
    ///   series instead, that same buffered quote would resolve to the REFERENCE venue and be
    ///   placed there — the maker's own quote landing on the hedge venue;
    /// - an order's id is the MOUNT's whatever the lane (decision 0313: the mount's index of its ids),
    ///   so a quote placed from THIS lane is modified and cancelled by its id from any other.
    ///
    /// A symbol-carrying `place(leg_symbol, "", …)` still routes to the leg's venue
    /// through the existing `resolve_intent_key`, which is how the hedge leg reaches venue B.
    ///
    /// ## Cost
    ///
    /// Gated by `any_mount_ref` at BOTH call sites (`Ingest::Quote`, `Ingest::Book`), which is
    /// `false` for every runtime that has no cross-venue mount — so this is one bool load on the
    /// per-market-message fold the `p99 < 10µs` gate measures, and the `TickQuote` below is built
    /// only AFTER a mount matched. NOT warmup-gated (a reference touch is a market fact regardless
    /// of the mount's own bar count, mirroring [`Self::drive_strategy_mark`]).
    ///
    /// No mark, no price-board write and no OMS fold happen here: the reference venue's own engine
    /// (if one is mounted) receives its marks through the ordinary lanes in the `Ingest` arms above
    /// this call. This lane is purely strategy delivery.
    ///
    /// The touch's pair is its tick ROW's (`runtime/tick_rows.rs`), typed where the message entered, as
    /// [`Self::drive_strategy_tick`] reads it: the caller's fold keeps neither the venue nor the symbol live across
    /// the strategy calls before this one.
    pub(crate) fn drive_strategy_reference_quote(
        &mut self,
        row: usize,
        bid: f64,
        ask: f64,
        bid_size: f64,
        ask_size: f64,
        ts: i64,
    ) {
        let (venue, symbol) = (self.hot.tick_rows[row].venue, self.hot.tick_rows[row].symbol);
        let key = vike_model::InstrumentKey { venue, symbol };
        let idxs: Vec<usize> = (0..self.hot.mounts.len())
            .filter(|&i| self.mount_hears(i, key, Audience::Reference))
            .collect();
        if idxs.is_empty() {
            return;
        }
        // Built AFTER the match so a runtime with a cross-venue mount still allocates nothing for
        // the (far more numerous) ticks of venues/symbols no mount declared.
        let q = vike_marketdata::TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid,
            ask,
            bid_size,
            ask_size,
            symbol,
        };
        for index in idxs {
            // The mount's OWN (venue, symbol, interval) — the series it RESTS on, and so its engine,
            // its standing mark (the reference touch is a FOREIGN venue's price, never this mount's
            // mark) and its drain: the hook's own pair (`step_mount_hook`), never the tick's, which would
            // place the maker's own quotes on the reference venue — see this method's doc. The reference
            // venue rides only in the `venue` argument handed to the hook.
            self.step_mount_hook(index, None, ts, |_, mount, ctx| {
                // the strategy hears the reference venue typed (its hook's signature)
                mount.strategy.on_tick_quote_reference(ctx, venue, &q);
            });
        }
    }

    /// Route a live-parameter update ([`Command::UpdateParams`]) to ONE mount and run its
    /// `on_strategy_params` hook (the live-parameter plane, audit co8). The occasional-control-event
    /// twin of [`Self::drive_strategy_feed_status`], with a single addressee: a RARE re-tune command,
    /// never a market message, so the p99<10µs event fold is untouched and NO OMS state is folded —
    /// only the mounted strategy hot-swaps its tunables, plus any orders that hook buffers, drained
    /// through the one live path (the maker buffers none: it re-prices its resting orders IN PLACE on
    /// the next tick, so queue position is preserved). No mark rides a param update; `price` is the
    /// standing mark if one exists, else 0.0. NOT warmup-gated (a re-tune is a control fact, like a
    /// status change).
    ///
    /// WHICH mount is [`Self::params_target`]'s rule, and every case it does not deliver is a
    /// recent-events note with nothing retuned: a re-tune that vanished silently, or reached a
    /// mount the operator did not mean, is worse than one that said no (the same contract as
    /// `MountStrategy` / `UnmountStrategy`).
    pub(crate) fn drive_strategy_params(&mut self, update: &ParamsUpdate) {
        let Some(index) = self.params_target(update) else {
            return;
        };
        // a mount its not-active policy stopped is re-tuned by nothing (`mount_policy.rs`), and says so
        if self.mount_is_stopped(index) {
            let mount = self.hot.mount_ids.slot(index);
            self.say_strategy_drive(NoteCoreStrategyDrive::ParamsStopped { mount });
            return;
        }
        let now = self.core_clock();
        // `params_target` delivers only to a LIVE mount whose own (venue, symbol, interval) IS the
        // payload's (`Audience::OwnSeries`), so the hook's own pair, filed where the mount entered, is the payload's:
        // the payload's text is read once, in `params_target`
        let params = &update.params;
        self.step_mount_hook(index, None, now, |_, mount, ctx| {
            mount.strategy.on_strategy_params(ctx, params);
        });
    }

    /// The slot [`Self::drive_strategy_params`] delivers `update` to, or `None` after saying why in
    /// recent-events (a COLD path: it runs only when the command arrives, so it allocates freely).
    ///
    /// - `mount_id: Some(id)`: `id` is sanitized the way ids are STORED (`maker-a` finds `maker_a`,
    ///   the `unmount_strategy_runtime` identity law) and must name a LIVE slot whose own
    ///   `(venue, symbol, interval)` is the payload's. An empty id, an unknown or unmounted id and
    ///   a triple that disagrees with the mount (a client acting on a stale view of what the id is
    ///   mounted on) each refuse; none falls back to the triple.
    /// - `mount_id: None`: the pre-field shape. Exactly one live mount on the triple
    ///   ([`Audience::OwnSeries`]) is delivered to as before; none is a note; TWO OR MORE are a note
    ///   naming them, because the first of them is not a safe guess for a re-tune (decision 0110
    ///   recorded the first-match lane as a known gap, this is its fix).
    fn params_target(&mut self, update: &ParamsUpdate) -> Option<usize> {
        let ParamsUpdate { venue, symbol, interval, mount_id, .. } = update;
        let own = Audience::OwnSeries { interval: *interval };
        // the update's venue (typed at the control door) and symbol read once into a key
        let key = vike_model::InstrumentKey::new(*venue, symbol);
        let Some(raw) = mount_id.as_ref().map(|m| m.name()) else {
            let hearers: Vec<usize> =
                (0..self.hot.mounts.len()).filter(|&i| self.mount_hears(i, key, own)).collect();
            return match hearers[..] {
                [only] => Some(only),
                [] => {
                    let (venue, symbol, interval) = (*venue, symbol.clone(), *interval);
                    let note = NoteCoreStrategyDrive::ParamsNoMountOn { venue, symbol, interval };
                    self.say_strategy_drive(note);
                    None
                }
                _ => {
                    let mounts = List::texts(
                        hearers.iter().map(|&i| format!("`{}`", self.hot.mount_ids.slot_name(i))),
                    );
                    self.say_strategy_drive(NoteCoreStrategyDrive::ParamsAmbiguous {
                        count: hearers.len(),
                        venue: *venue,
                        symbol: symbol.clone(),
                        interval: *interval,
                        mounts,
                    });
                    None
                }
            };
        };
        if raw.trim().is_empty() {
            self.say_strategy_drive(NoteCoreStrategyDrive::ParamsEmptyId);
            return None;
        }
        let want = vike_model::mount_id_with(Some(raw), "", "", "");
        let Some(i) = self.hot.mount_ids.live_slot_of(&want, &self.hot.mounts) else {
            self.say_strategy_drive(NoteCoreStrategyDrive::ParamsNoSuchMount { mount: want });
            return None;
        };
        if !self.mount_hears(i, key, own) {
            let m = self.hot.mounts[i].as_ref().expect("a live slot was just found");
            let note = NoteCoreStrategyDrive::ParamsOtherSeries {
                // the live slot `want` found: its id's text is `want`
                mount: self.hot.mount_ids.slot(i),
                runs_venue: m.venue,
                runs_symbol: m.symbol.clone(),
                runs_interval: m.interval.clone(),
                venue: *venue,
                symbol: symbol.clone(),
                interval: *interval,
            };
            self.say_strategy_drive(note);
            return None;
        }
        Some(i)
    }

    /// Apply a SANDBOXED strategy's answer to one hook ([`Ingest::MountReply`], decision 0273 item 3): the
    /// mount's own [`LiveBroker`] over its OWN series (`vike_execution::MountReply::mount_id`'s doc: where every
    /// lane drains that mount's symbol-less intents), built by [`Self::step_mount_hook`] exactly as for an
    /// in-process hook, the reply's intents written into its buffers, then the ONE drain. So the reply meets
    /// every gate an in-process hook's orders meet, and its orders are filed under the ids the child minted, which
    /// the replay lines the mount's counter up with (`LiveBroker::order_ids`, decision 0313).
    ///
    /// A reply for a mount that is gone (unmounted while its answer travelled) or a parcel of another type
    /// is a recent-events note with nothing applied. COLD: one message per answered hook, never per market
    /// message, and `#[inline(never)]` like every cold helper with one call site in `dispatch`.
    #[cold]
    #[inline(never)]
    pub(crate) fn apply_mount_reply(&mut self, reply: vike_execution::MountReply) {
        let vike_execution::MountReply { mount_id, now, on_bar, strategy_now, apply } = reply;
        let Some(index) = self.hot.mount_ids.live_slot(mount_id, &self.hot.mounts) else {
            self.say_strategy_drive(NoteCoreStrategyDrive::ReplyNoMount { mount: mount_id });
            return;
        };
        let Ok(intents) = apply.downcast::<crate::runtime::MountReplyIntents>() else {
            self.say_strategy_drive(NoteCoreStrategyDrive::ReplyWrongParcel { mount: mount_id });
            return;
        };
        // the mount's own pair, filed by number where it mounted: its bar forecasts are journaled on it
        let vike_model::InstrumentKey { venue, symbol } = self.mount_v(index);
        let crate::runtime::MountReplyIntents { write, applied } = *intents;
        // The bar orders of a `fill = "close"` mount on a paper engine fill at that bar's close, as an
        // in-process strategy's do (`step_mount_on_bar_over`): the reply came later, the close did not move.
        if on_bar {
            self.hold_paper_close(index);
        }
        // `_any`: a STOPPED mount's answer (its `on_stop`'s, or a hook's it was asked before the stop) is applied
        // too, its opening orders refused at the drain, and acked below, or the proxy's supervisor waits for the ack
        // for good and a resumed mount hears nothing (`mount_policy.rs`).
        // A bar's reply is drained at the core's clock, never before the bar's close, as an in-process bar step's is
        // (`CoreThread::bar_step_clock`): it came at or after the bar's close, so a `day` order is not born on its
        // open's day. The close is the one the hook's `now()` answered (`MountReply::strategy_now`): a trade-count
        // bar's width is gone from the mount's slot by now (the round-4 re-review's m2). Its reads keep the hook's
        // time; any other reply drains at it, as its in-process hook does.
        let drain_at = if on_bar { self.core_clock().max(strategy_now) } else { now };
        let mut told = None;
        self.step_mount_hook_any(index, None, drain_at, |core, _, ctx| {
            ctx.now = now;
            told = write(&mut *ctx);
            // A bar's answer decided at that bar's CLOSE (`now` is its open): its forecasts are stamped there.
            if on_bar {
                core.journal_bar_forecasts(index, venue, symbol, ctx);
            }
        });
        // the reply is its bar step's own end: its close orders fill now (P7 of a moment of one step)
        self.end_paper_hold(index);
        self.fill_held_closes(&[]);
        // The deliveries the drain caused (the `handle` that called this does the same right after; here
        // they come BEFORE `applied`, so the proxy files them ahead of the hooks queued meanwhile).
        self.dispatch_applied_fills();
        // The mount's rebalance work that waited at its gate while this reply was in flight takes its turn now, above
        // the reply's ids and before the ack lets the mount's next event shut the gate again (`crate::MintGate`). What
        // it delivers is no consequence of the reply, so the consequences are told over first: it queues as a boundary
        // pass's would. With no turn the write built no tell and the ack tells them over (no extra lock, no
        // allocation per reply).
        if self.rare & RARE_WORKS_ORDERS != 0
            && !self.cold.rebalances.is_empty()
            && self.mint_turn_waited(index)
        {
            if let Some(told) = told {
                told();
            }
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.drive_rebalances(Some(mount_id), now));
        }
        applied();
    }

    /// **Mount `slot`'s STEP** (`vike_model::Strategy::on_bar_step`), asked at the end of its bar step on series `id`
    /// (whose bar opened at `open_ms`) when its strategy hears steps ([`Self::open_step_tail`]): delivered when no other
    /// series of the mount has a bar at this instant still to step in this moment (one RANKED after `id`,
    /// [`Self::series_rank`]: P6's order), so the step follows the mount's last series and comes before the next
    /// mount's bars, as the simulator's portfolio fan-out hands it (decision 0300 item 4). Its bars are the mount's own
    /// series, then its declared legs in order, each the bar at this instant or none. Over the mount's own series, past
    /// warmup, its orders a bar step's: a `fill = "close"` mount on a paper engine fills them at this close (P7), and its
    /// forecasts are stamped at the close. Once per slot and instant. Cold: only a strategy that hears steps comes here.
    #[cold]
    #[inline(never)]
    pub(crate) fn deliver_bar_step(&mut self, slot: usize, id: usize, open_ms: i64) {
        if self.hot.mounts[slot].is_none() {
            return;
        }
        // the mount's own pair and its legs' symbols, each filed by number where it entered: no text is read here
        let vike_model::InstrumentKey { venue, symbol } = self.mount_v(slot);
        let interval = self.mount_interval(slot);
        if self.cold.bar_step_told.get(slot).copied().flatten() == Some(open_ms) {
            return;
        }
        // the mount's series, its own first, then its legs (a leg on another venue hears no bar: none)
        let series: Vec<Option<usize>> = std::iter::once(symbol)
            .chain(self.hot.mount_symbols[slot].iter().map(|leg| leg.symbol_key))
            .map(|symbol| self.series_of(vike_model::InstrumentKey { venue, symbol }, interval))
            .collect();
        let at = |core: &Self, x: usize| {
            core.hot.bars[x].closed.last().map(|b| b.timestamp) == Some(open_ms)
        };
        let rank = self.series_rank(id);
        for &x in series.iter().flatten() {
            if x != id && at(self, x) && self.series_rank(x) > rank {
                return; // a later member of the moment is the mount's last: the step waits for it
            }
        }
        if self.cold.bar_step_told.len() <= slot {
            self.cold.bar_step_told.resize(slot + 1, None);
        }
        self.cold.bar_step_told[slot] = Some(open_ms);
        let histories: Vec<Option<BarHistory>> = series
            .iter()
            .map(|x| x.filter(|&x| at(self, x)).map(|x| self.hot.bars[x].closed.clone()))
            .collect();
        let bars: Vec<Option<&Bar>> =
            histories.iter().map(|h| h.as_ref().and_then(|h| h.last())).collect();
        let step = vike_model::BarStep { timestamp: open_ms, bars: &bars, joined: &[], left: &[] };
        let closes = self.closes_on_paper(slot);
        if closes {
            self.hold_paper_close_now(slot);
        }
        // the step decides at its close, as `on_bar` does (`LiveBroker::now`): its strategy reads the clock and its
        // inputs there (the simulator's step reads them as of the close too); its drain runs at the core's clock, never
        // before the close, as `on_bar`'s does (`CoreThread::bar_step_clock`: the close on history, the reading at the
        // close live); its forecasts are journaled at the close of the open the broker holds again
        let (close, drain_at) = self.bar_step_close(slot, open_ms);
        self.step_mount_hook(slot, None, drain_at, |core, mount, ctx| {
            if ctx.index >= mount.strategy.warmup() {
                ctx.inputs = core.inputs_at_close(slot, open_ms);
                ctx.now = close;
                mount.strategy.on_bar_step(ctx, &step);
                ctx.now = open_ms;
                core.journal_bar_forecasts(slot, venue, symbol, ctx);
            }
        });
        if closes {
            self.end_paper_hold(slot);
        }
    }
}

/// Two copies a mount would be told alike: the same status on every route and the same mount-wide fold.
fn same_told(
    a: &crate::runtime::broker::state::MountTradingStatus,
    b: &crate::runtime::broker::state::MountTradingStatus,
) -> bool {
    a.mount == b.mount && a.routes().eq(b.routes())
}
