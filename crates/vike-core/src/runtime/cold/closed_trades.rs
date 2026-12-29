//! COLD: a mount's closed trades past the per-fill booking: the hand-off to the closed-trade archive, the ledger a
//! mount comes up with (`restore_closed_trades`), the rows a `Snapshot` carries, the journal's waiting ledgers and
//! a restart's tail, and the forced closes booked as liquidations, with their types. The role's contract:
//! `crates/vike-core/src/runtime/mount/closed_trades.rs`; the booking of every delivered fill:
//! `crates/vike-core/src/runtime/hot/closed_trades.rs`.

use std::collections::VecDeque;

use crate::runtime::hot::closed_trades::bar_of;
use vike_journal::fold::{TradeClosedTail, TradeClosedTailBooked};
use vike_journal::{JournalSnapshotBarClock, JournalSnapshotClosedTrades};
use vike_trade_ledger::{OpenLot, TradeClosedLedger};

use super::*;

/// What the closed-trade ARCHIVE holds of one mount's rows (`vike_journal::TradeClosedArchive`): rows `0..next` were
/// handed to it, and the sequence numbers of the ones it may not have synced yet, oldest first.
#[derive(Debug, Clone, Default)]
pub(crate) struct TradeClosedMountArchive {
    next: u64,
    unsynced: VecDeque<u64>,
}

impl TradeClosedMountArchive {
    /// A ledger whose rows `0..archived` the archive holds on disk already.
    ///
    /// How often: never on a bench row; once per mount that comes up with a journal's ledger (`restore_closed_trades`).
    fn from(archived: u64) -> Self {
        TradeClosedMountArchive { next: archived, unsynced: VecDeque::new() }
    }

    /// How many of the rows are on disk, the archive's thread having synced every sequence number up to `durable`.
    ///
    /// How often: never on a bench row; once per live mount per `Snapshot` the core writes (`closed_trades_for_snap`),
    /// and once per stop that parks a mount's ledger (`share_park`).
    pub(in crate::runtime) fn archived(&self, durable: u64) -> u64 {
        let synced = self.unsynced.partition_point(|&s| s <= durable);
        self.next - (self.unsynced.len() - synced) as u64
    }
}

/// The index of the bar a fill at `ts` falls in, counted from a `Snapshot`'s bar clock over the periods `calendar`'s
/// market traded in (`runtime/cold/bar_grid.rs`'s `bar_at`): what [`bar_of`] counts over the series the venue stores,
/// whose newest closed bar is the clock's. On a TRADE-COUNT mount (decision 0315: no bar length, its last bar's own
/// width) [`bar_of`]'s law over that one bar: a fill at or after its close is in the bar that opened since, the only
/// one the tail can know of. `0` with no clock (a mount that had no bar yet) and with neither length (a clock written
/// before the width was).
///
/// How often: never on a bench row; once per fill and per liquidation holder of the journal's tail at assembly, and
/// once per stream fill of a waiting mount's order (`CoreThread::tail_bar`).
pub(in crate::runtime) fn clock_bar(
    clock: Option<JournalSnapshotBarClock>,
    calendar: Option<&vike_venues::SessionCalendar>,
    ts: i64,
) -> usize {
    let Some(c) = clock else { return 0 };
    if c.bar_ms > 0 {
        return super::bar_grid::bar_at((c.timestamp, c.index), c.bar_ms, calendar, ts);
    }
    match c.last_bar_width_ms {
        Some(width) if vike_marketdata::interval::bar_close(c.timestamp, width) <= ts => {
            c.index + 1
        }
        Some(_) => c.index,
        None => 0,
    }
}

/// The bar clock of `closed`, a mount's series of bars `bar_ms` long: its newest bar and that bar's index, and on a
/// trade-count series (`bar_ms` `0`) the `width` its slot holds between bars (`0`: none yet).
///
/// How often: never on a bench row; once per live mount per `Snapshot` the core writes (`closed_trades_for_snap`).
fn clock_of(closed: &[Bar], bar_ms: i64, width: i64) -> Option<JournalSnapshotBarClock> {
    let last = closed.last()?;
    Some(JournalSnapshotBarClock {
        timestamp: last.timestamp,
        index: closed.len() - 1,
        bar_ms,
        last_bar_width_ms: (bar_ms == 0 && width != 0).then_some(width),
    })
}

/// A mount's closed-trade ledger as a `Snapshot` carries it ([`JournalSnapshotClosedTrades`]): the rows after the `archived` the
/// archive holds on disk, and its lots exactly.
///
/// How often: never on a bench row; once per live mount and per waiting ledger per `Snapshot` the core writes
/// (`closed_trades_for_snap`).
fn snap_of(
    mount_id: MountId,
    ledger: Option<&TradeClosedLedger>,
    clock: Option<JournalSnapshotBarClock>,
    archived: u64,
) -> JournalSnapshotClosedTrades {
    let all = ledger.map_or(&[][..], TradeClosedLedger::rows);
    let rows = all[usize::try_from(archived).unwrap_or(usize::MAX).min(all.len())..].to_vec();
    let lots = ledger.map_or(&[][..], TradeClosedLedger::lots).iter().map(OpenLot::state);
    JournalSnapshotClosedTrades { mount_id, archived, rows, lots: lots.collect(), bar_clock: clock }
}

/// A journal's closed-trade ledger for a mount id no slot has taken yet ([`CoreCold::pending_closed`]): the
/// ledger resumed from the archive and the `Snapshot`, the journal's tail booked on it, the bar clock the tail counted
/// from, and how many of its rows the archive holds on disk.
#[derive(Debug, Clone, Default)]
pub(crate) struct TradeClosedPendingLedger {
    ledger: TradeClosedLedger,
    clock: Option<JournalSnapshotBarClock>,
    archived: u64,
}

impl TradeClosedPendingLedger {
    /// The ledger `snap` holds (the boot restore's copy: the archive's rows in front of the `Snapshot`'s), resumed
    /// (`TradeClosedLedger::resumed`).
    ///
    /// How often: never on a bench row; once per closed-trade ledger the journal holds, at assembly.
    pub(crate) fn of(snap: &JournalSnapshotClosedTrades) -> Self {
        let lots = snap.lots.iter().map(OpenLot::resumed);
        TradeClosedPendingLedger {
            ledger: TradeClosedLedger::resumed(snap.rows.clone(), lots.collect()).without_marks(),
            clock: snap.bar_clock,
            archived: snap.archived,
        }
    }

    /// A stopped mount's ledger, parked under its id with the bar clock it counted by and how many of its rows the
    /// archive holds on disk (decision 0113's verdict 5: `mount_policy.rs`'s `share_park`).
    ///
    /// How often: never on a bench row; once per stop of a mount that holds a closed-trade ledger.
    pub(crate) fn parked(
        ledger: TradeClosedLedger,
        clock: Option<JournalSnapshotBarClock>,
        archived: u64,
    ) -> Self {
        TradeClosedPendingLedger { ledger, clock, archived }
    }
}

/// A LIQUIDATION as the mounts' ledgers book it ([`CoreThread::book_liquidation`]): which instrument (its typed key,
/// the event's venue, kept by an engine: [`CoreThread::kept_venue`]), which side
/// of it was closed (`None`: whichever side a ledger holds, a one-way position), how much (`0.0`: all of it),
/// at what price, the commission of the whole in the money the contract settles in (as a delivered fill states its
/// commission), and when. `Copy`: built where a forced close is booked, never kept.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TradeClosedLiquidation {
    pub(crate) key: vike_model::InstrumentKey,
    pub(crate) held: Option<i32>,
    pub(crate) qty: f64,
    pub(crate) price: f64,
    pub(crate) commission: f64,
    pub(crate) timestamp: i64,
}

impl TradeClosedLiquidation {
    /// The venue liquidation the ACCOUNT of `venue` booked (`applied`: the quantity it closed and the commission it
    /// charged, as of its fold), as the mounts' ledgers book it: on the side closed (none named when the account held
    /// nothing of a one-way position), its commission in the money the contract settles in. Its quantity is `0.0`
    /// when the account closed nothing, which a booking reads as "all of it": a caller books only a positive one.
    /// How often: never on a bench row; once per venue liquidation a core with a mount folds, and once per venue
    /// liquidation of the tail a restart books.
    #[cold]
    fn booked(
        venue: vike_model::Venue,
        applied: &vike_execution::execution_engine::AppliedLiquidation,
    ) -> Self {
        TradeClosedLiquidation {
            key: vike_model::InstrumentKey { venue, symbol: applied.symbol },
            held: (applied.side != 0).then_some(applied.side),
            qty: applied.qty,
            price: applied.price,
            commission: applied.value.in_settle(applied.charge, applied.price),
            timestamp: applied.timestamp,
        }
    }

    /// What `lots` hold of the liquidated symbol, on the side it closed: `(side, quantity)`, `None` for nothing.
    ///
    /// How often: never on a bench row; once per mount on the engine per forced close (`liquidation_holders`), and once
    /// per waiting ledger per liquidation of a restart's tail.
    fn held_in(&self, lots: &[OpenLot]) -> Option<(i32, f64)> {
        let symbol = self.key.symbol;
        let side = lots
            .iter()
            .filter(|l| l.symbol == symbol)
            .map(|l| l.side)
            .find(|s| self.held.is_none_or(|h| h == *s))?;
        let on_side = lots.iter().filter(|l| l.symbol == symbol && l.side == side);
        Some((side, vike_math::summation::compensated_sum(on_side.map(|l| l.qty))))
    }

    /// The closing fill of `qty` of what a holder holds on `side`, at `fee`, its part of the commission
    /// ([`commission_parts`]).
    ///
    /// How often: never on a bench row; once per holder a forced close or a liquidation of a restart's tail reaches.
    fn fill(&self, side: i32, qty: f64, fee: f64) -> Fill {
        Fill {
            side: -side,
            size: qty,
            price: self.price,
            commission: fee,
            timestamp: self.timestamp,
            is_maker: false,
            symbol: self.key.symbol,
            // the ledger books it and reads no mode
            mode: vike_model::FillMode::Venue,
            order_strategy_id: None,
            rebalance_strategy_id: None,
        }
    }
}

/// The share each of `holders` (`(holder, side, quantity)`, in order) takes of `liquidation`: `(holder, side, quantity)`
/// of every one reached, up to what is left of the liquidated quantity (all of it for `0.0`), and the whole the
/// commission is shared over.
///
/// How often: never on a bench row; once per forced close of a position a mount holds, live or of a restart's tail.
fn shares<K>(
    liquidation: &TradeClosedLiquidation,
    holders: Vec<(K, i32, f64)>,
) -> (Vec<(K, i32, f64)>, f64) {
    let whole = if liquidation.qty > 0.0 {
        liquidation.qty
    } else {
        vike_math::summation::compensated_sum(holders.iter().map(|h| h.2))
    };
    let mut left = whole;
    let mut out = Vec::new();
    for (k, side, held) in holders {
        let qty = left.min(held);
        if qty <= 1e-12 {
            break;
        }
        left -= qty;
        out.push((k, side, qty));
    }
    (out, whole)
}

/// **The part of `commission` each of `reached` takes** ([`shares`]' holders and their `whole`), in their order: every
/// one but the last `commission * quantity / whole`; when they close the whole, the last takes what is left of it
/// instead, so the parts add back to the commission. The ONE split of a forced close's commission: the live booking
/// ([`CoreThread::book_liquidation_with`], for the closed trade's and for the share's) and a restart's tail
/// ([`CoreThread::book_tail_liquidation`]) both ask it.
/// How often: never on a bench row; a few times per forced close of a position a mount holds, live or of a restart's
/// tail.
#[cold]
fn commission_parts<K>(commission: f64, reached: &[(K, i32, f64)], whole: f64) -> Vec<f64> {
    // the holders close the whole when nothing of it is left past them (`shares`' own count)
    let left = reached.iter().fold(whole, |left, r| left - r.2);
    let last = if left <= 1e-12 { reached.len().checked_sub(1) } else { None };
    let mut given = 0.0;
    let part = |(n, r): (usize, &(K, i32, f64))| {
        let taken = if Some(n) == last { commission - given } else { commission * r.2 / whole };
        given += taken;
        taken
    };
    reached.iter().enumerate().map(part).collect()
}

/// **The one line a forced close says when it left its account flat and mounts' closed trades still hold `held` lots of
/// `liquidation`'s position** (one quantity per holder, nothing said for none): a live core's
/// ([`CoreThread::liquidation_say_lots_left`]) and a restart's tail ([`CoreThread::book_closed_tail`]).
/// How often: never on a bench row; live, once per forced close that leaves its account flat; at assembly, once per
/// such liquidation of the journal's tail.
#[cold]
#[inline(never)]
fn say_lots_left(liquidation: &TradeClosedLiquidation, held: impl Iterator<Item = f64>) {
    let held: Vec<f64> = held.collect();
    let lots = vike_math::summation::compensated_sum(held.iter().copied());
    if lots > 1e-12 {
        tracing::warn!(
            target: "vike_core::core",
            venue = %liquidation.key.venue,
            symbol = %liquidation.key.symbol,
            mounts = held.len(),
            lots,
            "a forced close left the account flat and a mount's closed trades still hold lots of the \
             position: its share held more than the account before the close (an operator's ticket closed \
             part of the position), and the close took out of it only what the account closed"
        );
    }
}

/// A mount's first closed-trade ledger, one made without marks (`TradeClosedLedger::without_marks`: the core never
/// marks a bar on it, so no closed row waits for one), made once a mount, always out of
/// [`CoreThread::book_closed_trade`]'s line.
/// `book_closed_trade` is generic, so its code is each instantiating crate's: std's `#[inline]` `Arc::default` was
/// left out of line while one codegen unit held both of a crate's instantiations (two callers), and was inlined into
/// the per-fill booking (+2.9 instructions a fill) when a change in another crate's generic code there split them
/// (F0 of 2026-12-13, the bar bench's `core` and `folio-core` rows). Not `#[cold]`: that moved the booking's
/// registers and cost +2 a fill of its own.
///
/// How often: once per mount, at its first booked fill (`book_closed_trade`); never per fill.
#[inline(never)]
pub(in crate::runtime) fn new_closed_ledger() -> Arc<TradeClosedLedger> {
    Arc::new(TradeClosedLedger::default().without_marks())
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **Hand the closed-trade archive every row of mount `i` it was not handed yet** (the module doc's "A restart"):
    /// one copy and one channel send per row, nothing on a booking that closed none (a length compare), nothing on a
    /// core with no archive. The archive's thread writes them; no disk work here. Out of line, so a booking names no
    /// archive.
    ///
    /// How often: never on a history core (it has no archive: `RARE_CLOSED_ARCHIVE` is clear); live, once per fill
    /// booked on a core with an archive, and once per mount that comes up with a journal's ledger.
    #[cold]
    #[inline(never)]
    pub(crate) fn archive_closed(&mut self, i: usize) {
        let (Some(archive), Some(ledger)) =
            (self.cold.closed_archive.get_mut(), self.hot.mount_closed[i].as_deref())
        else {
            return;
        };
        let a = &mut self.cold.mount_archive[i];
        let rows = ledger.rows();
        let from = usize::try_from(a.next).unwrap_or(usize::MAX);
        if from >= rows.len() {
            return;
        }
        let durable = archive.durable();
        while a.unsynced.front().is_some_and(|&s| s <= durable) {
            a.unsynced.pop_front();
        }
        for r in &rows[from..] {
            a.unsynced.push_back(archive.enqueue(self.hot.mount_ids.slot(i), a.next, r.clone()));
            a.next += 1;
        }
    }

    /// Mount `i`'s closed-trade ledger as it comes up at `at` (both doors, after the mount's own ledger was
    /// restored): the journal's for its id (`CoreCold::pending_closed`, the tail already booked on it), else
    /// one lot per open row of its restored ledger at the row's average price, with no commission (the module doc's "A
    /// restart"); and a trade-count slot's width, so a lot or a fill before the series' next bar books in the bar it
    /// falls in. Nothing for a tombstone.
    ///
    /// How often: never per bar; once per mount that comes up (the assembly, a mount at run time, an account change).
    pub(crate) fn restore_closed_trades(&mut self, i: usize, at: i64) {
        // the slot's ledger is replaced: its step broker takes the new one at its next step (`ready_mount_broker`), as
        // a booking lends it in place (`book_closed_trade`)
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
        self.hot.mount_closed[i] = None;
        self.cold.mount_closed_clock[i] = None;
        self.cold.mount_archive[i] = TradeClosedMountArchive::default();
        if self.hot.mounts[i].is_none() {
            return;
        }
        let pending = self.cold.pending_closed.remove(self.hot.mount_ids.slot(i));
        // A trade-count slot holds its series' width before anything reads it (a slot whose interval states a length
        // keeps that): the one another slot following the series holds now (a mount added beside it: every slot of a
        // series holds each width, `count_width`), else its last bar's as its count arm left it (`count_bar_close`),
        // which the `Snapshot`'s clock kept.
        if self.mount_bar_ms(i) == 0 {
            let id = self.mount_series_id(i);
            let followed = (0..self.hot.mounts.len())
                .filter(|&s| s != i && id.is_some() && self.mount_series_id(s) == id)
                .map(|s| self.mount_bar_ms(s))
                .find(|&w| w != 0);
            let kept = pending.as_ref().and_then(|p| p.clock?.last_bar_width_ms);
            if let Some(width) = followed.or(kept) {
                if self.hot.mount_bar_ms.len() <= i {
                    self.hot.mount_bar_ms.resize(i + 1, None);
                }
                self.hot.mount_bar_ms[i] = Some(width);
            }
        }
        if let Some(p) = pending {
            let holds = !p.ledger.rows().is_empty() || !p.ledger.lots().is_empty();
            self.hot.mount_closed[i] = holds.then(|| Arc::new(p.ledger));
            self.cold.mount_closed_clock[i] = p.clock;
            // The rows the archive does not hold on disk (the `Snapshot`'s own, and the tail's) go to it now.
            self.cold.mount_archive[i] = TradeClosedMountArchive::from(p.archived);
            self.archive_closed(i);
            return;
        }
        let Some(m) = self.hot.mounts[i].as_ref() else { return };
        let attr = &self.hot.mount_attribution[i];
        let own = std::iter::once((m.venue, m.symbol.as_str(), attr.size, attr.average_price));
        let legs = attr
            .legs
            .iter()
            .map(|l| (l.key.venue, l.key.symbol.as_str(), l.attr.size, l.attr.average_price));
        let instrument = vike_model::InstrumentKey::new(m.venue, &m.symbol);
        let closed =
            self.series_of(instrument, self.mount_interval(i)).map(|id| &self.hot.bars[id]);
        let closed = closed.map_or(&[][..], |s| s.closed.as_slice());
        // the slot's bar length, its interval's, or a live trade-count slot's last bar's own (decision 0315)
        let bar = bar_of(closed, self.mount_bar_ms(i), at);
        let mut ledger: Option<TradeClosedLedger> = None;
        for (venue, symbol, size, avg_px) in own.chain(legs).filter(|r| r.2.abs() > 1e-12) {
            let fill = Fill {
                side: if size > 0.0 { 1 } else { -1 },
                size: size.abs(),
                price: avg_px,
                commission: 0.0,
                timestamp: at,
                is_maker: false,
                symbol: symbol.into(),
                mode: vike_model::FillMode::Venue,
                order_strategy_id: None,
                rebalance_strategy_id: None,
            };
            let engine_index = self.route_of_venue(EngineRoute::Mount(i), venue).unwrap_or(0);
            let value = self.engine(engine_index).account.contract_value_of_key(fill.symbol);
            ledger
                .get_or_insert_with(|| TradeClosedLedger::default().without_marks())
                .apply(&fill, "", bar, value, 1.0);
        }
        self.hot.mount_closed[i] = ledger.map(Arc::new);
    }

    /// Every closed-trade ledger a `Snapshot` carries (`CoreThread::write_snap`): one per LIVE mount, empty or not, with
    /// its bar clock (so a restart knows the ledger is the `Snapshot`'s and books the tail on it; a series with no bar
    /// yet keeps the clock the ledger was resumed with) and only the rows the archive does not hold on disk, then the
    /// journal's ledgers still waiting for their mount, by id. O(lots + unsynced rows).
    ///
    /// How often: never per bar; once per `Snapshot` the core writes (`write_snap`).
    pub(crate) fn closed_trades_for_snap(&self) -> Vec<JournalSnapshotClosedTrades> {
        let durable =
            self.cold.closed_archive.as_ref().map_or(0, vike_journal::TradeClosedArchive::durable);
        let live = (0..self.hot.mounts.len()).filter_map(|i| {
            let m = self.hot.mounts[i].as_ref()?;
            let interval = self.mount_interval(i);
            let bar_ms =
                interval.and_then(vike_marketdata::interval::BarInterval::step_ms).unwrap_or(0);
            let series =
                self.series_of(vike_model::InstrumentKey::new(m.venue, &m.symbol), interval);
            // a trade-count slot's last bar width, as its count arm keeps it between bars (`count_bar_close`)
            let width = self.mount_bar_ms(i);
            let clock = series.and_then(|id| clock_of(&self.hot.bars[id].closed, bar_ms, width));
            let clock = clock.or(self.cold.mount_closed_clock.get(i).copied().flatten());
            let archived = self.cold.mount_archive[i].archived(durable);
            Some(snap_of(
                self.hot.mount_ids.slot(i),
                self.hot.mount_closed[i].as_deref(),
                clock,
                archived,
            ))
        });
        // the ledgers no slot took, in their ids' TEXT order: the `Snapshot`'s bytes, as the journal wrote them
        let mut pending: Vec<_> = self.cold.pending_closed.iter().collect();
        pending.sort_unstable_by(|a, b| a.0.name().cmp(b.0.name()));
        let pending =
            pending.into_iter().map(|(id, p)| snap_of(id, Some(&p.ledger), p.clock, p.archived));
        live.chain(pending).collect()
    }

    /// **Book the journal's TAIL on the ledgers the `Snapshot` held** (the module doc's "A restart"), at assembly, before
    /// any mount takes its ledger: each fill of a mount's order through the call that booked it live (the value the
    /// strategy is handed and the commission in the settle money, `CoreThread::dispatch_applied_fills`'s), at the bar the
    /// ledger's clock counts by the mount's calendar (`Self::tail_bar`), and each liquidation as
    /// [`Self::book_liquidation`] books one. **An entry that carries what the account booked for it** (`booked`: the
    /// replay core's account, at the moment it folded the event) **books that value and that commission**, as the fill
    /// lane books `AppliedFill::fx`, and a liquidation's the quantity the account closed too: this core's account is
    /// never asked again, at the rate and with the position the tail ended on. A fill's
    /// mount is the one this core's ownership table names for its order, else the one the journal names. A ledger the
    /// `Snapshot` did not hold is not booked on: a mount without one holds its restored position, which already holds the
    /// tail. **The SHARE the `Snapshot` gave a mount takes the tail too** (its rows, `MountAttribution`, as the fill lane
    /// and a forced close fold them: [`Self::share_tail_fold`]), for an id the ownership file holds no ledger of
    /// (`file_ledgers`): the file's is written per fill and holds the tail already. A forced close that left its account
    /// flat with lots still held says so, as live ([`say_lots_left`]).
    ///
    /// How often: never on a bench row; once, at assembly.
    pub(crate) fn book_closed_tail(
        &mut self,
        tail: Vec<TradeClosedTail>,
        file_ledgers: &MountTable<()>,
    ) {
        for item in tail {
            match item {
                TradeClosedTail::Fill { fill: f, owner, margin_close, booked } => {
                    let slot = self.mount_of_key_on(None, f.order_client_id);
                    let id = slot.map(|i| self.hot.mount_ids.slot(i)).or(owner);
                    let engine_index = match slot.or_else(|| id.and_then(|id| self.slot_of(id))) {
                        Some(i) => self.route_of_key(EngineRoute::Mount(i), f.venue),
                        None => self.engine_index_for_sole_account_of(f.venue),
                    };
                    let engine_index = engine_index.unwrap_or(0);
                    // what the account folded the fill with; else the fill's own terms (a single-currency account)
                    let (value, commission) = match booked {
                        Some(fx) => (fx.value, fx.charge),
                        None => {
                            let value =
                                self.engine(engine_index).account.base_value_of_key(f.symbol);
                            (value, vike_execution::Account::commission_in_settle(value, &f))
                        }
                    };
                    // …and a share row's, as the fill lane reads them (`fill_row_terms`)
                    let row_terms = match booked {
                        Some(fx) => (fx.value, fx.charge),
                        None => {
                            let value =
                                self.engine(engine_index).account.contract_value_of_key(f.symbol);
                            (value, vike_execution::Account::commission_in_quote(value, &f))
                        }
                    };
                    if margin_close {
                        // a venue no engine keeps reaches no mount's route, so no ledger holds it
                        if let Some(venue) = self.kept_venue(f.venue) {
                            let liquidation = TradeClosedLiquidation {
                                key: vike_model::InstrumentKey { venue, symbol: f.symbol },
                                held: Some(-f.side),
                                qty: f.last_qty,
                                price: f.last_price,
                                commission,
                                timestamp: f.timestamp,
                            };
                            let value = booked.map(|fx| fx.value);
                            self.book_tail_liquidation(
                                engine_index,
                                liquidation,
                                (value, row_terms),
                                file_ledgers,
                            );
                        }
                        // shortcut: the account's position after a forced close's fill is not stated in the tail, so
                        // its "lots left" is not said again at the restart; state it in `AppliedFx` if one is missed
                        continue;
                    }
                    if let Some(id) = id.filter(|&id| !file_ledgers.contains_key(id)) {
                        let key = vike_model::InstrumentKey { venue: f.venue, symbol: f.symbol };
                        let fold = (f.side, f.last_qty, f.last_price);
                        self.share_tail_fold(id, (engine_index, key), fold, row_terms);
                    }
                    let Some(id) = id.filter(|&id| self.cold.pending_closed.contains_key(id))
                    else {
                        continue;
                    };
                    self.book_pending_fill(id, &f, (value, commission));
                }
                TradeClosedTail::Liquidated(event, booked) => {
                    let engine_index = match event.route_key {
                        Some(key) => self.engine_index_for_route_key(key),
                        None => self.engine_index_for_sole_account_of(event.venue),
                    };
                    let Some(engine_index) = engine_index else { continue };
                    // What the account booked when it folded the event: the quantity it closed (`0.0`: nothing, so
                    // nothing is booked, as live), its commission and its value, a share row's commission in the
                    // account's money (the live booking's `(applied.value, applied.charge)`).
                    // shortcut: a replay core with no mount states no liquidation (only a core with a mount reads
                    // one, `CoreThread::fold_venue_event`), so the tail of a keyed or several-engine base that names
                    // no mount books the frame as this core's account reads it now; state it from the engine's own
                    // fold if a node ever shows such a tail.
                    let venue = self.engine(engine_index).venue;
                    let flat = booked
                        .filter(|applied| applied.flat)
                        .map(|applied| TradeClosedLiquidation::booked(venue, &applied));
                    let terms = match booked {
                        Some(applied) => (applied.qty > 0.0).then(|| {
                            let row = (applied.value, applied.charge);
                            (
                                TradeClosedLiquidation::booked(venue, &applied),
                                Some(applied.value),
                                row,
                            )
                        }),
                        None => self.liquidation_of(engine_index, &event).map(|l| {
                            let account = &self.engine(engine_index).account;
                            let value = account.contract_value_of_key(event.symbol);
                            (l, None, (value, account.commission_of_liquidation(&event)))
                        }),
                    };
                    if let Some((liquidation, value, row)) = terms {
                        self.book_tail_liquidation(
                            engine_index,
                            liquidation,
                            (value, row),
                            file_ledgers,
                        );
                    }
                    // …and, as live, a liquidation that left the account flat says the lots still held
                    if let Some(liquidation) = flat {
                        let held = self.tail_holders(engine_index, &liquidation);
                        say_lots_left(&liquidation, held.iter().map(|h| h.2));
                    }
                }
            }
        }
    }

    /// **Book fill `f` of mount id `id`'s order on the closed-trade ledger the journal holds for that id, which no slot
    /// took** (`CoreCold::pending_closed`; its caller checked that it holds one): at the bar its clock counts by the
    /// mount's calendar ([`Self::tail_bar`]), with `value` the contract value and `fee` the commission in the settle
    /// money, as the strategy would be handed them.
    /// How often: never on a bench row; once per fill of the journal's tail at assembly ([`Self::book_closed_tail`]),
    /// and once per stream fill of a waiting mount's order (`CoreThread::fold_unbound_fill`).
    #[cold]
    #[inline(never)]
    pub(crate) fn book_pending_fill(
        &mut self,
        id: MountId,
        f: &vike_model::events::FillEvent,
        (value, fee): (vike_model::ContractValue, f64),
    ) {
        let bar = self.tail_bar(id, (f.venue.word(), f.symbol.as_str()), f.timestamp);
        let fill = Fill {
            side: f.side,
            size: f.last_qty,
            price: f.last_price,
            commission: fee,
            timestamp: f.timestamp,
            is_maker: f.liquidity_side.is_maker(),
            symbol: f.symbol,
            mode: vike_model::FillMode::Venue,
            order_strategy_id: None,
            rebalance_strategy_id: None,
        };
        let p = self.cold.pending_closed.get_mut(id).expect("its caller checked it holds one");
        p.ledger.apply(&fill, "", bar, value, 1.0);
    }

    /// The live slot that carries mount id `id`.
    ///
    /// How often: never on a bench row; once per fill and per waiting ledger of the journal's tail at assembly, and
    /// once per stream fill of a waiting mount's order (`tail_bar`).
    fn slot_of(&self, id: MountId) -> Option<usize> {
        self.hot.mount_ids.live_slot(id, &self.hot.mounts)
    }

    /// The bar a tail fill at `ts` falls in on pending ledger `id`, by its bar clock ([`clock_bar`]) and the
    /// trading calendar of the mount's own market (`vike_catalog::trading_calendar` of the class its KEPT row states,
    /// `CoreConfig::session_rows`: its slot's market, else the fill's `market`, the mount's own for a one-symbol
    /// mount), so a market's closed hours inside the tail count no bar.
    ///
    /// How often: never on a bench row; once per fill and per liquidation holder of the journal's tail at assembly, and
    /// once per stream fill of a waiting mount's order (`book_pending_fill`).
    fn tail_bar(&self, id: MountId, market: (&str, &str), ts: i64) -> usize {
        let calendar_of = |venue: &str, symbol: &str| {
            // The mount's and the fill's symbol are user names (decision 0290): its row is the one that spells it.
            let row =
                vike_catalog::kept_row_of_user_name(&self.hot.config.session_rows, venue, symbol)
                    .ok();
            vike_catalog::trading_calendar(venue, row)
        };
        let calendar = match self.slot_of(id).and_then(|i| self.hot.mounts[i].as_ref()) {
            Some(m) => calendar_of(m.venue.word(), &m.symbol),
            None => calendar_of(market.0, market.1),
        };
        clock_bar(self.cold.pending_closed.get(id).and_then(|p| p.clock), calendar.as_ref(), ts)
    }

    /// A liquidation of the journal's tail booked on the pending ledgers that hold it on engine `engine_index`
    /// ([`Self::tail_holders`]), at `value`: the one the account folded it with, else (`None`) this core's own. Its
    /// commission is split among them as the live booking splits it ([`commission_parts`]), and each holder's part folds
    /// into its share too, by `row` (the value and the WHOLE commission the account booked, as the live booking's row
    /// terms), for an id the ownership file holds no ledger of (`file_ledgers`: [`Self::share_tail_fold`]).
    ///
    /// How often: never on a bench row; once per liquidation of the journal's tail at assembly (`book_closed_tail`).
    fn book_tail_liquidation(
        &mut self,
        engine_index: usize,
        liquidation: TradeClosedLiquidation,
        (value, row): (Option<vike_model::ContractValue>, (vike_model::ContractValue, f64)),
        file_ledgers: &MountTable<()>,
    ) {
        let holders = self.tail_holders(engine_index, &liquidation);
        let symbol = liquidation.key.symbol.as_str();
        let value = value.unwrap_or_else(|| {
            self.engine(engine_index).account.contract_value_of_key(liquidation.key.symbol)
        });
        let (reached, whole) = shares(&liquidation, holders);
        let fees = commission_parts(liquidation.commission, &reached, whole);
        let commissions = commission_parts(row.1, &reached, whole);
        for (((id, side, qty), fee), commission) in reached.into_iter().zip(fees).zip(commissions) {
            let market = (liquidation.key.venue.word(), symbol);
            let bar = self.tail_bar(id, market, liquidation.timestamp);
            let p = self.cold.pending_closed.get_mut(id).expect("a holder is pending");
            let fill = liquidation.fill(side, qty, fee);
            p.ledger.apply(&fill, "", bar, value, 1.0);
            if !file_ledgers.contains_key(id) {
                let fold = (fill.side, qty, fill.price);
                self.share_tail_fold(
                    id,
                    (engine_index, liquidation.key),
                    fold,
                    (row.0, commission),
                );
            }
        }
    }

    /// The pending ledgers that hold lots `liquidation` closes on engine `engine_index` (a slot's own route, else the
    /// venue's sole account), slots first in mount order, then the rest by id text, the order the journal's ledgers came
    /// in: `(id, side, quantity)` of each, as [`Self::liquidation_holders`] lists a live core's.
    ///
    /// How often: never on a bench row; once per liquidation of the journal's tail at assembly, and once more for one
    /// that left its account flat.
    fn tail_holders(
        &self,
        engine_index: usize,
        liquidation: &TradeClosedLiquidation,
    ) -> Vec<(MountId, i32, f64)> {
        let mut ids: Vec<MountId> = (0..self.hot.mounts.len())
            .filter(|&i| self.hot.mounts[i].is_some())
            .map(|i| self.hot.mount_ids.slot(i))
            .filter(|&id| self.cold.pending_closed.contains_key(id))
            .collect();
        let mut rest: Vec<MountId> =
            self.cold.pending_closed.keys().filter(|id| !ids.contains(id)).collect();
        rest.sort_unstable_by(|&a, &b| a.name().cmp(b.name()));
        ids.extend(rest);
        let mut holders = Vec::new();
        for id in ids {
            let engine = match self.slot_of(id) {
                Some(i) => self.route_of_key(EngineRoute::Mount(i), liquidation.key.venue),
                None => self.engine_index_for_sole_account_of(liquidation.key.venue),
            };
            if engine != Some(engine_index) {
                continue;
            }
            // every id here is one the table holds
            let Some(p) = self.cold.pending_closed.get(id) else { continue };
            if let Some((side, held)) = liquidation.held_in(p.ledger.lots()) {
                holders.push((id, side, held));
            }
        }
        holders
    }

    /// **State what the account booked for a fill of the tail, on a REPLAY core** (the module doc's "A restart"): the
    /// pair the fill lane reads (`AppliedFill::fx`: `vike_execution::Account::applied_fx`, after the fold), for a
    /// fill engine `engine_index` folded on an account that holds a foreign-quoted symbol. `cause` is the fold the
    /// execution report states (`CoreThread::journal_execution_report`, which calls this). Nothing on any other core
    /// (`CoreCold::closed_tail_recorder` is the refold's alone), for any other cause, or on a single-currency
    /// account, whose fill states its own terms.
    /// How often: never on a bench row or a live core (its caller reads one `Option` per order event, on its cold
    /// report path); on a replay core, once per fill of the tail a boot refolds.
    #[cold]
    #[inline(never)]
    pub(crate) fn record_tail_fill(
        &self,
        engine_index: Option<usize>,
        cause: &crate::runtime::execution_report::ExecutionReportCause<'_>,
    ) {
        use crate::runtime::execution_report::ExecutionReportCause;
        let (
            Some(recorder),
            Some(engine_index),
            ExecutionReportCause::Event {
                event: Event::Fill(f), fold: EventBusFold::Applied, ..
            },
        ) = (&self.cold.closed_tail_recorder, engine_index, cause)
        else {
            return;
        };
        let account = &self.engine(engine_index).account;
        if account.has_foreign_quote() {
            // a boot that no longer listens reads nothing: there is no one to state it to
            let _ = recorder
                .send(TradeClosedTailBooked::Fill(f.trade_id.clone(), account.applied_fx(f)));
        }
    }

    /// **State what the account booked for a venue liquidation, on a REPLAY core** (the module doc's "A restart"):
    /// `applied`, the account's own answer for the event it just folded, which [`Self::book_liquidation`] books at this
    /// moment and a boot books on its closed-trade ledgers as the tail's. Nothing on any other core
    /// (`CoreCold::closed_tail_recorder` is the refold's alone).
    /// How often: never on a bench row; live, one `Option` read per venue liquidation on a core with a mount; on a
    /// replay core, once per venue liquidation of the tail a boot refolds.
    #[cold]
    #[inline(never)]
    fn record_tail_liquidation(
        &self,
        applied: vike_execution::execution_engine::AppliedLiquidation,
    ) {
        if let Some(recorder) = &self.cold.closed_tail_recorder {
            // a boot that no longer listens reads nothing: there is no one to state it to
            let _ = recorder.send(TradeClosedTailBooked::Liquidated(applied));
        }
    }

    /// **Book the venue's own LIQUIDATION into the mounts that hold it, and into their shares**: what engine
    /// `engine_index`'s ACCOUNT booked for the event it just folded (`vike_execution::Engine::take_applied_liquidation`:
    /// the quantity it closed and the commission it charged), through [`Self::book_liquidation_with`], so a share takes
    /// what the account booked and an event the account closed nothing for books nothing in any share. A mount that
    /// still holds lots of a position the account ended flat on is said once ([`Self::liquidation_say_lots_left`]).
    /// How often: never on a bench row; live, once per venue liquidation an engine applies on a core with a mount.
    #[cold]
    #[inline(never)]
    pub(crate) fn book_liquidation(&mut self, engine_index: usize) {
        let engine = self.engine_mut(engine_index);
        let Some(applied) = engine.take_applied_liquidation() else { return };
        let liquidation = TradeClosedLiquidation::booked(engine.venue, &applied);
        // a replay core states it for the boot's closed-trade ledgers (the module doc's "A restart")
        self.record_tail_liquidation(applied);
        // the booking reads a quantity of `0.0` as "all of it": the account closed nothing, so nothing is booked
        if applied.qty > 0.0 {
            self.book_liquidation_with(engine_index, liquidation, (applied.value, applied.charge));
        }
        if applied.flat {
            self.liquidation_say_lots_left(engine_index, &liquidation);
        }
        // a stopped strategy's parked share never exceeds what the operator's share of the account still holds
        if self.rare & RARE_SHARES_PARKED != 0 {
            self.share_clamp(engine_index, liquidation.key);
        }
    }

    /// **Say that a forced close left the ACCOUNT flat while a mount's closed trades still hold lots of the position**
    /// (`liquidation`'s, on engine `engine_index`): that mount's share held more than the account before the close (an
    /// operator's ticket closed part of the position, which is not the mount's trade: decision 0116), and the close
    /// took out of it only what the account closed. The ONE place the divergence is said, for the venue's own
    /// liquidation ([`Self::book_liquidation`]) and the core's own forced closes ([`Self::book_margin_call_fill`]),
    /// after the booking; the lots are left as they are (a waiting mount's share counts as its lots). Its caller has
    /// read that the account ended flat.
    /// How often: never on a bench row; live, once per forced close that leaves its account flat (a venue
    /// liquidation, the last fill of a margin call's or a Flatten's close).
    #[cold]
    #[inline(never)]
    fn liquidation_say_lots_left(&self, engine_index: usize, liquidation: &TradeClosedLiquidation) {
        let left = self.liquidation_holders(engine_index, liquidation);
        say_lots_left(liquidation, left.iter().map(|h| h.2));
    }

    /// The mounts that hold lots `liquidation` closes on engine `engine_index`, oldest mount first: `((id, slot), side,
    /// quantity)` of every live mount whose own route for the liquidation's venue is that engine and whose ledger holds
    /// lots of its symbol (on the side closed, when the liquidation names one), then of every mount WAITING for its slot
    /// whose share holds it there (slot `None`, by id text: [`Self::share_waiting_on`], a running strategy's share).
    /// How often: never on a bench row; live, once per forced close of a position a mount holds, and once more for one
    /// that left its account flat.
    #[cold]
    #[inline(never)]
    fn liquidation_holders(
        &self,
        engine_index: usize,
        liquidation: &TradeClosedLiquidation,
    ) -> Vec<((MountId, Option<usize>), i32, f64)> {
        let mut holders: Vec<((MountId, Option<usize>), i32, f64)> = Vec::new();
        for i in 0..self.hot.mounts.len() {
            if self.hot.mounts[i].is_none()
                || self.route_of_key(EngineRoute::Mount(i), liquidation.key.venue)
                    != Some(engine_index)
            {
                continue;
            }
            let Some(ledger) = self.hot.mount_closed[i].as_deref() else { continue };
            if let Some((side, held)) = liquidation.held_in(ledger.lots()) {
                holders.push(((self.hot.mount_ids.slot(i), Some(i)), side, held));
            }
        }
        for (id, size) in self.share_waiting_on(engine_index, liquidation.key) {
            let side = if size > 0.0 { 1 } else { -1 };
            if liquidation.held.is_none_or(|h| h == side) {
                holders.push(((id, None), side, size.abs()));
            }
        }
        holders
    }

    /// **Book a LIQUIDATION into the mounts that hold it** (the module doc's "What is booked"): every live mount
    /// whose own route for `liquidation.key`'s venue is engine `engine_index` and whose ledger holds lots of its symbol (on the side
    /// closed, when the liquidation names one) is handed a closing fill of what it holds, up to what is left of
    /// `liquidation.qty` (all of it for `0.0`), oldest mount first, at the liquidation price and its part of the commission.
    /// The same part folds into the mount's ledger row (`MountAttribution`, its own row or its row of the key), so its
    /// share moves with its lots, by `row_value` and its part of `whole_commission`: the value and the WHOLE commission
    /// the ACCOUNT booked for the event (the fill lane's for a forced close's fill, [`Self::fill_row_terms`]; the
    /// account's own answer for the venue's liquidation). A holder's part of a commission (the closed trade's, in the
    /// settle money, and the row's) is `commission * quantity / whole`; when the holders close the
    /// whole, the LAST one takes what is left of it instead, so the parts add back to what the account booked. Then
    /// the row goes on its lot and into the ownership file as a fill's does ([`Self::row_after_fold`]). A WAITING
    /// mount's part books the same: into its closed trades waiting under its id (`CoreCold::pending_closed`, up to the
    /// lots they hold, as [`Self::book_pending_fill`] books its fill) and into its share ([`Self::share_waiting_fold`]).
    /// How often: never on a bench row; live, once per forced close of a position a mount holds (the venue's
    /// liquidation, a fill of the margin call's or of a Flatten's close).
    #[cold]
    #[inline(never)]
    fn book_liquidation_with(
        &mut self,
        engine_index: usize,
        liquidation: TradeClosedLiquidation,
        (row_value, whole_commission): (vike_model::ContractValue, f64),
    ) {
        let holders = self.liquidation_holders(engine_index, &liquidation);
        let (reached, whole) = shares(&liquidation, holders);
        let key = liquidation.key;
        // the closed trade's fee in the settle money, the row's commission in the account's
        let fees = commission_parts(liquidation.commission, &reached, whole);
        let commissions = commission_parts(whole_commission, &reached, whole);
        for (n, ((id, slot), side, qty)) in reached.into_iter().enumerate() {
            let (fill, commission) = (liquidation.fill(side, qty, fees[n]), commissions[n]);
            let value =
                self.engine(engine_index).account.contract_value_of_key(liquidation.key.symbol);
            let Some(i) = slot else {
                // a closing fill past the lots would open a reversed one: its closed trades book what they hold
                let market = (key.venue.word(), key.symbol.as_str());
                let bar = self.tail_bar(id, market, liquidation.timestamp);
                if let Some(p) = self.cold.pending_closed.get_mut(id)
                    && let Some((_, held)) =
                        liquidation.held_in(p.ledger.lots()).filter(|l| l.0 == side)
                {
                    let booked = liquidation.fill(side, qty.min(held), fees[n]);
                    p.ledger.apply(&booked, "", bar, value, 1.0);
                }
                let close = (fill.side, qty, fill.price);
                self.share_waiting_fold(id, (engine_index, key), close, (row_value, commission));
                continue;
            };
            let series = (self.mount_series_id(i), self.mount_bar_ms(i));
            self.book_closed_trade(i, &fill, None, value, series);
            // every holder's route is this engine, so the row has no account half: the own row or the key's
            let own = self.fill_row_is_own(i, key.venue, key.symbol);
            let attr = if own {
                &mut self.hot.mount_attribution[i]
            } else {
                self.hot.mount_attribution[i].leg_mut(key, None)
            };
            attr.fold_fill(fill.side, qty, fill.price, row_value, commission);
            if self.rare & RARE_ROW_AFTER_FOLD != 0 {
                self.row_after_fold(i, (own, None), key, engine_index, false);
            }
        }
    }

    /// A fill `af` of an order on engine `engine_index` that no mount minted: when it is a FORCED close
    /// (`CoreCold::liquidation_order_client_ids`: the account-wide margin call's, a Flatten's leg), the LIQUIDATION of what
    /// the mounts hold there ([`Self::book_liquidation_with`]), its value and commission as the account folded them, their
    /// rows by the fill lane's terms ([`Self::fill_row_terms`]). Its order client id is forgotten once the
    /// order ends, by its fill (`completed`) or by a later event of its pump (a volume cap's `Canceled`), then at the last
    /// fill of it in its round, `later` the round's fills after it, so every fill of the close is booked. A fill that
    /// left the account flat (`AppliedFill::position_after`, read at its fold) with a mount still holding lots of the
    /// position says so ([`Self::liquidation_say_lots_left`]). Whether `af` was a forced close's.
    /// How often: never on a bench row; live, once per fill of an order no mount minted while a forced close is
    /// remembered (`RARE_LIQUIDATION`).
    #[cold]
    #[inline(never)]
    pub(crate) fn book_margin_call_fill(
        &mut self,
        af: &vike_execution::execution_engine::AppliedFill,
        later: &[vike_execution::execution_engine::AppliedFill],
        engine_index: usize,
        completed: bool,
    ) -> bool {
        let f = &af.fill;
        // the close is remembered by its number, which the fill carries (an order the core never numbered is no close)
        let found = match af.order_core_id {
            // the close is forgotten at any end of it: its fill's (`completed`), else as its registry states it after the
            // whole pump, at its last fill of the round (none of `later` names it; a commission correction is no fill)
            Some(order)
                if completed
                    || (self
                        .engine(engine_index)
                        .registry
                        .status_by_core_id(order)
                        .or_else(|| {
                            self.engine(engine_index).registry.status_of(&f.order_client_id)
                        })
                        .is_some_and(|s| s.is_terminal())
                        && !later.iter().any(|g| {
                            !g.is_commission_only() && g.fill.order_client_id == f.order_client_id
                        })) =>
            {
                self.cold.liquidation_order_client_ids.with(&mut self.rare, |s| s.remove(order))
            }
            Some(order) => self.cold.liquidation_order_client_ids.contains(order),
            None => false,
        };
        if !found {
            return false;
        }
        let commission = match af.fx {
            Some(fx) => fx.charge,
            None => {
                let value = self.engine(engine_index).account.contract_value_of_key(f.symbol);
                vike_execution::Account::commission_in_settle(value, f)
            }
        };
        // a venue no engine keeps reaches no mount's route, so no ledger holds it
        let Some(venue) = self.kept_venue(f.venue) else { return true };
        let liquidation = TradeClosedLiquidation {
            key: vike_model::InstrumentKey { venue, symbol: f.symbol },
            held: Some(-f.side),
            qty: f.last_qty,
            price: f.last_price,
            commission,
            timestamp: f.timestamp,
        };
        let row_terms = self.fill_row_terms(af, engine_index);
        self.book_liquidation_with(engine_index, liquidation, row_terms);
        // the account's position as this fill's fold left it (the fill lane's own read, never a later one)
        if af.position_after == 0.0 {
            self.liquidation_say_lots_left(engine_index, &liquidation);
        }
        true
    }

    /// **Remember the order numbers of a FORCED close** (the module doc's "What is booked"): the account-wide margin
    /// call's closes (`cold/risk.rs`) and an account Flatten's legs (`cold/exit.rs`'s `lower_flatten`, every
    /// `MarketExit` leg too), orders no mount minted whose fills [`Self::book_margin_call_fill`] books as a liquidation of
    /// what the mounts hold, a waiting one's too. Nothing to remember on a core with neither a mount nor one waiting.
    /// How often: never on a bench row; live, once per forced close sent (a margin call, an operator's Flatten or panic
    /// button).
    #[cold]
    #[inline(never)]
    pub(crate) fn note_forced_closes(&mut self, numbers: Vec<OrderCoreId>) {
        // shortcut: a close that ends UNFILLED stays in the set (a few per margin call, until its number
        // is freed); drop it at its terminal event if a node ever shows it growing.
        if !self.hot.mounts.is_empty() || self.rare & RARE_PENDING_OWNERS != 0 {
            for order in numbers {
                self.cold.liquidation_order_client_ids.with(&mut self.rare, |s| s.insert(order));
            }
        }
    }

    /// The venue's own liquidation `p`, folded by engine `engine_index`, as the mounts' ledgers book it: its commission the
    /// one that engine's ACCOUNT books for it (`vike_execution::Account::commission_of_liquidation`: converted, or
    /// nothing, on an account that holds a foreign-quoted symbol), in the money the contract settles in, its venue kept
    /// by an engine (that engine's own, compared first). `None` for a venue no engine keeps, which reaches no mount's
    /// route. Read only for an event of a restart's tail that carries no answer of the account
    /// ([`Self::book_closed_tail`]): what this core's account reads of the frame now.
    ///
    /// How often: never on a bench row; once per venue liquidation of a restart's tail that carries no answer of the
    /// account, at assembly.
    #[cold]
    #[inline(never)]
    pub(crate) fn liquidation_of(
        &self,
        engine_index: usize,
        p: &vike_model::events::PositionLiquidated,
    ) -> Option<TradeClosedLiquidation> {
        use vike_model::events::PositionSide;
        let e = self.engine(engine_index);
        let venue = if p.venue == e.venue { Some(e.venue) } else { self.kept_venue(p.venue) }?;
        let held = match p.position_side {
            PositionSide::Long => Some(1),
            PositionSide::Short => Some(-1),
            PositionSide::Both => None,
        };
        let value = e.account.contract_value_of_key(p.symbol);
        Some(TradeClosedLiquidation {
            key: vike_model::InstrumentKey { venue, symbol: p.symbol },
            held,
            qty: p.qty.abs(),
            price: p.liquidation_price,
            commission: value
                .in_settle(e.account.commission_of_liquidation(p), p.liquidation_price),
            timestamp: p.timestamp,
        })
    }
}
