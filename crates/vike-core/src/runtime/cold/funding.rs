//! THE FUNDING-RATE LANE's fold half (`Ingest::FundingRate`): a PAPER engine pays and receives funding
//! from its venue's PUBLIC rate, the way the venue charges a real account.
//!
//! The venue's market feed states its current rate and the symbol's next settlement time
//! (`vike_data::DataClientSink::funding`, carried gateway -> datahub -> tradehub). Each observation goes
//! to every engine of that venue whose STATED tier is paper and that holds the symbol
//! (`vike_execution::Engine::note_funding_rate`, the engine's own funding clock), and the first time
//! this process sees a settlement time a [`TimerKind::Funding`] is armed AT it. The settlement is booked
//! when that timer fires ([`CoreThread::settle_due_funding`]), so it is charged on the position held at
//! the settlement instant, at the symbol's OWN time (the feed's `T`/`nextFundingTime`, never a fixed
//! interval: 1, 2, 4 or 8 hours, an hour while a venue's rate sits at its cap); the venue's roll to its next
//! settlement books it instead if that comes first. The amount is `vike_model::ContractValue::funding`
//! (armed by `CoreConfig::charge_paper_funding`; the simulator's one formula, an inverse contract
//! pays in its settle coin, decision 0258) on the ENGINE's position (its book, so a position restored
//! after a restart pays too) at the venue's funding price: the observation's `price` where the venue
//! states one (a venue may charge at its oracle price), else the engine's mark. It is folded as an ordinary
//! `Event::Funding` through `dispatch`: journaled write-ahead and routed like a venue's own funding, so a
//! replay books the same money with no rate lane, and `Account::apply_funding` books it as it books a
//! live venue's.
//!
//! A HISTORY core (a backtest's, whose engines nobody tells a tier) has no rate lane: its driver files each symbol's
//! stored schedule (`crate::history::CoreStepper::funding`, [`CoreCold::history_funding`]), and the same clock and timer
//! book it. Each schedule tells its engine's clock one settlement at a time, as a venue's feed tells the next
//! (`CoreThread::tell_history_funding`), once the clock booked the one before, and the timer books it on the position
//! held when the history clock reaches it (a settlement the clock passed between two boundaries, at the later one), at
//! the point's stored mark else the engine's. The rate lane stays shut there: it asks the stated tier.
//!
//! What it never does: charge a LIVE or demo engine (its venue's own settlement events are its
//! funding, and charging from the rate too would count it twice), charge when the host did not ask for it
//! (`charge_paper_funding` off: every replay core), or charge a settlement twice (the clock remembers the last one booked; a
//! funding event folded on the engine, replayed too, advances it). A clock that booked a settlement is
//! snapshotted at once (`write_snap`), so a restart never re-books one this engine already passed.
//!
//! THE RESTART CATCH-UP ([`CoreThread::catch_up_funding`]). A node down across SEVERAL settlements
//! catches them up when the host hands in the venue's stored history (`CoreConfig::funding_history`,
//! the datahub's `interval=funding` series): at the first observation after the restart, a RESTORED
//! clock (one this process has not armed) that the venue rolled past asks the history once for the
//! settlements between its last booked one and the venue's next, and each one the series holds is
//! booked at its STORED rate (and stored mark, else the engine's) on the engine's position, which is
//! the restored one: a paper engine does nothing while the node is down. A missed settlement the series
//! lacks is booked at no rate, never a guessed one, and named in one WARN and ring line: the one the
//! clock was told of when the series lacks it, and those inside a spacing wider than one and a half
//! times the wider of its neighbours (the backtest's rule, `vike_execution::funding_gap`), at
//! that neighbour's spacing. The clock then counts every missed settlement passed, booked or not, and
//! the clock is snapshotted, so a second restart books nothing more. Without a history the first
//! settlement the venue rolled past is booked at the rate it stated last.
//!
//! Limits, stated: the catch-up charges the position the engine holds at the first observation after
//! the restart (a strategy that trades before the venue's first funding message has moved it); a
//! series whose missed stretch has no neighbouring spacing (one point and no booked settlement before
//! it) cannot be judged for holes; a symbol whose price the engine does not hold is not charged (said
//! once per settlement); and only a symbol whose venue mark lane runs (a perpetual's bars
//! subscription) is fed.
//!
//! COLD, and off by default (`CoreConfig::charge_paper_funding` is `false`): an observation arrives about
//! once a second per perpetual, never per trade. On a node with no paper engine (every live node) it
//! returns at its first line (`CoreHot::any_paper_engine`); on one with paper engines it walks the venue's
//! engines by index and collects no list. A settlement is one timer per settlement time. Nothing here runs
//! on the per-message fold. ⚠ The catch-up's history read, one per restored clock, runs ON THE FOLD THREAD.

use vike_model::AccountTier;
use vike_model::events::{FundingEvent, PositionSide};

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// One funding-rate observation (the module doc): the paper engines' clocks, a settlement the venue
    /// rolled past booked at once, and a timer armed at a settlement time seen for the first time.
    /// How often: once per funding-rate observation (about one a second per perp a session asked for); never in a run
    /// with no rate lane.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_funding_rate(&mut self, update: vike_execution::FundingRateUpdate) {
        if !self.hot.any_paper_engine {
            return;
        }
        if !self.hot.config.charge_paper_funding {
            return;
        }
        let vike_execution::FundingRateUpdate { venue, symbol, funding } = update;
        let Some(next_ts) = funding.next_timestamp else { return };
        let mut charges = Vec::new();
        let mut booked = false;
        // The venue's engines as `engines_of_venue` orders them (its sole account first, then every other running
        // account of the venue), walked by index: nothing is collected.
        let primary = self.engine_index_for_sole_account_of(venue);
        let others = (0..=self.hot.extra_engines.len()).filter(move |&i| Some(i) != primary);
        for engine_index in primary.into_iter().chain(others) {
            let engine = self.engine(engine_index);
            let of_venue = Some(engine_index) == primary
                || (engine.venue == venue && !self.is_retired(engine_index));
            if !of_venue
                || engine.stated_tier() != Some(AccountTier::Paper)
                || !engine.accepts_symbol_key(symbol)
            {
                continue;
            }
            if let Some(caught) = self.catch_up_funding(engine_index, venue.word(), symbol, next_ts)
            {
                booked = true;
                charges.extend(caught);
            }
            let note = self.engine_mut(engine_index).note_funding_rate(
                symbol,
                funding.rate,
                funding.price,
                next_ts,
            );
            if let Some(at) = note.arm_at {
                self.cold.timers.with(&mut self.rare, |t| t.insert(at, TimerKind::Funding));
            }
            if let Some(due) = note.due {
                booked = true;
                charges.extend(self.paper_funding_event(engine_index, symbol, due));
            }
        }
        self.book_paper_funding(charges, booked);
    }

    /// [`TimerKind::Funding`]: book every paper engine's settlement whose time has come, on the position
    /// it holds now (the settlement instant, give or take the boundary). A history core's engines are the core's to
    /// charge too (`CoreThread::core_simulates_fills`), and each schedule they booked from is told its next
    /// settlement, one the clock already passed booked in the same call ([`Self::tell_history_funding`]).
    /// How often: once per funding timer (one per settlement time a paper engine's clock learns), and once per history
    /// funding door; never without a paper engine that asked.
    #[cold]
    #[inline(never)]
    pub(crate) fn settle_due_funding(&mut self, now_ms: i64) {
        if !self.hot.config.charge_paper_funding {
            return;
        }
        let mut charges = Vec::new();
        let mut booked = false;
        loop {
            for engine_index in 0..=self.hot.extra_engines.len() {
                if self.is_retired(engine_index) || !self.core_simulates_fills(engine_index) {
                    continue;
                }
                for (symbol, due) in self.engine_mut(engine_index).settle_due_funding(now_ms) {
                    booked = true;
                    charges.extend(self.paper_funding_event(engine_index, symbol, due));
                }
            }
            if self.cold.history_funding.is_empty() || !self.tell_history_funding(now_ms) {
                break;
            }
        }
        self.book_paper_funding(charges, booked);
    }

    /// A HISTORY core's funding schedules ([`CoreCold::history_funding`], filed by
    /// `crate::history::CoreStepper::funding`): each schedule whose engine's clock of its symbol holds no settlement
    /// still to book is told its next point, as a venue's observation tells the next settlement
    /// (`vike_execution::Engine::note_funding_rate`: the rate, the stored mark, the settlement's time), skipping a
    /// point the clock does not take (a rate that is no number, a time at or before the last settlement booked), and a
    /// [`TimerKind::Funding`] is armed at it. `true` when a point told is at or before `now_ms`: its timer would move
    /// the history clock back, so none is armed and the caller books it at once ([`Self::settle_due_funding`]).
    /// How often: once per history funding door and once per funding timer of a history core, one pass over its
    /// schedules (one a funded symbol); never on a live core, whose schedules are empty.
    #[cold]
    #[inline(never)]
    fn tell_history_funding(&mut self, now_ms: i64) -> bool {
        let mut due_now = false;
        for k in 0..self.cold.history_funding.len() {
            let (engine_index, symbol, ..) = &self.cold.history_funding[k];
            let (engine_index, symbol) = (*engine_index, *symbol);
            let clocks = self.engine(engine_index).funding_clocks();
            if clocks.iter().any(|c| c.symbol == symbol && c.next_timestamp > c.settled_timestamp) {
                continue;
            }
            loop {
                let (_, _, points, told) = &mut self.cold.history_funding[k];
                let Some(&point) = points.get(*told) else { break };
                *told += 1;
                let (rate, mark, at) = (point.rate, point.mark, point.timestamp_ms);
                let note = self.engine_mut(engine_index).note_funding_rate(symbol, rate, mark, at);
                // the clock held no settlement to book, so the point is its next one, never a roll past one
                debug_assert!(note.due.is_none(), "a told point rolls no settlement");
                let Some(at) = note.arm_at else { continue };
                if at <= now_ms {
                    due_now = true;
                } else {
                    self.cold.timers.with(&mut self.rare, |t| t.insert(at, TimerKind::Funding));
                }
                break;
            }
        }
        due_now
    }

    /// Whether any running engine states the `paper` tier ([`CoreHot::any_paper_engine`]): asked where the engine
    /// set changes, never per observation.
    /// How often: once at assembly and once per account change (an engine appended or stopped); never on the fold.
    pub(crate) fn refresh_paper_engines(&mut self) {
        let paper: Vec<usize> = (0..=self.hot.extra_engines.len())
            .filter(|&engine_index| {
                !self.is_retired(engine_index)
                    && self.engine(engine_index).stated_tier() == Some(AccountTier::Paper)
            })
            .collect();
        self.hot.any_paper_engine = !paper.is_empty();
        // the paper engines whose book folds L2 books: the book lane's one bit (`CoreCold::paper_book_engines`)
        let takers: Vec<usize> =
            paper.into_iter().filter(|&i| self.engine(i).client.takes_l2_books()).collect();
        self.cold.paper_book_engines.with(&mut self.rare, |kept| *kept = takers);
        // the engines whose book asked for the in-bar facts, each asked once here (`CoreCold::in_bar_facts_engines`)
        let facts: Vec<usize> = (0..=self.hot.extra_engines.len())
            .filter(|&i| !self.is_retired(i) && self.engine(i).client.wants_in_bar_facts())
            .collect();
        if facts != self.cold.in_bar_facts_engines || !facts.is_empty() {
            // a slot's step broker notes the facts by its engine's answer, written when it is made: made again
            self.cold.in_bar_facts_engines = facts;
            self.drop_mount_brokers();
        }
        // a book that asked: its mounts' strategies note their fills' prices, and every drain takes the late judges,
        // which lower its orders on the told lane (`note_fills_where_asked`, `RARE_DRAINS_LATE`)
        self.note_fills_where_asked();
        self.refresh_drains_late();
        // a step plan reads it (`StepPlan::closes_on_paper`, `runtime/plans.rs`); a hook broker is made again here too
        self.move_plans();
    }

    /// **`RARE_DRAINS_LATE` as the core now stands**: every drain takes the late judges while some book asked for the
    /// in-bar facts, the account states an account rule of `[risk]`, or some mount still waits on its coins' warmup
    /// (`CoreCold::mount_warmups`); and `RARE_MOUNT_WARMING` with the last, its one writer.
    ///
    /// How often: once per [`Self::refresh_paper_engines`], per mount change (`rebuild_mount_warmups`) and once per
    /// warming slot the late judges find warm (`warming_refusal`); never on the fold.
    #[cold]
    pub(in crate::runtime) fn refresh_drains_late(&mut self) {
        let warming = self.cold.mount_warmups.iter().any(|&w| w > 0);
        let late = !self.cold.in_bar_facts_engines.is_empty()
            || self.hot.config.account_rules.is_some()
            || warming;
        set_rare_flag(&mut self.rare, RARE_DRAINS_LATE, late);
        set_rare_flag(&mut self.rare, RARE_MOUNT_WARMING, warming);
    }

    /// THE RESTART CATCH-UP (the module doc) of engine `engine_index`'s clock of `symbol`, the venue now
    /// announcing its next settlement at `next_ts`: the funding events of every missed settlement the
    /// stored history holds, the misses it lacks named once, and the clock counting them all passed.
    /// `None` when there is nothing to catch up: no history handed in, no clock, a clock this process
    /// armed (not a restored one), or one the venue has not rolled past.
    /// How often: once per paper engine that takes the symbol, per funding-rate observation; its work only for a clock
    /// a restart restored.
    #[cold]
    #[inline(never)]
    fn catch_up_funding(
        &mut self,
        engine_index: usize,
        venue: &str,
        symbol: vike_marketdata::Symbol,
        next_ts: i64,
    ) -> Option<Vec<FundingEvent>> {
        let clock =
            self.engine(engine_index).funding_clocks().iter().find(|c| c.symbol == symbol)?.clone();
        if clock.armed || next_ts <= clock.next_timestamp.max(clock.settled_timestamp) {
            return None;
        }
        // With no booked settlement the clock starts at the one it was told of: nothing before it is owed.
        let after = if clock.settled_timestamp > 0 {
            clock.settled_timestamp
        } else {
            clock.next_timestamp - SAME_SETTLEMENT_MS
        };
        let history = self.hot.config.funding_history.as_mut()?;
        let read = history(venue, symbol.as_str(), after, next_ts);
        let route_key = self.engine(engine_index).route_key;
        let stored = read.unwrap_or_else(|error| {
            tracing::warn!(
                target: "vike_core::core",
                %route_key,
                %symbol,
                %error,
                "PAPER FUNDING CATCH-UP: the stored funding history could not be read"
            );
            Vec::new()
        });
        let (dues, missing) = plan_catch_up(&clock, next_ts, &stored);
        if !missing.is_empty() {
            tracing::warn!(
                target: "vike_core::core",
                %route_key,
                %symbol,
                ?missing,
                "PAPER FUNDING NOT BOOKED: no stored rate for a settlement missed while the node was down"
            );
            // shortcut: past `vike_errors::MAX_LIST_ITEMS` settlements the note lists `…` for the rest (the WARN above
            // lists every one), until the kit has a list kind of figures
            let missing = vike_errors::List::texts(&missing);
            self.say_data(NoteCoreData::FundingNoRate { account: route_key, symbol, missing });
        }
        // The settlement the clock was told of is passed too, whatever millisecond the store stamped it at.
        let passed = dues
            .iter()
            .map(|d| d.settled_timestamp)
            .chain(missing.iter().copied())
            .fold(clock.next_timestamp, i64::max);
        self.engine_mut(engine_index).settle_funding_clock(symbol, passed);
        Some(
            dues.into_iter()
                .filter_map(|d| self.paper_funding_event(engine_index, symbol, d))
                .collect(),
        )
    }

    /// The funding event engine `engine_index` owes for `due` on `symbol`: `ContractValue::funding` on its position at the venue's
    /// funding price (the stated one, else the engine's mark). `None` when the engine is flat there, or
    /// holds no usable price (said once, by name), or the formula answers no finite amount.
    /// How often: once per settlement a paper engine's clock owes (a rolled settlement, a timer, a restart's catch-up);
    /// never for a live engine.
    fn paper_funding_event(
        &mut self,
        engine_index: usize,
        symbol: vike_marketdata::Symbol,
        due: vike_execution::FundingDue,
    ) -> Option<FundingEvent> {
        let engine = self.engine(engine_index);
        let size = engine.gate_position_size_of_key(symbol);
        if size == 0.0 {
            return None;
        }
        let price = due.price.unwrap_or_else(|| engine.mark_of(symbol));
        if !(price.is_finite() && price > 0.0) {
            let route_key = engine.route_key;
            tracing::warn!(
                target: "vike_core::core",
                %route_key,
                %symbol,
                settled_ts = due.settled_timestamp,
                "PAPER FUNDING NOT BOOKED: the engine holds no price for the symbol"
            );
            let settled = due.settled_timestamp;
            self.say_data(NoteCoreData::FundingNoPrice { account: route_key, symbol, settled });
            return None;
        }
        let paid = engine.account.contract_value_of_key(symbol).funding(size, price, due.rate);
        if !paid.is_finite() {
            return None;
        }
        Some(FundingEvent {
            venue: engine.venue,
            symbol,
            position_side: PositionSide::Both,
            funding_rate: due.rate,
            amount: -paid,
            mark_price: Some(price),
            timestamp: due.settled_timestamp,
            // The venue's default account carries no key (its bytes are a venue event's), a labelled one
            // its own, so the journaled event routes back to this engine on a replay.
            route_key: (!engine.route_key.is_default() || engine.route_key.venue != engine.venue)
                .then_some(engine.route_key),
            currency: None,
        })
    }

    /// Fold `charges` as journaled venue events through [`Self::dispatch`], then snapshot when a clock
    /// booked a settlement (`booked`), charged or passed flat.
    /// How often: once per funding-rate observation on a node that charges paper funding, and once per funding timer;
    /// never for a live engine.
    fn book_paper_funding(&mut self, charges: Vec<FundingEvent>, booked: bool) {
        // a history core logs no settlement: a backtest's schedule books thousands (its record carries the sum)
        let logs = self.cold.history_rejections.is_none();
        for event in charges {
            if logs {
                tracing::info!(
                    target: "vike_core::core",
                    venue = %event.venue,
                    symbol = %event.symbol,
                    rate = event.funding_rate,
                    amount = event.amount,
                    price = ?event.mark_price,
                    settled_ts = event.timestamp,
                    "paper funding booked from the venue's rate"
                );
            }
            self.say_data(NoteCoreData::FundingBooked {
                venue: event.venue,
                symbol: event.symbol,
                amount: event.amount,
                rate: event.funding_rate,
                settled: event.timestamp,
            });
            self.dispatch(Ingest::Event(Event::Funding(event)));
        }
        if booked {
            self.write_snap(self.hot.engine.now_ms);
        }
    }
}

/// Two settlement times closer than this are one settlement: a venue's history stamps a settlement a
/// few milliseconds off its round time, and settlements are an hour apart at the closest.
const SAME_SETTLEMENT_MS: i64 = 60_000;

/// What a restored `clock` missed before the venue's next settlement at `next_ts`, planned from the
/// venue's `stored` history `(ts, rate, mark)`: the dues (every stored point after the last booked
/// settlement, or from the one the clock was told of when it booked none) and, apart, the missed
/// settlements the store lacks (the module doc's catch-up), ascending.
/// How often: once per restored paper clock's catch-up after a restart; never on the fold.
fn plan_catch_up(
    clock: &vike_execution::FundingClock,
    next_ts: i64,
    stored: &[(i64, f64, Option<f64>)],
) -> (Vec<vike_execution::FundingDue>, Vec<i64>) {
    let (settled, held) = (clock.settled_timestamp, clock.next_timestamp);
    let near = |a: i64, b: i64| (a - b).abs() < SAME_SETTLEMENT_MS;
    let missed = |ts: i64| {
        ts < next_ts
            && if settled > 0 {
                ts > settled && !near(ts, settled)
            } else {
                ts > held - SAME_SETTLEMENT_MS
            }
    };
    let mut dues: Vec<vike_execution::FundingDue> = stored
        .iter()
        .filter(|&&(ts, rate, _)| missed(ts) && rate.is_finite())
        .map(|&(ts, rate, mark)| vike_execution::FundingDue {
            settled_timestamp: ts,
            rate,
            price: mark.filter(|p| p.is_finite() && *p > 0.0),
        })
        .collect();
    // One per settlement, a guard: a series written before the funding ingest's one-bar-per-hour rule can
    // hold a settlement twice.
    dues.dedup_by(|later, earlier| near(later.settled_timestamp, earlier.settled_timestamp));
    let mut missing: Vec<i64> = (missed(held)
        && !dues.iter().any(|d| near(d.settled_timestamp, held)))
    .then_some(held)
    .into_iter()
    .collect();
    // The settlement times known: the last booked, every due, the one the clock was told of, the venue's next.
    let mut known: Vec<i64> = (settled > 0)
        .then_some(settled)
        .into_iter()
        .chain(dues.iter().map(|d| d.settled_timestamp))
        .chain(missing.iter().copied())
        .chain([next_ts])
        .collect();
    known.sort_unstable();
    // The last booked settlement and the one the venue named next after it are adjacent by its word.
    let adjacent = usize::from(settled > 0 && known.get(1).is_some_and(|&t| near(t, held)));
    let spacing: Vec<i64> = known.windows(2).map(|w| w[1] - w[0]).collect();
    for (i, &gap) in spacing.iter().enumerate().skip(adjacent) {
        let before = if i > 0 { spacing[i - 1] } else { 0 };
        let after = spacing.get(i + 1).copied().unwrap_or(0);
        if let Some(step) = vike_execution::funding_gap(gap, before, after) {
            missing.extend(
                (1..).map(|k| known[i] + k * step).take_while(|&t| t < known[i + 1] - step / 2),
            );
        }
    }
    missing.sort_unstable();
    (dues, missing)
}
