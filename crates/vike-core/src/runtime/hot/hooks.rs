//! HOT: the tick lane of a usual run: every quote a tick run folds steps the pair's hearers (`drive_strategy_tick`,
//! `step_mount_on_tick` and its body `step_mount_on_tick_as`, with their strategy call `tick_step_call!`), a plain
//! quote steps them as `tick_step_plain` and `quote_plain_rest`, and every step, hook and delivery pays the status
//! tell's one test (`tell_status_if_due`). The role's root page, the hook lanes' shared step:
//! `crates/vike-core/src/runtime/strategy_drive/hooks.rs`; a declared core's tick, the status tell and the rare
//! and live-only lanes: `crates/vike-core/src/runtime/cold/hooks.rs`.

use super::*;
use crate::runtime::strategy_drive::broker_drain::DrainVenue;
use crate::runtime::strategy_drive::{StepEquity, StepLegQuotes};

/// **A tick step's strategy call**, ONE text for the two tick step bodies, [`CoreThread::step_mount_on_tick`] and a tick
/// run's plain step ([`CoreThread::tick_step_plain`]), expanded in each, as `bar_step_call!` is for the bar's: mount slot
/// `$slot`'s mount and step broker borrowed (`$mounts`, `$mount_brokers`, apart from `$engine`, the `&` engine the
/// strategy reads) under the slot's hold (`broker/slot.rs`'s `SlotHold`: an unwind out of the
/// strategy's call empties the slot, decision 0302), the per-tick figures written, `$call` past warmup (the slot's
/// mount bound as `$mount`, its broker as `$broker`) on `$lane` (`broker/slot.rs`'s `StepLane`: `TickAsked`, or a declared
/// mount's `DeclaredTick` with its legs' quotes), the hold let go. `None` when the slot holds no mount or no broker;
/// else whether the step was quiet (it buffered nothing and read no input: `drain_broker`'s quiet answer, read in place).
/// `$mount_attribution` is `CoreHot::mount_attribution`: the slot's ledger is what the step's position reads (a strategy
/// sees only its own share, `StepReads::ledgers`).
macro_rules! tick_step_call {
    (
        $mounts:ident,
        $mount_brokers:ident,
        $mount_attribution:ident,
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
                let ledgers: &Vec<vike_execution::MountAttribution> = &*$mount_attribution;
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
                    // a tag over a borrow, built again in the literal below
                    let lane: crate::runtime::broker::slot::StepLane<'_> = $lane;
                    let share = &ledgers[slot];
                    let (position, average) =
                        crate::runtime::broker::slot::StepReads::share_on(lane, symbol, share);
                    debug_assert_eq!(b.slot, slot, "slot {slot}'s step broker names its slot");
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
                        symbol,
                        ledgers,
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
    /// untouched.
    ///
    /// The pair is its tick ROW (`runtime/tick_rows.rs`, the caller's [`Self::tick_row`]): its account, its kept board
    /// cell and its audience, read by number, so a tick compares no venue or symbol text. `_lane` is the tick's lane, a
    /// zero-sized tag ([`crate::emulator::TickLane`]): the armed book's lane order reads it, and the fold pays nothing.
    ///
    /// ONE body, its fork decided where it is called. `PLAIN`: the caller asked the word for the stops a quote judges
    /// ([`RARE_TICK_KINDS`], whose arm fired them: [`Self::tick_kinds_fire_at_quote`]), so this copy tests nothing and
    /// steps the hearers at once (a quote's two doors, `fold_quote` and [`Self::quote_plain_rest`]). Not `PLAIN`: the
    /// stops judged on ticks are asked and fired here (a trade print, a book's top).
    ///
    /// How often: every quote, trade print and book top, in a backtest and live.
    pub(crate) fn drive_strategy_tick<const PLAIN: bool, L: crate::emulator::TickLane>(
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
        // Phase C (opt-in): intra-bar conditional triggering off the tick lanes, the fidelity a bar-close book lacks.
        // `tick_conditionals` is the profile's `guards.conditionals_on_ticks` OR an operator's core-held stop
        // resting (a stop checked per closed bar is no protection): one test of the rare word.
        // ⚠ Not under the row's account on purpose: the account is the venue's DEFAULT engine taking the
        // price (it must accept the symbol), but the books are keyed `(venue, symbol)` and an arm
        // fires onto ITS OWN account (`cond_engine`), so a stop armed onto a labelled account for a
        // symbol the default engine does not hold (an admitted one, decision 0174) must still see
        // the venue's tick. Under it such a stop would never fire, silently.
        // (a quote's doors asked the word themselves, one test for this and the paper arms: `PLAIN`)
        if !PLAIN && self.rare & RARE_TICK_CONDITIONALS != 0 {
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
        // The first hearer asked before the loop and each next one at its end, so a quote no mount hears leaves before
        // the loop's set-up, the addresses its steps lend that the compiler keeps out of the loop (F0 2026-12-29, the
        // ledgers' among them: tick-core-msg-streams +1.75 instructions a quote, three of its four streams heard by no
        // mount); a test of its own before the loop asked the first hearer twice (tick-core-msg +3 a quote).
        let Some(&first) = self.hot.tick_rows[row].audience.first() else { return };
        let (mut index, mut k) = (first, 0);
        loop {
            if self.hot.mounts[index].is_some() {
                self.step_mount_on_tick(index, row, k, price, now, &mut dispatch);
            }
            k += 1;
            let Some(&next) = self.hot.tick_rows[row].audience.get(k) else { break };
            index = next;
        }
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
    ///
    /// How often: once per hearer of every quote a tick run folds off its plain path (`fold_quote`, and the hearers
    /// after one that buffered, `quote_plain_rest`), in a backtest and live; live, once per hearer of a trade print and
    /// a book top.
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

    /// [`Self::step_mount_on_tick`]'s body, `DECLARED` whether the slot's mount declared legs: its bar rows and leg
    /// values lent, and its legs' positions and prices answered at the ask (`StepLane::DeclaredTick`).
    /// `inline(always)`: the body of its one caller each copy; with the declared copy's legs in the one body
    /// F0 2026-12-14 read tick-core-msg 0 +8.00 instr/quote.
    ///
    /// How often: the body of `step_mount_on_tick` (above: every hearer of a quote off the plain path, in a backtest
    /// and live) and of `step_declared_on_tick` (a declared core's hearers).
    #[inline(always)]
    pub(in crate::runtime) fn step_mount_on_tick_as<const DECLARED: bool>(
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
            hot:
                CoreHot {
                    mounts,
                    mount_brokers,
                    mount_attribution,
                    engine,
                    extra_engines,
                    bars,
                    config,
                    ..
                },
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
            view_rows: &cold.mount_view_rows,
            slot,
            ledgers: &*mount_attribution,
            primary,
            extras: &*extra_engines,
            config: &config.price_config,
            skip: None,
        });
        // the series' history is lent to the call by borrow (`StepReads::history`); before the series' first bar, or
        // with none, the broker's own empty history stands
        let history = series.map(|id| &bars[id].closed);
        let stepped = tick_step_call!(
            mounts,
            mount_brokers,
            mount_attribution,
            engine,
            cold,
            slot,
            symbol,
            price,
            now,
            history,
            match &legs {
                Some(legs) =>
                    crate::runtime::broker::slot::StepLane::DeclaredTick(legs, engine.venue),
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

    /// [`Self::step_mount_on_tick`] for a hearer of a tick run's PLAIN quote (`runtime/hot/dispatch.rs`'s
    /// `fold_quote_plain`, while the run's word `run_quote_owes` is zero): the mount started and told, on the primary
    /// engine, no series filed, no tables or inputs to lend, so the step is the slot's broker made current and the
    /// strategy call (`tick_step_call!`, the same text), the account's strategy equity valued when its strategy asks
    /// (`StepLane::TickAsked`, as a plain bar step's `BarAsked`): valued before every call it cost a quote 43
    /// instructions flat and ~120 holding a position (callgrind, `tick-core`). The broker's `equity` field is left NaN,
    /// as `bar_step_call!` leaves a step that asked none: a tick step's drain reads it not. `true` when the step was
    /// quiet and so ended here; `false` when its strategy buffered something, whose end the caller hands to
    /// [`Self::quote_plain_rest`].
    ///
    /// How often: once per hearer of every plain quote of a tick run (`fold_quote_plain`), in a backtest.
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
        let CoreThread {
            hot: CoreHot { mounts, mount_brokers, mount_attribution, engine, config, .. },
            cold,
            ..
        } = &mut *self;
        let engine = &*engine;
        let history: Option<&BarHistory> = None;
        let asked = StepEquity::of(engine, config.seed_cash, &config.price_config);
        let stepped = tick_step_call!(
            mounts,
            mount_brokers,
            mount_attribution,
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

    /// The rest of a tick run's plain quote that stopped being plain (`runtime/hot/dispatch.rs`'s `fold_quote_plain`),
    /// the fold from where it stopped: after the primary's paper book made an event on it (`from` `None`:
    /// `quote_paper_books`' pump and deliveries, the stops the quote judges behind `fold_quote`'s one test of the word,
    /// then every hearer, [`Self::drive_strategy_tick`]), or after hearer `from`'s strategy buffered something (that
    /// step's drain, then the hearers after it, as `drive_strategy_tick` steps them). ONE function both call, so the
    /// plain line copies neither.
    ///
    /// How often: once per plain quote of a tick run that stopped being plain (a paper book's event on it, or a hearer
    /// that buffered something), in a backtest.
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
            // `fold_quote`'s one test of the word, read after the pump: the paper arms, then the stops judged on ticks
            if self.rare & RARE_TICK_KINDS != 0 {
                self.tick_kinds_fire_at_quote(row, bid, ask, ts);
            }
            self.drive_strategy_tick::<true, _>(
                row,
                bid,
                ask,
                ts,
                crate::emulator::QuoteTick,
                dispatch,
            );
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

    /// **The status comes first** (decision 0305): a trading status that moved, or a mount not yet told (a runtime or
    /// hot mount included), is told before the hook or order event about to run, after the not-active policy
    /// answered the change, as the drain-loop boundary would, and after the mount's lazy `on_start`
    /// (`ensure_mount_started`, asked first at every lane): start, status, hook. `now` is that hook's own instant,
    /// the one its `on_start` ran at.
    ///
    /// How often: every tick step, hook lane and delivery start, in a backtest and live: one test of the rare word; the
    /// pass behind it only after a status moved, a mount started or the operator resumed one.
    pub(crate) fn tell_status_if_due(&mut self, now: i64) {
        if self.rare & RARE_STATUS_TELL != 0 {
            self.tell_status_now(now);
        }
    }
}
