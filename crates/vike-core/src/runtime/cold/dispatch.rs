//! COLD: the core's fold of one message past the backtest path: a symbol's paper book said as it moves between its
//! intervals (`book_of_siblings`, `say_book_silent`), an UNATTRIBUTED venue event refused at a bounded rate
//! (`refuse_unattributed`, its kinds and log: `UNATTRIBUTED_KINDS`, `UnattributedLog`), a fired stop's end, the live
//! notes and the live trade-count arm, the gateway's cursor, a history run's plan asked again (`run_plan`,
//! `run_members`, `rank_run`), the index a plain step left its loop at (`index_in`), and a moment's rare arms (a
//! window closed again, several accounts of one venue, a fill at the open inside the primary's fill scope, a close
//! held). The role's contract:
//! `crates/vike-core/src/runtime/dispatch.rs`; the backtest path: `crates/vike-core/src/runtime/hot/dispatch.rs`.

use std::borrow::Cow;

use crate::runtime::dispatch::{BookRings, CountPoint};
use crate::runtime::hot::dispatch::{count_law_width, index_at};
use crate::runtime::plans::StepHearer;

use super::*;

/// The kinds [`CoreThread::refuse_unattributed`] tells apart, in the order of [`UnattributedLog`]'s
/// arrays: a fill, a funding payment, a liquidation, an account state, anything else.
pub(in crate::runtime) const UNATTRIBUTED_KINDS: [&str; 5] =
    ["fill", "funding", "liquidation", "account state", "event"];

/// What [`CoreThread::refuse_unattributed`] remembers to keep the UNATTRIBUTED log bounded. Core-local
/// and boxed on first use (`CoreCold::unattributed` is `None` until an event is refused), so the
/// fold's struct pays one pointer; not serialized, not state-hashed, not published.
#[derive(Debug, Default)]
pub(crate) struct UnattributedLog {
    /// Full lines logged so far, per kind.
    pub(in crate::runtime) full: [u8; UNATTRIBUTED_KINDS.len()],
    /// Events counted since the last summary, per kind.
    pub(in crate::runtime) suppressed: [u32; UNATTRIBUTED_KINDS.len()],
    /// When the open summary window closes (core clock); `None` until an event is first counted.
    pub(in crate::runtime) window_end_ms: Option<i64>,
}

/// The bar length a trade-count series' slots hold BETWEEN its bars (decision 0315): its last bar's own `width`, so a
/// fill at or after that bar's close is in the bar that opened since (`hot/closed_trades.rs`'s `bar_of`, by the time
/// law `Bar::closed_at`). A bar whose trades all share one millisecond has no width, and `0` is `bar_of`'s "no bar
/// length": it is `-1`, `CoreThread::fold_count_bar`'s "the next bar has opened", which says the same of a fill at or
/// after it.
///
/// How often: never on a history core (`CoreStepper`); once per live trade-count bar and per count series seed
/// (`count_bar_close`, `count_bar_seed`).
pub(crate) fn count_rest_width(width: i64) -> i64 {
    if width > 0 { width } else { -1 }
}

/// The index of `one`, an element of `all`, read off the two addresses ([`index_at`]): what a plain fold's loop that
/// walks its slices by reference asks on its rare exit alone (`CoreThread::run_moment_plain_steps`), so it holds no
/// counter across its strategy calls. Out of line: in line, LLVM carried the formula through the loop as a counter of
/// its own.
///
/// How often: once per plain step of a several-series history run that stopped being plain at a hearer (twice: the
/// member, the hearer).
#[cold]
#[inline(never)]
pub(in crate::runtime) fn index_in<T>(all: &[T], one: &T) -> usize {
    index_at(all, one)
}

/// Say one move of a symbol's paper book: a WARN in its words and a runtime note
/// ([`crate::runtime::cold::journaling::say_into`]). The guard's cells hold what was said.
///
/// How often: once per move of a symbol's paper book between its intervals; never per bar.
fn say_book(rings: &mut BookRings<'_>, note: &NoteCoreData) {
    tracing::warn!(target: "vike_core::core", "{note}");
    crate::runtime::cold::journaling::say_into(
        rings.ring,
        rings.twins,
        rings.cap,
        note.id().word(),
        note.error_code(),
    );
}

/// **Which bar a symbol with several intervals filed hands its paper book and its arms** (`CoreThread::book_bar`'s
/// rule, decision 0307 item 9 as amended 2026-12-09; the owner's ruling that day: "main is always smaller tf; bigger
/// tf is only as data", and his fallback): series `id`'s bar opened at `open`, closing at `close` (`None`: its open
/// plus its length), in a moment of `members`. The rule is `vike_fills::main_series::book_of`'s, which the backtest
/// asks too (`crates/vike-fills/src/main_series.rs`'s module doc): `Ok` when this bar judges, else `Err` with the
/// series whose bars the book takes. This function keeps what the rule does not: the close a longer series judged to
/// in a shorter one's place (`cells[id].2`), and the book's lines, each once a move: `BOOK MOVED` on the first bar that
/// judges in a silent one's place, `BOOK BACK` on the main's first bar that judges again (which clears those cells),
/// and [`say_book_silent`] for a trade-count bar beside time series all asleep.
///
/// ONE function, not generic and out of line: the generic fold reads one bool for a series no other interval of its
/// symbol is filed beside (`CoreSeries::siblings`), and calls this for the others. The only writer of the cells.
///
/// How often: once per member of a moment whose symbol has several intervals filed (`book_bar`); never for a symbol
/// filed at one interval.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn book_of_siblings(
    bars: &indexmap::map::Slice<SeriesKey, CoreSeries>,
    cells: &mut Vec<(i64, u8, i64)>,
    rings: &mut BookRings<'_>,
    id: usize,
    open: i64,
    close: Option<i64>,
    members: &[MomentBar<'_>],
) -> Result<(), usize> {
    use vike_fills::main_series::{Book, BookSeries, book_of, book_rank};
    let Some((own_key, own)) = bars.get_index(id) else { return Ok(()) };
    let Some(rank) = book_rank(own_key.interval, own.bar_ms) else { return Ok(()) };
    let close = close.unwrap_or(vike_marketdata::interval::bar_close(open, own.bar_ms));
    let cell = |cells: &[(i64, u8, i64)], j: usize| cells.get(j).map_or(0, |c| c.2);
    let others = bars.iter().enumerate().filter_map(|(j, (key, s))| {
        if j == id || s.key != own.key {
            return None;
        }
        Some(BookSeries {
            place: j,
            rank: book_rank(key.interval, s.bar_ms)?,
            bar_ms: s.bar_ms,
            last_open: s.closed.last().map(|b| b.timestamp),
            here: members.iter().any(|m| m.appends && m.id == j),
            took: cell(cells, j),
        })
    });
    let (back, took) = match book_of(id, rank, open, close, others) {
        Book::Data(j) => return Err(j),
        Book::Silent(j) => {
            say_book_silent(bars, cells, rings, own.key, close);
            return Err(j);
        }
        Book::Judges { back, took } => (back, took),
    };
    if let Some(j) = back {
        say_book_back(bars, cells, rings, id, j);
    }
    let Some((from, last)) = took else { return Ok(()) };
    if cell(cells, id) == 0
        && let Some((from_key, from_series)) = bars.get_index(from)
    {
        let (venue, symbol) = (own_key.instrument.venue, own_key.instrument.symbol);
        let (from, to) = (from_key.interval, own_key.interval);
        let note = match last {
            Some(last) if from_series.bar_ms > 0 => {
                let closes = close.saturating_sub(last) / from_series.bar_ms;
                NoteCoreData::BookMoved { venue, symbol, from, to, last, closes }
            }
            _ => NoteCoreData::BookMovedNoBar { venue, symbol, from, to },
        };
        say_book(rings, &note);
    }
    if cells.len() <= id {
        cells.resize(id + 1, (0, 0, 0));
    }
    cells[id].2 = close;
    Ok(())
}

/// [`book_of_siblings`]' return of the book to series `id`, whose bar judges again after a longer series judged in its
/// place (`from`, the one that judged furthest): every longer series' cell of the symbol cleared, `BOOK BACK` said.
///
/// How often: once per return of a symbol's paper book to its shorter series.
fn say_book_back(
    bars: &indexmap::map::Slice<SeriesKey, CoreSeries>,
    cells: &mut [(i64, u8, i64)],
    rings: &mut BookRings<'_>,
    id: usize,
    from: usize,
) {
    use vike_fills::main_series::book_rank;
    let Some((own_key, own)) = bars.get_index(id) else { return };
    let rank = book_rank(own_key.interval, own.bar_ms);
    for (j, (key, s)) in bars.iter().enumerate() {
        if s.key == own.key
            && (book_rank(key.interval, s.bar_ms), j) > (rank, id)
            && let Some(c) = cells.get_mut(j)
        {
            c.2 = 0;
        }
    }
    // `from` is a series of `bars` (`book_of_siblings`' loop found it there)
    let Some((from_key, _)) = bars.get_index(from) else { return };
    let (venue, symbol) = (own_key.instrument.venue, own_key.instrument.symbol);
    say_book(
        rings,
        &NoteCoreData::BookBack { venue, symbol, from: from_key.interval, to: own_key.interval },
    );
}

/// **A main series gone silent with nothing to take over, said ONCE a silence** (the owner's ruling of 2026-12-09):
/// every TIME series of `instrument` filed is asleep at `close` (`vike_fills::main_series::awake_at`) while a bar that
/// takes no place of theirs came (a trade-count bar, `book_of_siblings`; a bigger input's, data only:
/// `CoreThread::input_only`), so no bar judges the symbol's stops and paper orders. The main series (the shortest) keeps the last close of the silence
/// said in its cell, so the next bar says nothing more, and a new silence after its bars came back is said again.
///
/// How often: once per silence of a symbol's main series (said once a silence).
#[cold]
#[inline(never)]
pub(super) fn say_book_silent(
    bars: &indexmap::map::Slice<SeriesKey, CoreSeries>,
    cells: &mut Vec<(i64, u8, i64)>,
    rings: &mut BookRings<'_>,
    instrument: vike_model::InstrumentKey,
    close: i64,
) {
    // the main series and its last close
    let mut main: Option<(i64, usize, i64)> = None;
    for (j, (_, s)) in bars.iter().enumerate() {
        if s.key != instrument || s.bar_ms <= 0 {
            continue;
        }
        match vike_fills::main_series::awake_at(
            s.closed.last().map(|b| b.timestamp),
            s.bar_ms,
            close,
            false,
        ) {
            Ok(()) => return,
            Err(last) => {
                if main.is_none_or(|(width, _, _)| s.bar_ms < width) {
                    main = Some((s.bar_ms, j, last.unwrap_or(0)));
                }
            }
        }
    }
    let Some((width, main, last)) = main.filter(|m| m.2 != 0) else { return };
    if cells.get(main).is_some_and(|c| c.2 == last) {
        return;
    }
    if cells.len() <= main {
        cells.resize(main + 1, (0, 0, 0));
    }
    cells[main].2 = last;
    let Some((key, _)) = bars.get_index(main) else { return };
    let (venue, symbol, main) = (key.instrument.venue, key.instrument.symbol, key.interval);
    let closes = close.saturating_sub(last) / width;
    say_book(rings, &NoteCoreData::BookSilent { venue, symbol, main, last, closes });
}

/// How many UNATTRIBUTED events of each KIND are logged in full before the rest are only counted.
const UNATTRIBUTED_FULL_LINES: u8 = 5;
/// Core-clock milliseconds between two summaries of the events that were only counted.
const UNATTRIBUTED_WINDOW_MS: i64 = 10_000;

/// The number of a FIRED core-held stop's close (one of [`CoreCold::fired_stops`]') that the venue ENDED UNFILLED
/// (`OrderRejected`, `OrderCanceled`) and how, as its `RefusalShape` (`core_held.rs`: the shape of the event's error and
/// cause), `None` for any other event and for any other order's end: what
/// `CoreThread::note_fired_stop_end` hears. The event's id becomes its number once here (`orders`, the core's facts),
/// and the membership is asked BEFORE anything is read off it (else every cancel and reject of the watch's ten minutes
/// is copied). Out of line and cold: `fold_venue_event` calls it only while a fired core-held stop is watched.
///
/// How often: never on a history core (`CoreStepper`); once per venue event while a fired core-held stop is watched
/// (`RARE_FIRED_STOPS`).
#[cold]
#[inline(never)]
pub(in crate::runtime) fn fired_stop_end<C: ExecutionClient>(
    cold: &CoreCold<C>,
    orders: &crate::runtime::order_facts::CoreOrders,
    event: &Event,
    order: Option<OrderCoreId>,
) -> Option<(OrderCoreId, super::core_held::RefusalShape)> {
    let order_client_id = match event {
        Event::OrderRejected(r) => r.order_client_id,
        Event::OrderCanceled(c) => c.order_client_id,
        _ => return None,
    };
    // the order's number when its key found it, else the facts asked by its key (no text rendered and looked up)
    let close = order.or_else(|| orders.id_of_key(order_client_id))?;
    if !cold.fired_stops.iter().any(|fs| fs.closes.contains(&close)) {
        return None;
    }
    let (error, cause) = match event {
        Event::OrderRejected(r) => (r.error, None),
        Event::OrderCanceled(c) => (c.error, Some(&c.cause)),
        _ => return None,
    };
    Some((
        close,
        super::core_held::RefusalShape::of_end(error.map(vike_errors::NestedError::written), cause),
    ))
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **A closed bar of an INPUT series no mount hears** ([`Self::input_only`]; decision 0271's live half,
    /// `runtime/cold/inputs.rs`), the body of [`Self::dispatch`]'s `Ingest::BarClose` arm behind its test: the bar is
    /// the inputs' alone, so it is filed into them, steps a strategy whose step waited for it, may complete an open
    /// moment, and folds nothing else.
    ///
    /// How often: live, once per closed bar of an input series no mount hears (only a core whose mounts read inputs:
    /// a bigger timeframe kept as data). In a backtest never: its run does not enter `dispatch`, and a history core's
    /// one-message door reaches this only on a core that opened such an input.
    ///
    /// It takes the update whole and takes it apart here: the arm must not move the bar out before its branch (F0
    /// 2026-12-05, `core-msg`: 13 instr/bar).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn input_bar_closed(&mut self, update: BarUpdate) {
        let key = update.key();
        let BarUpdate { bar, .. } = update;
        self.feed_inputs(&key, std::slice::from_ref(&bar));
        self.data_bar_closed(&key, &bar);
        // …which may be the input bar an open moment waits for (`cold/moment.rs`)
        self.release_complete_moments();
        self.hot.dirty = true;
    }

    /// The dead-man's freshness observe ([`DeadManSilence::observe`]) of a liveness message at `now_all`:
    /// [`Self::dispatch`] tests [`RARE_DEADMAN`] first, so a core with the switch off calls nothing.
    ///
    /// How often: never on a history core (`CoreStepper`); once per liveness message while the dead-man switch is on
    /// (`RARE_DEADMAN`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn observe_deadman(&mut self, now_all: i64) {
        if let Some(dm) = self.cold.deadman.get_mut() {
            dm.observe(now_all);
        }
    }

    /// The `Command::SetMargin` arm, the operator's leverage pill: `symbol`'s initial-margin rate written into every
    /// engine of `venue` (`RiskLimits.initial_margin_by_symbol`, through the text's door
    /// `SymbolRows::set_initial_margin_named`). A symbol an engine books `Cash` (every symbol of a cash account,
    /// decision 0338; a spot pair on any) is margined at no less than 1x there
    /// (`vike_model::MarginMode::margin_rate_floor`, the floor the account's mount and its runtime admissions meet), so
    /// a rate below 1 lends a cash account nothing. Cold and out of line, as the dispatch's other control arms.
    ///
    /// How often: never on a history core (`CoreStepper`); once per operator `Command::SetMargin`.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn set_margin(&mut self, update: MarginUpdate) {
        let MarginUpdate { venue, symbol, initial_margin_requirement: rate } = update;
        for e in std::iter::once(&mut self.hot.engine)
            .chain(self.hot.extra_engines.iter_mut().map(|(_, e)| e))
            .filter(|e| e.venue == venue)
        {
            // shortcut: keyed on the symbol's BOOKED mode, so a pill on a symbol a cash account has not booked yet is
            // written raw (the engine holds no account-wide cash flag); floor by the account once one exists. No
            // sender reaches it today: `Command::SetMargin` has no wire form.
            let rate = e.account.default_margin_mode_of(&symbol).margin_rate_floor(rate);
            e.gate.limits.symbol_rows.set_initial_margin_named(&symbol, rate);
        }
    }

    /// The `Ingest::StreamStatus` arm: a feed-health status CHANGE, the link dead-man's one observe
    /// hook and the mounted pair's `on_feed_status`. Every name arrives typed ([`StreamStatusUpdate`]). Cold and out of
    /// line, as the dispatch's other control arms: a status is an occasional control event, and its body inlined into
    /// `dispatch` cost every market message there a register spill (measured, the F0 bench's `tick-core-msg` rows).
    ///
    /// How often: never on a history core (`CoreStepper`); once per feed-health status change (`Ingest::StreamStatus`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn note_stream_status(&mut self, update: StreamStatusUpdate) {
        let StreamStatusUpdate { venue, symbol, stream, status } = update;
        // THE CONNECTION-STATE DEAD-MAN's ONE observe hook. This arm — not the
        // tick/quote/trade/bar/book fold — is where the switch learns anything, so the
        // p99<10µs core hop pays nothing for it: a status change is an
        // OCCASIONAL control event the producer fires only on a transition. Gated on
        // `is_some`, so a default core pays one `Option` branch on a message it already
        // pays a strategy dispatch for. A RECOVERY is the one thing worth a line: the
        // trip's own `warn!` lives in the sweep, and this is its `info!` twin.
        // A `Disconnected` of a price-only venue that holds nothing opens no window
        // (`link_window_may_open`: one `Option` test elsewhere, and only for a `Disconnected`);
        // it is REMEMBERED instead, and the sweep that finds the venue holding something opens
        // the window from it (`DeadManLink::remember_down`).
        // The source is read off the word's arm, and the latch keys its windows by the typed names
        // (`crates/vike-execution/src/link_deadman.rs`).
        let may_open = status != FeedStatus::Disconnected || self.link_window_may_open(venue);
        if let Some(ldm) = self.cold.link_deadman.as_mut() {
            let source = vike_venues::link_deadman::DeadManLinkSource::of(stream);
            let observed = if may_open {
                ldm.observe(venue, symbol, source, status, self.hot.engine.now_ms)
            } else {
                ldm.remember_down(venue, symbol, source);
                DeadManLinkObservation::Quiet
            };
            match observed {
                DeadManLinkObservation::Quiet => {}
                DeadManLinkObservation::Recovered => tracing::info!(
                    target: "vike_core::link_deadman",
                    %venue,
                    %symbol,
                    %stream,
                    ?source,
                    "LINK RECOVERED after a dead-man trip: the switch re-arms for the next \
                     outage, and a venue it halted is released at the next link sweep once \
                     none of that venue's links is down"
                ),
                // The key is NOT clear: another source still holds its own trip, so the
                // line above would be false. Say which source came back and that the key
                // is still tripped.
                DeadManLinkObservation::RecoveredWhileAnotherSourceStaysTripped => {
                    tracing::info!(
                        target: "vike_core::link_deadman",
                        %venue,
                        %symbol,
                        %stream,
                        ?source,
                        "LINK SOURCE RECOVERED after a dead-man trip, but another source of \
                         this venue/symbol is STILL tripped: only this source re-armed, and \
                         the venue stays halted until none of its links is down"
                    )
                }
            }
        }
        self.drive_strategy_feed_status(venue, symbol, status);
    }

    /// The `Ingest::Flow` arm: the mounted pair's `on_flow_toxicity`, the StreamStatus arm's twin. Cold and out of line, as
    /// [`Self::note_stream_status`] is and for its reason.
    ///
    /// How often: never on a history core (`CoreStepper`); once per `Ingest::Flow` message.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn note_flow(&mut self, update: FlowUpdate) {
        let FlowUpdate { venue, symbol, flow } = update;
        self.drive_strategy_flow(venue, symbol, flow);
    }

    /// [`Self::fold_moment_one`]'s bar of a window it already closed (`last`, the series' last close): the same window
    /// closing again on a reconnect overlap replaces it idempotently, an older one is a stale replay and is dropped.
    ///
    /// How often: never on a history core (`CoreStepper`); once per bar of a window a live feed closes again (a
    /// reconnect overlap), or of an older one (a stale replay).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fold_moment_again(
        &mut self,
        id: usize,
        bar: Cow<'_, Bar>,
        last: i64,
    ) {
        let timestamp = bar.timestamp;
        if timestamp == last {
            self.hot.bars[id].replace_last(bar.into_owned());
        }
        self.close_forming(id, timestamp);
    }

    /// Series `id`'s [`RunPlan`] as the plan rows answer now (each with its debug check).
    ///
    /// How often: once per series of a history run at its first step, and at the first step after a writer moved the
    /// plan generation.
    #[cold]
    #[inline(never)]
    pub(crate) fn run_plan(&mut self, id: usize) -> RunPlan {
        let account = self.series_account(id);
        let book = self.series_book(id);
        let mut hearers: Vec<StepHearer> = Vec::new();
        while let Some(slot) = self.bar_hearer(id, hearers.len()) {
            hearers.push(self.step_hearer_now(slot));
        }
        // the one engine's rule; a core of several engines' plain moment reads its own (`multi_plain`)
        let plain = account == Some(0)
            && hearers
                .iter()
                .all(|h| h.plan.engine == 0 && !h.plan.tail && !h.plan.declared && !h.extras);
        // a one-series step's, folded out of line (`fold_run_bar_rare`): a `fill = "close"` hearer's tail too (a quiet
        // step's hold would open and let go with nothing filed; one that buffered opens it), never a step hook's
        let plain_one = account == Some(0)
            && hearers
                .iter()
                .all(|h| h.plan.engine == 0 && !h.plan.bar_step && !h.plan.declared && !h.extras);
        if plain_one && !plain {
            self.rare |= RARE_RUN_CLOSE_PLAIN;
        }
        // no kept cell: the plan's first close finds it
        RunPlan {
            at: self.hot.plan_gen,
            account,
            // one engine per account, so an index never passes a u32; were one to, `u32::MAX` fails at `engine_mut`
            engine: account.map_or(0, |i| u32::try_from(i).unwrap_or(u32::MAX)),
            book,
            hearers: hearers.into_boxed_slice(),
            mark: Default::default(),
            plain,
            plain_one,
        }
    }

    /// **The RARE-WORK WORD of a one-series history run's step whose gate moved out of line**: [`Self::run_owes`] with
    /// the plan read as `RunPlan::plain_one` (a `fill = "close"` hearer's tail folds on the plain path's `CLOSE` copy)
    /// and the armed conditional's bit ([`RARE_EMULATED_ARMS`], which stays set once a book is filed) left out, its one
    /// phase on a run's step (P5, [`Self::fire_conditionals_on_bar`] on the run's `key`) asked of the step's own `bar`
    /// instead: `key`'s book fires nothing on it and stays as it is (`ConditionalArms::check_bar_quiet`), so the plain
    /// step, which folds no P5, folds what the rare one would. The judges are the same; only the gates before them
    /// moved.
    ///
    /// How often: once per step of a one-series history run while a conditional is armed or its plan holds a
    /// `fill = "close"` hearer (`fold_run_bar_rare`, and a debug build's plain step); never on another run.
    #[cold]
    #[inline(never)]
    pub(crate) fn run_bar_owes(
        &self,
        plan: &RunPlan,
        close: i64,
        key: vike_model::InstrumentKey,
        bar: &Bar,
    ) -> bool {
        plan.at != self.hot.plan_gen
            || !plan.plain_one
            || self.run_core_owes::<false, { RARE_OWED & !RARE_EMULATED_ARMS }>(close)
            || crate::emulator::armed_book(&self.cold.emulated.order_emulation_arms, key)
                .is_some_and(|book| !book.check_bar_quiet(bar))
    }

    /// `fold_run_bar`'s P0 past its one test of the word ([`RARE_INTAKE_WORK`], [`RARE_EMULATED_ARMS`] or
    /// [`RARE_RUN_CLOSE_PLAIN`] set): while a conditional is armed or a plan held a `fill = "close"` hearer, the gated
    /// word asked of the step's own bar ([`Self::run_bar_owes`], at the clock the run stamped, the step's close);
    /// owing nothing, the step folds PLAIN (`fold_run_plain`'s `CLOSE` copy, and a count step's last width point, as a
    /// stretch's end writes it) and the answer is `true`: the fold is done. Else P0's work (`moment_intake_work`; a
    /// gated step owes while there is any) and `false`: the fold goes on. The run ends either as a step that was not
    /// plain (the boundary, the sink, the deadlines), so the next step asks the whole word again: a stretch's join reads
    /// only the clock's fact, never these gates, and the stretch's plain fold is main's.
    ///
    /// How often: once per step of a one-series history run its word owes while a conditional is armed, a plan held a
    /// `fill = "close"` hearer or P0 has work (`fold_run_bar`); never on a run with none of them.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fold_run_bar_rare<const COUNT: bool>(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        history: &BarHistory,
        plan: &mut RunPlan,
    ) -> bool {
        let Some(bar) = history.last() else { return true };
        if self.rare & (RARE_EMULATED_ARMS | RARE_RUN_CLOSE_PLAIN) != 0
            && !self.run_bar_owes(plan, self.hot.engine.now_ms, key, bar)
        {
            if self.fold_run_plain::<COUNT, true>(id, key, history, plan) && COUNT {
                self.run_plain_count_closed(id);
            }
            return true;
        }
        if self.rare & RARE_INTAKE_WORK != 0 {
            self.moment_intake_work(id, bar, true);
        }
        false
    }

    /// **A history run's next SEGMENT**: how many of its next steps fold before a conversion's intake is next due, each
    /// member's bars still to step made by `aheads` (their opens; the first member's count is the run's steps left, the
    /// most any segment gets), and the intake word ([`RARE_INTAKE_WORK`]) set for them. `aheads` is a closure holding the
    /// run's slices by value, so the iterator is built in this cold frame and the run's loop keeps nothing for it: built
    /// in the loop, its bounds and the first member's count put `run_moments`' plan word and the run's slice out of
    /// registers (callgrind 2026-12-27, `xv-core 100000`: +0.8 instructions a step over main), and a closure holding a
    /// reference to the run's `Vec` lets the `Vec` escape, so its plain moments reload its length after every call (+1
    /// an idle step). A run
    /// whose intake has only its conversions to do (`CoreCold::conversions`) and whose every answer stands past the next
    /// open (its span, `vike_execution::ConversionSeries::steady_span`) gets the steps before the first span's end with
    /// the word CLEAR, so it folds them plain ([`CoreCold::conversions_steady`] says why it is clear); one whose intake
    /// is due at the next open (a first offer, an answer that stands for its moment alone, a span's end, a mount to
    /// start) gets that ONE step with the word set; one with other intake work for good (an input, a lowered combo)
    /// gets every step left with the word set, as a run with no conversion gets them with its word as it is. No step
    /// left (a run's end): the word set again and no step. The run asks again when the steps are spent, its word then
    /// asked whole, so a cleared segment's end is the next step's intake.
    ///
    /// How often: at a history run's start and end; on a converting run, once more per segment: twice per conversion
    /// bar and once per moment its intake is due at.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn run_intake_steps<'b, I: Iterator<Item = &'b [Bar]>>(
        &mut self,
        aheads: impl FnOnce() -> I,
    ) -> usize {
        let mut aheads = aheads().peekable();
        let left = aheads.peek().map_or(0, |bars| bars.len());
        if self.cold.conversions.is_empty() {
            return left;
        }
        self.rare |= RARE_INTAKE_WORK;
        self.cold.conversions_steady = false;
        if !self.cold.inputs.keys.is_empty() || self.cold.combos_lowered {
            return left;
        }
        // the first open an intake is due at: a span's end, or now where an answer stands for its moment alone
        let due = (self.cold.conversions.iter())
            .map(|(.., steady)| if steady.is_empty() { i64::MIN } else { steady.end })
            .min()
            .unwrap_or(i64::MIN);
        let steps = aheads.map(|bars| bars.partition_point(|b| b.timestamp < due)).min();
        let steps = match steps {
            None => 0,
            Some(0) => 1,
            Some(_) if self.cold.mounts_unstarted => 1,
            Some(steps) => {
                self.rare &= !RARE_INTAKE_WORK;
                self.cold.conversions_steady = true;
                steps
            }
        };
        steps.min(left)
    }

    /// A debug build's check of a run's read of `plan`, series `id`'s: the rows the tables answer now are the kept ones
    /// (a writer that moved one without moving the plan generation fails here, as `runtime/plans.rs` asks of every
    /// plan read). A hearer's step row is compared while its slot holds a mount: one a hook's panic emptied is listed
    /// and never stepped (`run_steps`), and its strategy's answers went with it.
    ///
    /// How often: debug builds only, once per read of a history run's plan.
    #[cfg(debug_assertions)]
    pub(in crate::runtime) fn debug_check_run_plan(&mut self, id: usize, plan: &RunPlan) {
        let now = self.run_plan(id);
        let rows = |hearers: &[StepHearer]| -> Vec<(usize, Option<StepHearer>)> {
            hearers
                .iter()
                .map(|h| (h.slot, self.hot.mounts[h.slot].is_some().then_some(*h)))
                .collect()
        };
        assert_eq!(
            (plan.account, plan.engine, plan.book, rows(&plan.hearers[..])),
            (now.account, now.engine, now.book, rows(&now.hearers[..])),
            "series {id}'s run plan moved with no writer moving the plan generation"
        );
    }

    /// [`Self::run_fill_at_open`] inside the primary's fill scope, on a core of one engine (`fold_run_moment`,
    /// `run_moment_plain_rest`): the account's book takes the bar and its fills fold scoped ([`Self::pump_client_scoped`]),
    /// then deliver. Its own copy, so the unscoped P1 ([`Self::run_fill_at_open`]) carries no test for a scope.
    ///
    /// How often: once per member of a several-series history run on a core of one engine whose book filled at the open
    /// (`fold_run_moment`, `run_moment_plain_rest`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn run_fill_at_open_scoped(
        &mut self,
        id: usize,
        bar: &Bar,
        plan: &mut RunPlan,
    ) {
        if plan.at != self.hot.plan_gen {
            *plan = self.run_plan(id);
        }
        #[cfg(debug_assertions)]
        self.debug_check_run_plan(id, plan);
        debug_assert!(
            self.rare & RARE_MULTI_ACCOUNT == 0 && self.hot.extra_engines.is_empty(),
            "a fill scope is opened on a core of one engine"
        );
        if let Some(engine_index) = plan.account {
            self.engine_mut(engine_index).client.on_bar_sides_at(plan.book, bar, None);
            // the book's bar clock: what it fills is on the walk of the bar after the decision
            self.pump_client_scoped(vike_model::FillMode::NextOpen);
            self.dispatch_applied_fills();
        }
    }

    /// **The live TRADE-COUNT arm** (decision 0315): `msg`, an `Ingest::CountBarClose` or an `Ingest::CountBarSeed`, whole,
    /// to [`Self::count_bar_close`] or [`Self::count_bar_seed`]. ONE arm of `dispatch` for both, the message handed on
    /// unopened: an arm each moved the quote lane's code (F0, 2026-12-02: `tick-core-msg` +21 instr/quote), this one
    /// moved it down. `dispatch` hands no other variant here.
    ///
    /// How often: never on a history core (`CoreStepper`); once per live `Ingest::CountBarClose` or
    /// `Ingest::CountBarSeed`.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn count_ingest(&mut self, msg: Ingest) {
        match msg {
            Ingest::CountBarClose { update, close_ms } => self.count_bar_close(*update, close_ms),
            Ingest::CountBarSeed { seed, closes } => self.count_bar_seed(*seed, closes),
            _ => {}
        }
    }

    /// **A live TRADE-COUNT bar** (the `Ingest::CountBarClose` arm, decision 0315): the series' `bar`, closed at
    /// `close`, through [`Self::fold_count_bar`], the history stepper's count door's fold, so a live count bar folds as
    /// a backtest's does. What only a live feed needs sits around it: a bar that OPENS before the series' last bar is a
    /// stale replay and folds nothing (a burst's bars share an open, so an equal open is a new bar); a close before the
    /// bar's open (a trade the feed delivered out of time order closed it) is read as the open; and once folded, the
    /// bar's width stays in the slots that trade the series ([`count_rest_width`]), so a fill between two count bars
    /// books in the bar that opened after the last close (`hot/closed_trades.rs`'s `bar_of`), as a time series' fill
    /// after its close does. The core keeps no close of its own: a field on `CoreThread` moved the simulator's codegen in
    /// the bench binary they share (F0, 2026-12-02: `sim` +10.48 instr/bar).
    ///
    /// How often: never on a history core (`CoreStepper`); once per live trade-count bar.
    fn count_bar_close(&mut self, update: BarUpdate, close: i64) {
        let id = self.bar_series_id(update.lane, update.key());
        let BarUpdate { bar, .. } = update;
        let open = bar.timestamp;
        if self.hot.bars[id].closed.last().is_some_and(|last| open < last.timestamp) {
            return;
        }
        let close = close.max(open);
        self.fold_count_bar(id, Cow::Owned(bar), close);
        self.count_width(id, count_rest_width(count_law_width(CountPoint::Bar { open, close })));
    }

    /// A trade-count series' SEED (the `Ingest::CountBarSeed` arm): the series' history replaced, as a time seed
    /// replaces its own, and, when `closes` is index for index with the bars, the last bar's width written in the slots
    /// that trade the series, as after a live count bar. A count series is no input (the grammar refuses it) and no
    /// moment waits for it.
    ///
    /// How often: never on a history core (`CoreStepper`); once per trade-count series seed (a subscribe, a reconnect).
    fn count_bar_seed(&mut self, seed: BarSeed, closes: Vec<i64>) {
        let key = seed.key();
        let BarSeed { bars, .. } = seed;
        let width = match (bars.last(), closes.last()) {
            (Some(last), Some(&close)) if closes.len() == bars.len() => {
                Some(count_law_width(CountPoint::Bar { open: last.timestamp, close }))
            }
            _ => None,
        };
        let id = self.series_id(key);
        let series = &mut self.hot.bars[id];
        series.seed(bars);
        series.forming = None;
        self.hot.dirty = true;
        if let Some(width) = width {
            self.count_width(id, count_rest_width(width));
        }
        // a started live mount whose warm start is due steps the seed before any live bar (`warm_start.rs`)
        if self.rare & RARE_MOUNT_WARM_DUE != 0 {
            self.warm_series_hearers(id);
        }
    }

    /// The bar length P7 stamps a close fill of a mount on member `k`'s series by when its symbol's paper book takes
    /// series `book`'s bars instead ([`Self::book_bar`]): `book`'s own length when its bar is in the moment, else the
    /// span from the book's last bar's open to member `k`'s close, so the stamp is the moment's close either way
    /// (decision 0307 item 9) and the fill meets the last bar the book has (a bar missing from its moment does not exist
    /// there, item 6).
    ///
    /// How often: once per member of a moment whose symbol's paper book takes another series' bars (`book_bar`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn book_width(
        &self,
        members: &[MomentBar<'_>],
        k: usize,
        book: usize,
    ) -> i64 {
        let present = members.iter().any(|m| m.appends() && m.id == book);
        let close = members[k]
            .bar
            .as_ref()
            .map(|bar| bar.timestamp.saturating_add(self.hot.bars[members[k].id].bar_ms));
        self.book_span(book, close.filter(|_| !present))
    }

    /// The bar length that stamps a close fill at `close` on series `book`'s last bar (the span from its open), or
    /// `book`'s own length where `close` is `None` (its bar is in the moment) or it has no bar: [`Self::book_width`]'s,
    /// and an input-only trade-count bar's ([`Self::fold_count_bar`]), whose book's bar is never in its moment.
    ///
    /// How often: once per member whose symbol's paper book takes another series' bars (`book_width`), and per such
    /// trade-count bar (`fold_count_bar`).
    pub(in crate::runtime) fn book_span(&self, book: usize, close: Option<i64>) -> i64 {
        let series = &self.hot.bars[book];
        match (series.closed.last(), close) {
            (Some(last), Some(close)) => close.saturating_sub(last.timestamp),
            _ => series.bar_ms,
        }
    }

    /// The members of a HISTORY RUN over series `ids` (`crate::history::CoreStepper::run`), each with `sources`' entry
    /// of the same place (a refcount of its series' history, which the run holds apart for all of it): a refcount of
    /// that history, the run's for all of it, and its whole source borrowed, put in rank order ([`Self::rank_run`]).
    ///
    /// How often: once per several-series history run, at its start.
    pub(crate) fn run_members<'s>(
        &mut self,
        ids: impl Iterator<Item = usize>,
        sources: &'s [BarHistory],
    ) -> Vec<RunMember<'s>> {
        let mut members: Vec<RunMember<'s>> = ids
            .zip(sources)
            .map(|(id, source)| {
                let series = &self.hot.bars[id];
                debug_assert!(
                    BarHistory::ptr_eq(&series.closed, source),
                    "a run holds its series' history"
                );
                RunMember {
                    id,
                    history: source.clone(),
                    source: source.source(),
                    // written by every step before a phase reads it
                    bar: &Bar {
                        timestamp: 0,
                        open: 0.0,
                        high: 0.0,
                        low: 0.0,
                        close: 0.0,
                        volume: 0.0,
                        symbol: None,
                    },
                    bar_ms: series.bar_ms,
                    plan: RunPlan::stale(),
                    key: series.key,
                    marked: false,
                }
            })
            .collect();
        self.rank_run(&mut members);
        members
    }

    /// A run's `members` in RANK order ([`Self::rank_moment`]'s rule): what a moment asks per moment, which a run asks
    /// again only when the plan generation moved or a series was filed (the ranks move with nothing else).
    ///
    /// How often: once per several-series history run, and again after the plan generation moved or a series was filed.
    #[cold]
    #[inline(never)]
    pub(crate) fn rank_run(&mut self, members: &mut [RunMember]) {
        for m in members.iter() {
            self.series_rank(m.id);
        }
        let ranks = &self.cold.bar_rank;
        members.sort_by_key(|m| (ranks.get(m.id).copied().unwrap_or((u32::MAX, u32::MAX)), m.id));
    }

    /// A `MULTI` plain moment's fills at the open of member `j`, whose book filled (`fold_run_moment_plain::<true>`):
    /// the fills folded and delivered and the members after it at the open, as [`Self::run_moment_plain_rest`] folds
    /// them, then whether the run's word is still zero ([`Self::run_moment_owes`]): `true`, the moment's P2 to P6 stay on
    /// the plain path (no account check, conditional or close is due, and every phase answers as the rare one would);
    /// `false`, they are [`Self::fold_run_moment_after_open`]'s.
    ///
    /// How often: once per member whose book filled at the open of a plain moment of a several-engine run
    /// (`fold_run_moment_plain::<true>`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fold_fills_at_open(
        &mut self,
        members: &mut [RunMember],
        j: usize,
    ) -> bool {
        self.pump_client_as(vike_model::FillMode::NextOpen);
        self.dispatch_applied_fills();
        for m in members[j + 1..].iter_mut() {
            self.run_fill_at_open(m.id, m.bar, &mut m.plan);
        }
        !self.run_moment_owes(members, self.hot.engine.now_ms)
    }

    /// [`Self::fold_run_moment`]'s tail when one is due ([`Self::moment_tail`]): its members as a moment's door hands
    /// them, each appending with its own bar length (each is its symbol's book bar, `RunMember`'s doc), for P7's
    /// widths.
    ///
    /// How often: once per moment of a several-series history run with a close held (a `fill = "close"` mount).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn run_moment_tail(&mut self, members: &[RunMember]) {
        let bars: Vec<MomentBar<'_>> = members
            .iter()
            .map(|m| MomentBar {
                id: m.id,
                bar: Some(Cow::Borrowed(m.bar)),
                sides: None,
                appends: true,
                copied: false,
                symbol: m.key.symbol,
                history: None,
                book_ms: m.bar_ms,
            })
            .collect();
        self.moment_tail(&bars);
    }

    /// [`Self::moment_fill_at_open`] on a multi-account core: every engine of the venue (`engines_of_venue`), its
    /// primary among them. Out of line on purpose: inlined into both folds it held registers across the
    /// single-account path every other core takes, and which callee code size tipped them decided `fold_moment_one`'s
    /// spills (+7 instr/bar from edits that touch no bar line).
    ///
    /// How often: never on a single-account core: once per member of a moment while several accounts of one venue run
    /// (`RARE_MULTI_ACCOUNT`).
    #[inline(never)]
    pub(in crate::runtime) fn moment_fill_at_open_multi(
        &mut self,
        id: usize,
        bar: &Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        let symbol = self.hot.bars[id].key.symbol;
        let mut k = 0;
        while let Some(engine_index) = self.series_route_engine(id, k) {
            k += 1;
            if self.engine(engine_index).accepts_symbol_key(symbol) {
                // The series symbol is stamped once in the intake, so a multi-book paper client
                // can route and every consumer agrees on the same bar; single-book clients
                // ignore `bar.symbol` (r7 law intact). A bar folded from quotes carries its
                // sides: the paper book fills a buy on the ask's path and a sell on the
                // bid's (owner, 2026-11-16).
                self.engine_mut(engine_index).client.on_bar_sides(bar, sides);
                self.pump_client_as(vike_model::FillMode::NextOpen);
                self.dispatch_applied_fills();
            }
        }
    }

    /// **Say that a venue event was refused as UNATTRIBUTED — at a bounded rate.** Reached only from
    /// the `None` arm of [`Self::fold_venue_event`], so it is `#[cold]` and `#[inline(never)]`: the
    /// hot function it is inlined into carries one call and none of this.
    ///
    /// The first [`UNATTRIBUTED_FULL_LINES`] events of each KIND get the full treatment: a WARN and a
    /// recent-events note (both allocate). After that the event is only COUNTED (`u32` adds, no
    /// allocation, no log), and one summary WARN per [`UNATTRIBUTED_WINDOW_MS`] of core clock carries
    /// the counts. The window opens at the first counted event, so an event after a quiet spell never
    /// reports a stale count; a flood that stops inside a window leaves its last count unreported.
    /// The state is an [`UnattributedLog`].
    ///
    /// `now_ms` is the dispatch's own clock read; this takes none of its own (a replay core's clock
    /// hands out one recorded stamp per read).
    ///
    /// How often: never on a history core (`CoreStepper`); once per venue event no engine is found for (the `None` arm
    /// of `fold_venue_event`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn refuse_unattributed(&mut self, event: &Event, now_ms: i64) {
        let (slot, venue, symbol, note) = match event {
            Event::Fill(f) => (
                0,
                f.venue.word(),
                f.symbol.as_str(),
                NoteCoreRouting::UnattributedFill { venue: f.venue, symbol: f.symbol },
            ),
            Event::Funding(f) => (
                1,
                f.venue.word(),
                f.symbol.as_str(),
                NoteCoreRouting::UnattributedFunding { venue: f.venue, symbol: f.symbol },
            ),
            Event::PositionLiquidated(p) => {
                let note =
                    NoteCoreRouting::UnattributedLiquidation { venue: p.venue, symbol: p.symbol };
                (2, p.venue.word(), p.symbol.as_str(), note)
            }
            Event::AccountState(a) => (
                3,
                a.venue.word(),
                "",
                NoteCoreRouting::UnattributedAccountState { venue: a.venue },
            ),
            // a commission adjustment of a fill that names no order of ours: counted with the others, but named
            Event::CommissionCorrection(f) => {
                let note = NoteCoreRouting::UnattributedCommissionCorrection {
                    venue: f.venue,
                    symbol: f.symbol,
                };
                (4, f.venue.word(), f.symbol.as_str(), note)
            }
            // every other event: not this tap's business
            _ => (4, "", "", NoteCoreRouting::UnattributedOther),
        };
        let kind = UNATTRIBUTED_KINDS[slot];
        let log = self.cold.unattributed.get_or_insert_with(Default::default);
        if log.full[slot] < UNATTRIBUTED_FULL_LINES {
            log.full[slot] += 1;
            tracing::warn!(
                target: "vike_core::core",
                venue,
                symbol,
                "UNATTRIBUTED venue {kind}: it names no order this process placed and no single \
                 account of its venue can own it (several accounts could, or none runs here, and \
                 nothing names one), so NOTHING was folded. Each account's own reconcile pass \
                 re-converges its book against the venue's per-account position report."
            );
            self.say_routing(note);
            return;
        }
        log.suppressed[slot] = log.suppressed[slot].saturating_add(1);
        match log.window_end_ms {
            None => log.window_end_ms = Some(now_ms.saturating_add(UNATTRIBUTED_WINDOW_MS)),
            Some(end) if now_ms >= end => {
                let [fills, fundings, liquidations, account_states, others] = log.suppressed;
                log.suppressed = [0; UNATTRIBUTED_KINDS.len()];
                log.window_end_ms = Some(now_ms.saturating_add(UNATTRIBUTED_WINDOW_MS));
                tracing::warn!(
                    target: "vike_core::core",
                    fills,
                    fundings,
                    liquidations,
                    account_states,
                    others,
                    window_ms = UNATTRIBUTED_WINDOW_MS,
                    "UNATTRIBUTED venue events SUPPRESSED since the last report (each kind logs \
                     its first few in full, then only this count): nothing was folded. Each \
                     account's own reconcile pass re-converges its book."
                );
            }
            Some(_) => {}
        }
    }

    /// Is `g` an event this core already holds: the ring's cursor for its account is in the SAME
    /// epoch and at or past `g`'s `seq`? Inside one epoch the gateway delivers strictly after the
    /// cursor, so such an event is a redelivery (a reader that reconnected with events still in
    /// flight, a resume point older than the core's own). A different epoch is never a redelivery
    /// (a restarted gateway's ring begins again), and an account with no cursor yet has none to
    /// be at or below. The decision reads only the held cursor, so the journal and the live fold
    /// agree and a replay of the journal never needs it. [`EventRingCursor::after`] stays the ONE
    /// advance rule: this only asks whether there is anything to advance. Out of line: the cursors are
    /// `CoreCold`'s, which no inlined fold code names.
    ///
    /// How often: never on a history core (`CoreStepper`); once per gateway event (`Ingest::GatewayEvent`).
    #[inline(never)]
    pub(in crate::runtime) fn gateway_redelivered(&self, g: &GatewayEvent) -> bool {
        self.cold.gateway_cursors.iter().any(|(key, held)| {
            *key == g.route_key
                && held.gateway_epoch == g.cursor.gateway_epoch
                && g.cursor.sequence <= held.sequence
        })
    }

    /// Hold the cursor of the gateway ring `route_key` names (journal v18): the resume point the next
    /// `Snapshot` stamps and a restart presents. A linear scan over one entry per gateway account; the
    /// first event of an account pushes it, later ones advance it by [`EventRingCursor::after`], the
    /// one rule the boot restore's tail fold uses too. Out of line, as `gateway_redelivered` is.
    ///
    /// How often: never on a history core (`CoreStepper`); once per gateway event the core folds.
    #[inline(never)]
    pub(in crate::runtime) fn note_gateway_cursor(
        &mut self,
        route_key: AccountRef,
        cursor: EventRingCursor,
    ) {
        match self.cold.gateway_cursors.iter_mut().find(|(key, _)| *key == route_key) {
            Some((_, held)) => *held = held.after(cursor),
            None => self.cold.gateway_cursors.push((route_key, cursor)),
        }
    }
}
