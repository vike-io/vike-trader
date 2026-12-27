//! POSITION WITHOUT STOP: the reconcile pass's net under a restart that leaves the book resting.
//!
//! With `flags.cancel_orders_on_shutdown` off (the ruling of 2026-10-20: the shutdown sweep stays off), a restart
//! leaves every resting order at the venue and drops every core-held protection (an emulated stop, an unreleased
//! bracket exit). Nothing else in the tree says that a position is left with no stop, so each delivered pass asks it
//! of every non-flat position row it carries and says so when the answer turns to no, and again when it turns back
//! (`docs/ops/reconcile-on-restart.md`, "Restarting with the book left resting", is the operator's page).
//!
//! ## What counts as cover
//! A STOP on the opposite side of the position, summed in quantity (a smaller stop is PARTIAL cover
//! and the line names what is left). A take-profit is NOT cover: it closes a winner and leaves the
//! loss open. Four sources, each read through nothing but the two report types and the core's own
//! books, bucketed by (symbol, side) in ONE walk each:
//! - the pass's order report: a live row typed `Stop`, `StopLimit`, `Trailing` or `TrailingLimit`, or an
//!   `Unrecognized` word naming a stop or a trigger that is not a take-profit ([`is_stop_word`]);
//! - the engine registry: a live row of those four kinds the report did not name (counted once, by order client id
//!   or venue order id). The reduce-only flag is NOT tested: the report cannot carry it, and a venue
//!   whose capability row has no reduce-only could never satisfy it;
//! - an armed conditional (`Stop`, `Trailing`, `StopLimit` or `TrailingLimit`; an if-touched arm is a
//!   take-profit) of the same (venue, symbol) that fires onto THIS engine (a strategy's, or an
//!   operator's CORE-HELD reduce-only stop on a venue with no native one: the only stop such a venue
//!   can have, and no protection while the node is down);
//! - a held bracket exit (`Stop` or `StopLimit`) of the same (venue, symbol) that releases onto THIS
//!   engine, and only while the engine's OWN book holds a position that exit would close (a SELL
//!   against a long, a BUY against a short). A held exit is released by its entry's fill as the
//!   core folds it live; an entry that fills while the node is down reaches the book as a reconcile
//!   fill, which never releases it. So a held exit with a flat local book is the unreleased-bracket
//!   case (audit gap G1), the very one this line exists to catch, and it is not cover.
//!
//! The attributes wave's forms (decision 0267) are judged by their KIND alone, in all four sources: a
//! percent trail is a `Trailing` or `TrailingLimit` and an adjustable stop a `Stop` or `StopLimit`, so
//! both are cover (an adjustment only moves the stop); a `TrailingTakeProfit` is not (the if-touched
//! mirror of a trailing stop: it closes a winner and leaves the loss open), nor is its word in a report.
//!
//! The last two are core memory: they do not protect while the node is down and a restart drops them
//! unless the journal is on. They count as cover because the node is up when the question is asked.
//! ⚠ Under `quarantine` a registry row can be stale (a stop cancelled at the venue whose event was
//! missed) and keep the position "covered"; the held reconcile alert is the signal for that.
//!
//! ## It errs toward a false alarm, and every line says so
//! The order report of a venue may not list its resting stops (a venue's parser may type a resting
//! conditional order as a stop or a take-profit and its client claims to list trigger orders, decision
//! 0192, but this line does not read that claim and a stop on the position itself is no order), and the
//! report is all this reads.
//! So every line says, in plain words and for every venue alike, that the report may not list resting
//! stops and that the operator should check the venue before placing another one
//! ([`NoteCoreRecon::StopCoverMissing`]'s words). There is no per-venue table here; a claim from the venue's
//! `ReconcileClient` that its report lists them is the way to suppress it, later. (A venue whose
//! report reads its algo stops lists them typed as `Stop`, so a bare line of it is a real signal; it
//! does not yet claim the list is complete, so the line stays qualified for it too.)
//! ⚠ A position whose venue stop the report does not list (a profit-direction stop, a stop on the
//! position that is not an order, a stop beyond the first page read, an unread symbol) is named after
//! EVERY restart (the state is in memory), qualified and aggregated as above, and restated hourly while it
//! stays bare.
//!
//! ## What is named, and how often
//! - A position must be bare on TWO consecutive passes (`AccountNaked::pending` is the first) before
//!   it is named: a market maker (it places no stops) is flat-to-open and back inside one
//!   interval. ⚠ That is the first pass (at `config.reconcile_startup_delay_ms` after a restart) and the second,
//!   one reconcile interval later: a long time when `config.reconcile_interval_ms` is large, after every restart too.
//! - ONE line per account per pass for what entered, one for what left, naming the first
//!   [`NAMED_PER_LINE`] (three) symbols and counting the rest; each is a WARN and a recent-events line
//!   (the shipped units log at `warn`, so the clear is a WARN too).
//! - A position that stays bare is not repeated per pass; the account's set is restated once an hour, on the held
//!   announcer's summary clock (`vike_execution::recon::HELD_SUMMARY_INTERVAL_MS`), so a position bare for days is
//!   not one line that scrolled away. Not for a venue that cannot rest a stop (below): that one is
//!   said once per position.
//! - An EMPTY position report is what a client with no position concept sends, and what a venue sends
//!   for a closed position: one alone judges nothing and clears nothing, a second in a row
//!   (`crates/vike-execution/src/recon/naked_positions.rs`'s `EMPTY_PASSES_TO_CLEAR`) reads as flat.
//! - Never named: a flat or dust position (below the instrument's lot step, judged only on a grid that
//!   belongs to the symbol), and a stopped account's tombstone engine.
//!
//! ## A venue that cannot rest a stop
//! A venue whose caps carry no reduce-only flag or no trigger kind (`vike_venues::capabilities_for`) declares
//! no reduce-only stop for the position, so naming it on every pass would only be noise. It is
//! judged the same way and said once, in words that say so ("this venue's capability row declares no
//! reduce-only stop"). ⚠ The words claim no more than the row does: a venue that rests a stop per trade
//! (a HEDGING account's trade-bound stop, which its order report lists and the cover walk counts)
//! keeps `vike_model::Venue::clips_reduce_only` off because a netting account has no such backstop, so "cannot rest a
//! stop" would be untrue there; the line says the row declares none and tells the operator to look.
//!
//! ## A bracket whose stop dies after its entry filled
//! The same line, said at the moment it happens and not a reconcile interval or two later, for the one
//! case the pass cannot see in time ([`CoreThread::note_bracket_stop_died`], called by
//! `drive_contingency_on_terminal`): a released bracket stop that ends unfilled (the adapter refused
//! it for a fact of the account or the moment, the venue cancelled it, the gate denied it) while the
//! engine's own book holds the position it would close and no other stop covers that position. It is
//! an ALERT and nothing else: the position is never flattened or re-protected here (a flatten acts on
//! a position the user opened, and is the operator's word). A dying take-profit is not named, and the
//! knob `oco_cancel_sibling_on_dead_exit` (which cancels the surviving stop of a dead take-profit by
//! the operator's choice) is not second-guessed. The line's first test is
//! `crates/vike-core/src/runtime/tests/mount_account/account_field/stop_leg_rejected.rs`'s
//! `a_bracket_stop_that_dies_after_the_entry_filled_raises_position_without_stop`.
//!
//! ## Where it runs
//! [`CoreThread::note_positions_without_stop`] is called once, from `reconcile_reports`, after the
//! diff and the held-alert step (`hold_reconcile_alerts`): the reconcile pass cadence, never the per-message fold.
//! Nothing here is reached from `run_loop`, `dispatch`, ingest or publish, but for the one bracket-stop line above,
//! which rides the contingency drive: per ORDER that ended without a fill and only when the order is a
//! released exit of a bracket, so an event that is not a dead bracket exit pays nothing for it. The
//! edge state is `vike_execution::recon::NakedPositions`, held by `vike_execution::recon::ReconcileHeldAnnouncer`
//! (it has that owner's lifetime: reconcile boundary only, one row per account, emptied by an account stop,
//! `account_change.rs`'s `drop_held_reconcile_of`); the bracket-stop line has none (it is one line per death).

use std::collections::{HashMap, HashSet};

use vike_errors::{List, TrimmedFloat};
use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_marketdata::Symbol;
use vike_model::events::PositionSide;
use vike_model::{
    OrderKind, OrderStatusReport, OrderType, OrderVenueId, PositionStatusReport, Venue,
};

use vike_execution::recon::NakedPositionGap;

use super::*;

/// The relative part of the tolerance, per unit of the position: a large position's sums carry float
/// noise the absolute `LOCAL_VIEW_QUANTITY_TOLERANCE` (the value `Engine::local_view` hands `recon::diff`, which
/// every size comparison here adds) cannot absorb
/// (`runtime/tests/reconcile_stops.rs`'s `sizes_are_compared_with_the_local_views_tolerance_not_float_equality`).
const STOP_COVER_REL_TOLERANCE: f64 = 1e-9;

/// How many symbols one line names (three); the rest are counted.
const NAMED_PER_LINE: usize = 3;

/// The position as a line names it: its symbol, which way it is held, its size, and how much a stop covers.
///
/// How often: up to three times per POSITION WITHOUT STOP line `bare_note` builds.
fn gap_note(gap: &NakedPositionGap) -> NoteCoreReconGap {
    let (symbol, size) = (gap.key.0, TrimmedFloat(gap.size));
    let held = NoteCoreReconHeld::of_direction(gap.dir);
    if gap.covered > LOCAL_VIEW_QUANTITY_TOLERANCE {
        let (covered, left) = (TrimmedFloat(gap.covered), TrimmedFloat(gap.size - gap.covered));
        NoteCoreReconGap::Partly { symbol, held, size, covered, left }
    } else {
        NoteCoreReconGap::Bare { symbol, held, size }
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Judge every non-flat position row of one delivered pass and say the edges (module doc).
    ///
    /// `orders` and `positions` are the pass's own reports (after the restore hook's translation),
    /// `account_key` the route key the pass resolved.
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    pub(in crate::runtime) fn note_positions_without_stop(
        &mut self,
        index: usize,
        venue: Venue,
        account_key: AccountRef,
        orders: &[OrderStatusReport],
        positions: &[PositionStatusReport],
    ) {
        // A stopped account's tombstone takes no more passes; if one reaches it anyway it is not named.
        // And with nothing to judge and nothing said, this is one lookup on an empty map.
        let nothing_to_do =
            positions.is_empty() && !self.cold.reconcile_announce.naked.holds(account_key);
        if self.is_retired(index) || nothing_to_do {
            return;
        }
        let gaps = self.stop_gaps(index, venue, orders, positions);
        let now = self.hot.engine.now_ms;
        let engine_venue = self.engine(index).venue;
        let can_rest = engine_venue.clips_reduce_only()
            && !vike_venues::capabilities_for(engine_venue).trigger_types.is_empty();
        let seen = self.cold.reconcile_announce.naked.observe(
            account_key,
            now,
            &gaps,
            positions.is_empty(),
            can_rest,
        );
        if seen.entered.is_empty() && seen.restate.is_empty() && seen.left.is_empty() {
            return;
        }
        if let Some(note) = bare_note(false, account_key, venue, &seen.entered, can_rest) {
            self.warn_and_note(&note);
        }
        if let Some(note) = bare_note(true, account_key, venue, &seen.restate, can_rest) {
            self.warn_and_note(&note);
        }
        if !seen.left.is_empty() {
            let (account, count) = (account_key, seen.left.len());
            let named = || List::texts(seen.left.iter().take(NAMED_PER_LINE).map(|(s, _)| s));
            let note = match seen.left.as_slice() {
                [(symbol, _)] => {
                    NoteCoreRecon::StopCoverClearedOne { account, venue, symbol: *symbol }
                }
                _ if count <= NAMED_PER_LINE => {
                    NoteCoreRecon::StopCoverCleared { account, venue, count, symbols: named() }
                }
                _ => NoteCoreRecon::StopCoverClearedMore {
                    account,
                    venue,
                    count,
                    symbols: named(),
                    more: count - NAMED_PER_LINE,
                },
            };
            self.warn_and_note(&note);
        }
        self.hot.dirty = true;
    }

    /// **A bracket's stop ended unfilled after its entry filled** (module doc, "A bracket whose stop
    /// dies after its entry filled"): say `POSITION WITHOUT STOP` once, at once, when the engine's own
    /// book holds the position the stop would close and no other stop covers it. `exit` is the dead
    /// leg's number, `entry` its OTO parent's (`drive_contingency_on_terminal` has just taken `exit` out of the
    /// contingency book, and the engine has folded its terminal event): asked by their keys, rendered for the line.
    /// ALERT ONLY.
    ///
    /// What the dead leg was comes from the registry's terminal row; a leg the gate DENIED never had
    /// one, so the entry's terms stand in (the stop closes the other side of the same symbol). A leg
    /// the registry shows as anything but a stop (a take-profit) names nothing: the stop still rests.
    ///
    /// How often: once per released bracket exit that ended without a fill (`drive_contingency_on_terminal`), in a
    /// backtest and live; never for another order's end.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn note_bracket_stop_died(
        &mut self,
        exit: OrderCoreId,
        entry: OrderCoreId,
    ) {
        let (exit_key, entry_key) = (self.key_of_leg(exit), self.key_of_leg(entry));
        let index = self.engine_of_order_key(exit_key).unwrap_or(0);
        if self.is_retired(index) {
            return;
        }
        let engine = self.engine(index);
        let dead = engine.registry.get(&exit_key).map(|mo| &mo.request);
        if dead.is_some_and(|r| !is_stop_kind(&r.order_type)) {
            return;
        }
        let Some((symbol, side)) = dead.map(|r| (r.symbol, r.side)).or_else(|| {
            engine.registry.get(&entry_key).map(|mo| (mo.request.symbol, -mo.request.side))
        }) else {
            return;
        };
        // The leg's refusal is its row's `error`, which only a screen renders (SPEC_NO_TEXT §5; the core links no
        // catalog): the line names none.
        let (venue, account_key) = (engine.venue, engine.route_key);
        let size = self.local_closable_size(index, symbol, side);
        if size <= LOCAL_VIEW_QUANTITY_TOLERANCE || self.is_dust(index, symbol, size) {
            return;
        }
        let table = self.stop_cover_table(index, venue, &[]);
        let covered = slot(side).and_then(|s| table.get(&symbol).map(|c| c[s])).unwrap_or(0.0);
        if size - covered <= LOCAL_VIEW_QUANTITY_TOLERANCE + STOP_COVER_REL_TOLERANCE * size {
            return; // another stop covers it: the bracket lost a leg, not the position its stop
        }
        // the dead stop closes the other side: a sell stop guards a long
        let (held, size) = (NoteCoreReconHeld::of_direction(-side), TrimmedFloat(size));
        let gap = if covered > LOCAL_VIEW_QUANTITY_TOLERANCE {
            NoteCoreReconGap::BracketPartly { symbol, held, size, covered: TrimmedFloat(covered) }
        } else {
            NoteCoreReconGap::Bare { symbol, held, size }
        };
        let (exit, entry) = (self.name_of_key(exit_key), self.name_of_key(entry_key));
        let book = book_of(venue, account_key);
        let account = account_key;
        let note = NoteCoreRecon::StopCoverBracketStopDied {
            exit,
            entry,
            account,
            venue,
            gap,
            book,
            symbol,
        };
        self.warn_and_note(&note);
        self.hot.dirty = true;
    }

    /// How much of `symbol` the engine's OWN book holds that an order on `side` would close: a SELL
    /// closes a one-way or hedge-mode long, a BUY a short (the size twin of
    /// [`Self::local_position_closed_by`]).
    ///
    /// How often: once per dead bracket stop, from `note_bracket_stop_died`.
    fn local_closable_size(&self, index: usize, symbol: Symbol, side: i32) -> f64 {
        let e = self.engine(index);
        let size = |ps| e.position_size_of_key(symbol, ps);
        if side < 0 {
            size(PositionSide::Both).max(0.0) + size(PositionSide::Long).max(0.0)
        } else {
            (-size(PositionSide::Both)).max(0.0) + (-size(PositionSide::Short)).max(0.0)
        }
    }

    /// One WARN and one recent-events line (the shipped units log at `warn`).
    ///
    /// How often: once per POSITION WITHOUT STOP line said: an edge of a delivered reconcile pass, its hourly
    /// restatement, or a dead bracket stop.
    fn warn_and_note(&mut self, note: &NoteCoreRecon) {
        tracing::warn!(target: "vike_core::core", "{note}");
        self.say_recon(note);
    }

    /// The positions of this pass that no stop covers: non-flat, not dust, with `size - covered`
    /// beyond the tolerance.
    ///
    /// How often: once per delivered reconcile pass, from `note_positions_without_stop`.
    fn stop_gaps(
        &self,
        index: usize,
        venue: Venue,
        orders: &[OrderStatusReport],
        positions: &[PositionStatusReport],
    ) -> Vec<NakedPositionGap> {
        if positions.is_empty() {
            return Vec::new();
        }
        let table = self.stop_cover_table(index, venue, orders);
        let mut gaps = Vec::new();
        for p in positions {
            let size = p.qty.abs();
            if size.is_nan()
                || size <= LOCAL_VIEW_QUANTITY_TOLERANCE
                || self.is_dust(index, p.symbol, size)
            {
                continue;
            }
            // shortcut: a hedge-mode leg is judged against the opposite side alone, like a one-way
            // position; the order report names no position side to tell the legs' stops apart.
            let dir = match p.position_side {
                PositionSide::Long => 1,
                PositionSide::Short => -1,
                PositionSide::Both if p.qty > 0.0 => 1,
                PositionSide::Both => -1,
            };
            let covered =
                slot(-dir).and_then(|s| table.get(&p.symbol).map(|c| c[s])).unwrap_or(0.0);
            if size - covered > LOCAL_VIEW_QUANTITY_TOLERANCE + STOP_COVER_REL_TOLERANCE * size {
                gaps.push(NakedPositionGap {
                    key: (p.symbol, p.position_side),
                    dir,
                    size,
                    covered,
                });
            }
        }
        gaps
    }

    /// Whether `size` of `symbol` is below the instrument's lot step: nothing could be sent to
    /// close it, so nothing could stop it. Judged only on a grid that is the symbol's own (the
    /// engine's mounted symbol, or a row the engine holds for it), never on the mount's scalars
    /// lent to another symbol.
    ///
    /// How often: once per non-flat position row of a delivered reconcile pass, and once per dead bracket stop.
    fn is_dust(&self, index: usize, symbol: Symbol, size: f64) -> bool {
        let engine = self.engine(index);
        let limits = &engine.gate.limits;
        let lot = if symbol == engine.symbol {
            limits.lot_size
        } else {
            limits.grid_row(symbol).and_then(|g| g.lot_size)
        };
        lot.is_some_and(|lot| size + LOCAL_VIEW_QUANTITY_TOLERANCE < lot)
    }

    /// Whether the engine's OWN book (not the venue's report) holds a position in `symbol` that an
    /// order on `side` would close: a SELL closes a one-way or hedge-mode long, a BUY a short. A held
    /// bracket exit is cover only against such a position (module doc).
    ///
    /// How often: once per held bracket exit the cover walk reads (`stop_cover_table`).
    fn local_position_closed_by(&self, index: usize, symbol: Symbol, side: i32) -> bool {
        let e = self.engine(index);
        let size = |ps| e.position_size_of_key(symbol, ps);
        if side < 0 {
            size(PositionSide::Both) > LOCAL_VIEW_QUANTITY_TOLERANCE
                || size(PositionSide::Long) > LOCAL_VIEW_QUANTITY_TOLERANCE
        } else {
            size(PositionSide::Both) < -LOCAL_VIEW_QUANTITY_TOLERANCE
                || size(PositionSide::Short) < -LOCAL_VIEW_QUANTITY_TOLERANCE
        }
    }

    /// The quantity stopped per symbol, as `[buy stops, sell stops]`: the four sources of the module
    /// doc, each walked once.
    ///
    /// How often: once per delivered reconcile pass and once per dead bracket stop.
    fn stop_cover_table(
        &self,
        index: usize,
        venue: Venue,
        orders: &[OrderStatusReport],
    ) -> HashMap<Symbol, [f64; 2]> {
        // keyed by the symbol's handle, the venue compared as a value: no text is read
        let mut table: HashMap<Symbol, [f64; 2]> = HashMap::new();
        let mut add = |symbol: Symbol, side: i32, qty: f64| {
            if let Some(s) = slot(side)
                && qty > 0.0
            {
                table.entry(symbol).or_default()[s] += qty;
            }
        };
        let remaining = |qty: f64, filled: f64| (qty - filled).max(0.0);
        // What the report names, by order key (the registry position it finds) and by venue order id (any kind): a
        // registry row it names is the SAME order, counted once, by the report's word (fresher than the registry's).
        let registry = &self.engine(index).registry;
        let mut named_at: HashSet<usize> = HashSet::new();
        let mut reported: HashSet<&OrderVenueId> = HashSet::new();
        for o in orders {
            named_at.extend(o.order_client_id.and_then(|key| registry.get_index_of(&key)));
            if !o.venue_order_id.is_empty() {
                reported.insert(&o.venue_order_id);
            }
            let stop = is_stop_kind(&o.order_type)
                || matches!(&o.order_type, OrderType::Unrecognized(word) if is_stop_word(word));
            if stop && o.status.is_live() {
                add(o.symbol, o.side, remaining(o.qty, o.filled_qty));
            }
        }
        for at in 0..registry.span() {
            let Some((_, mo)) = registry.get_index(at) else { continue };
            let r = &mo.request;
            if is_stop_kind(&r.order_type)
                && mo.status.is_live()
                && !named_at.contains(&at)
                && !mo.venue_order_id.as_ref().is_some_and(|v| reported.contains(v))
            {
                add(r.symbol, r.side, remaining(r.qty, mo.filled_qty));
            }
        }
        for (_, r) in self.cold.held_orders.iter() {
            if r.venue == venue
                && is_stop_kind(&r.order_type)
                && self.held_release_engine(r.order_client_id, r.venue) == index
                && self.local_position_closed_by(index, r.symbol, r.side)
            {
                add(r.symbol, r.side, r.qty);
            }
        }
        for (key, book) in &self.cold.emulated.order_emulation_arms {
            if key.venue != venue {
                continue;
            }
            let symbol = key.symbol;
            for (id, arm) in book.iter() {
                let w = &arm.order;
                if matches!(
                    w.kind,
                    OrderKind::Stop
                        | OrderKind::Trailing
                        | OrderKind::StopLimit
                        | OrderKind::TrailingLimit
                ) && self.armed_engine(id, venue) == Some(index)
                {
                    add(symbol, w.side, w.size);
                }
            }
        }
        table
    }
}

/// The table slot of an order side: 0 for a buy, 1 for a sell, none for anything else.
///
/// How often: once per order row, registry row, arm or held exit the cover walk reads, and once per position it
/// judges.
fn slot(side: i32) -> Option<usize> {
    match side {
        1 => Some(0),
        -1 => Some(1),
        _ => None,
    }
}

/// A kind that stops a loss: `Stop`, `StopLimit`, `Trailing` or `TrailingLimit` (a percent trail and an
/// adjustment included). A `TakeProfit` is not one, nor a `TrailingTakeProfit`.
///
/// How often: once per order row, registry row, arm or held exit the cover walk reads, and once per dead bracket
/// leg.
fn is_stop_kind(kind: &OrderType) -> bool {
    matches!(
        kind,
        OrderType::Stop | OrderType::StopLimit | OrderType::Trailing | OrderType::TrailingLimit
    )
}

/// A word of an `Unrecognized` order type that names a stop, or a trigger that is not a take-profit.
/// A word that names both (cTrader's `stop_loss_take_profit`) is a stop. So a cTrader protection
/// order that holds a take-profit leg alone also reads as cover here, because the word does not say
/// which legs are set; it should become a leg-aware check once the parser exposes the legs.
///
/// shortcut: a substring test over the parsers' lower-cased words (`trailing_stop_market`,
/// `stop_loss`); upgrade when a parser maps its trigger kinds onto ours.
///
/// How often: once per `Unrecognized` order row of a delivered reconcile pass's order report.
fn is_stop_word(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    word.contains("stop") || (word.contains("trigger") && !word.contains("profit"))
}

/// The `vike-trader` book spelling of an account: `venue/LABEL` (the route key spells it `venue#LABEL`), and
/// `venue/DEFAULT` for the default account, because a bare venue is refused on a venue of several accounts.
///
/// How often: once per POSITION WITHOUT STOP line built.
fn book_of(venue: Venue, account_key: AccountRef) -> String {
    match label_on_venue(account_key, venue) {
        Some(label) => format!("{venue}/{label}"),
        None => venue.word().to_string(),
    }
}

/// The line for positions that have just turned out to have no (or too little) stop, or that still
/// have none (`still` tells which): one line for the whole account and pass, naming the first
/// [`NAMED_PER_LINE`] and counting the rest. `None` when `gaps` is empty.
///
/// How often: twice per delivered reconcile pass that found an edge (what entered, what is restated); never on a
/// pass with none.
fn bare_note(
    still: bool,
    account: AccountRef,
    venue: Venue,
    gaps: &[&NakedPositionGap],
    can_rest: bool,
) -> Option<NoteCoreRecon> {
    let bare = match gaps {
        [] => return None,
        [a] => NoteCoreReconBare::One { a: gap_note(a) },
        [a, b] => NoteCoreReconBare::Two { a: gap_note(a), b: gap_note(b) },
        [a, b, c] => NoteCoreReconBare::Three { a: gap_note(a), b: gap_note(b), c: gap_note(c) },
        [a, b, c, ..] => {
            let (count, more) = (gaps.len(), gaps.len() - NAMED_PER_LINE);
            NoteCoreReconBare::More { count, a: gap_note(a), b: gap_note(b), c: gap_note(c), more }
        }
    };
    let (book, symbol) = (book_of(venue, account), gaps[0].key.0);
    Some(match (still, can_rest) {
        (false, true) => NoteCoreRecon::StopCoverMissing { account, venue, bare, book, symbol },
        (false, false) => {
            NoteCoreRecon::StopCoverMissingNoRest { account, venue, bare, book, symbol }
        }
        (true, true) => NoteCoreRecon::StopCoverStill { account, venue, bare, book, symbol },
        (true, false) => NoteCoreRecon::StopCoverStillNoRest { account, venue, bare, book, symbol },
    })
}
