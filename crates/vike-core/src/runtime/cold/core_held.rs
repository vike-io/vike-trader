//! The hygiene of an operator's CORE-HELD reduce-only stop (decision 0199 and its amendments): what keeps a
//! stop that lives in the node's memory from outliving the position it protects, firing against a book it
//! has not been checked against, firing into a trade link that delivers nothing, or going quiet after a refused close.
//! Every path here is COLD: a held stop's fire (`submit_fired`, only when a hold exists or a trade link has dropped), a
//! reconcile pass, a trade link's up transition, the stuck-order clock's sweep (`TimerKind::StuckSweep`) and the
//! publish overlay. What the measured paths pay is listed below the jobs.
//!
//! - **HOLD a restored stop until its account's first reconcile pass** ([`OrderEmulationStopWait`]). The restored book is
//!   the last snapshot's, not the venue's, so a stop crossed in the gap of a restart is capped against a
//!   position the venue may have closed. The stop STAYS in its book (the `Snapshot` writes it, a cancel
//!   disarms it, the listing shows it `held`); when a crossing fires it, `submit_fired` asks
//!   [`CoreThread::hold_restored_stop`], which puts it back instead. The pass for the stop's engine
//!   releases it ([`CoreThread::release_stop_holds`], called from `reconcile_reports`). A stop the operator arms
//!   after the restart has no hold.
//!   ⚠ A hold that no pass releases LAPSES (`vike_venues::venue_restore::RESTORED_STOP_HOLD_MS` after the first sweep,
//!   or after the first held crossing on a core with no sweep): an account with no reconcile leg must not go without
//!   its stop. The clock is the core's event clock, `engine.now_ms`, read lazily (`assemble_core` reads the clock only
//!   in states a replay core never has, and a replay core's `JournalReplayQueueClock` hands out one stamp per read).
//!   ⚠ A held fire is put back with `OrderEmulationFire::armed` (the arm as it rested, kind and limit included): its
//!   `trigger_price` is the FILL price, a gap's, not the arm's.
//!   ⚠ **A crossing the hold held back fires the moment the hold ends** (decision 0199's amendment of 2026-12-09,
//!   ruling Б), at the pass or the lapse, at the price then, whether or not the price is still through
//!   ([`CoreThread::fire_held_crossings`] has the law). The hold keeps the FIRST crossing
//!   ([`OrderEmulationStopWait::crossed`]): the restore walk's when it found the arm crossed while the node was down
//!   (`ConditionalArms::crossing`, R28, [`restored_crossing`]), else the first a tick, a paper quote or a mark made.
//!   Held prices move the arm as any price does (a trailing extreme ratchets, an adjustment or an activation is
//!   reached), each judged against the terms the prices before it left, so the first crossing is the one the
//!   backtest's exit would be. A closed bar's crossing is not kept (`submit_bar_fired`: its prices may predate the
//!   hold), and a restart during the hold starts a new one.
//! - **HOLD a restored opening arm while its account owes its first reconcile pass** (decision 0246's amendment of
//!   2026-12-20, rulings В1 and В4): the same hold with no lapse ([`OrderEmulationStopWaitEnd::Pass`]), put
//!   on every restored arm of the engine that is not a reduce-only stop where the wait begins
//!   ([`CoreThread::hold_entry_arms`], from `note_trading_status_fact`; the history core never waits). Its crossing
//!   is held back and kept ([`CoreThread::hold_entry_back`]) unless the fire closes the position, and fired by the
//!   pass that ENDS the wait (a pass whose balance read failed does not; `reconcile_reports` calls
//!   `release_stop_holds` before and after `status_pass_landed`), judged by the gate on the book that pass adopted
//!   the venue's orders into. It never lapses (nothing leaves unjudged), stays listed `held` on its emulation row, and
//!   a cancel takes it out.
//! - **HOLD a stop that crosses while its trade link is down** (the owner's «yes» of 2026-12-27 to RISK-8's Q3): a
//!   close sent while its account's trade link is down (`execution_link_is_down`) never reaches the venue (the gatewayhub
//!   client ends it `OrderRejected` at once), so the fire would spend the stop, and then its re-arms, into the dead
//!   link. `submit_fired` asks [`CoreThread::hold_for_trade_link`] first (behind one `is_empty` test of
//!   `CoreCold::trade_link` per fire, none per tick): the stop is put back in its book with its own terms, its FIRST
//!   crossing kept on a hold that only the link's return ends ([`OrderEmulationStopWaitEnd::TradeLinkUp`]; no pass,
//!   no lapse), said once. `note_execution_link`'s up transition calls [`CoreThread::release_link_holds`], which fires
//!   it by ruling Б's law ([`CoreThread::fire_held_crossings`]: at the price then, whether or not the price is still
//!   through). A closed bar's crossing is kept too (it is a live price, not a restart gap's). A restored stop whose
//!   hold lapses or is released while its link is down is held this way at that fire. The listings do not show it
//!   `held` (their words name the first pass); the ring's note does. A restart during it starts a restored hold, which
//!   needs a new crossing (or the restore walk's), as any restart does.
//! - **CLEAR a stop whose position went away** ([`CoreThread::clear_stale_core_held_stops`]). A native
//!   reduce-only stop is cancelled by the venue when its position closes; this one rests. The sweep clears
//!   it when its engine's position in the symbol is flat or on the other side AND the node has seen a
//!   position on the stop's side before (`OrderEmulationArmRoute::covered`: a stop armed before its entry fills is left).
//! - **RE-ARM a stop whose close failed** ([`CoreThread::rearm_failed_core_held_stops`]). The stop is spent
//!   at its fire; the sweep reads how the close ended, and if the position is still open (refused, or filled
//!   only in part) arms the stop again through `arm_conditional_as` (hence its `pub(crate)`), at most
//!   [`MAX_STOP_REARMS`] times in a row (`OrderEmulationArmRoute::rearms`, not journaled), said by name, and only ONCE
//!   when the venue refuses the re-armed stop's close the same way as the one before it, both filling nothing (its
//!   `RefusalShape`, the error with its numbers taken out by [`refusal_shape`] and the cancel cause: a deterministic
//!   refusal is not asked again; a close that reduced the position is progress and re-arms). The shape reaches the
//!   sweep from the fold: `fold_venue_event` asks `fired_stop_end` while a fired stop is watched, and
//!   `note_fired_stop_end` files it on the record. Never behind a cancel of it: a mass-cancel or close-all in its
//!   scope (`clear_conditional_scope` calls `forget_fired_stops`; a mount's own `mass_cancel` forgets only the stops
//!   that mount armed) or a cancel naming it ([`CoreThread::withdraw_fired_stop`]) takes it out of the watch.
//! - **LIST** the armed stops ([`CoreThread::core_held_stop_views`]): overlaid on every snapshot in `publish` (like
//!   `reconcile_coin_deltas`, NOT in `snapshot::build`'s walk), it travels as `CoreSnapshotWire::core_held_stops`.
//!
//! A "stop" here is any core-held arm: a stop, a stop-limit, a take-profit, a trailing stop or a
//! trailing-limit. Every job reads the arm's own terms (`OrderEmulationFire::armed`), so each is held, cleared,
//! re-armed (a trailing one trails again from the mark) and listed as a stop is.
//!
//! None of it is journaled but what the existing records already carry: a re-arm is a `OrderEmulationArmed`
//! (the same record the operator's arm writes, `reduce_only` set) and a clear is a `OrderEmulationDisarmed`.
//!
//! ⚠ **The core-held stop's reduce-only questions are the two shared laws, never a spelling of its own.**
//! `vike_model::closed_or_turned` (is a position still open on the side the stop closes?) is asked
//! by the fire (`core_held_fire_quantity`), the CLEAR (`clear_stale_core_held_stops`), the RE-ARM
//! (`rearm_failed_core_held_stops`) and the arm's `covered` mark (`arm_reduce_only_stop`);
//! `vike_model::reduce_only_room` (how much is left past the closes in flight?) by the fire, the
//! RE-ARM and the entry HOLD (`hold_entry_back`). LIST asks neither. So dust at or under
//! `vike_model::POSITION_TOLERANCE` is none at every one of them.
//!
//! ⚠ **What the measured paths pay.** Nothing is added to the submit hop (`run_submit_hop`) or to `snapshot::build`'s
//! per-engine walk. `fold_venue_event` reads one bit per venue event (`RARE_FIRED_STOPS`, beside
//! `RARE_OPERATOR_STOPS`') and asks `fired_stop_end` only while a fired stop is watched; a cancel by id reads the
//! same bit (`withdraw_fired_stop`); `submit_fired` makes one emptiness test of the holds and one of
//! `CoreCold::trade_link` per fire (a map that stays empty on a node whose trade links never dropped); `publish` assigns
//! `core_held_stop_views()` (one `cond_engine.is_empty()` test per publish on a node with no conditional at all; a
//! walk of the armed books with a binary search per arm otherwise), read through the `snapshot-build-*` and
//! `publish-hop-*` labels.
//!
//! ⚠ The sweep is the `TimerKind::StuckSweep` arm of `timers.rs`, so a core without `submit_ack_timeout` clears and
//! re-arms nothing; its work runs under the panic policy (`drive_due_timers`' `run_guarded`: a panic enters the safe
//! state and the sweep keeps its cadence). A new `cond_engine` removal site needs nothing here: a stale hold or record
//! is dropped lazily by the sweep. A core-originated arm is accounted for by the refold's arm-counter patch like a
//! refused trailing arm.
//! ⚠ The hold's bookkeeping is plain functions, not `CoreThread<C>` methods: the comment above `keep_held` says why.
//!
//! Tests: `src/runtime/tests/core_held_stops.rs` and
//! `tests/journal/conditional_journal/disarm_and_restart.rs`'s `a_restored_core_held_stop_is_held_until_its_accounts_first_pass`.

use super::*;

use crate::emulator::OrderEmulationFire;
use vike_model::POSITION_TOLERANCE;
use vike_venues::venue_restore::RESTORED_STOP_HOLD_MS;

/// How many times in a row a stop is re-armed after its close failed before the node gives up and says the
/// position is unprotected: each round costs one sweep period, so a venue that keeps refusing the close is
/// asked three times, not for ever.
pub(crate) const MAX_STOP_REARMS: u8 = 3;

/// The most fired stops whose close the sweep is still judging; the oldest goes first.
const FIRED_STOPS_MAX: usize = 64;

/// How long (engine clock, ms) a fired stop's close is watched: past it the record is dropped unjudged (the
/// stuck-order ladder has long since decided the close).
const FIRED_STOP_WATCH_MS: i64 = 600_000;

/// A venue's refusal with its NUMBERS taken out (every run of digits, with the points and signs inside it, is `#`): two
/// refusals of the same close are the same answer although the venue quotes the market's moving prices in it (FXCM's
/// `ORA-20115: Stop/Limit price did not pass validation 1.10066(1.1004) vs 1.10004`).
/// How often: once per text param of an end's error while a fired core-held stop is watched; never on a node with none.
pub(crate) fn refusal_shape(why: &str) -> String {
    let mut out = String::with_capacity(why.len());
    let mut in_number = false;
    for c in why.chars() {
        if c.is_ascii_digit() || (in_number && c == '.') {
            if !in_number {
                out.push('#');
            }
            in_number = true;
        } else {
            in_number = false;
            out.push(c);
        }
    }
    out
}

/// How the venue ended a close, as ONE NUMBER, so the sweep compares two refusals of a close as numbers
/// ([`CoreCold::stop_refusals`]): its `error` (the id, each text it carries as its [`refusal_shape`], a carried error
/// the same way, its numbers left out) and its cancel cause. An event carries no words, so two ends with neither are
/// the same shape. Nothing is said from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RefusalShape(u64);

impl RefusalShape {
    /// The shape of a close's end (`cold/dispatch.rs`'s `fired_stop_end`): `cause` is `None` for a rejection.
    /// How often: once per unfilled end of an order (`OrderRejected`, `OrderCanceled`) while a fired core-held stop is
    /// watched; never on a node with none.
    pub(crate) fn of_end(
        error: Option<vike_errors::ErrorCode>,
        cause: Option<&vike_model::events::CancelCause>,
    ) -> RefusalShape {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        if let Some(error) = &error {
            hash_error_shape(error, &mut hasher, 1);
        }
        if let Some(cause) = cause {
            cause.code().hash(&mut hasher);
        }
        RefusalShape(hasher.finish())
    }
}

/// `error`'s part of a [`RefusalShape`]: its id, then each text param's [`refusal_shape`], each carried error's own
/// part (at most `vike_errors::MAX_ERROR_DEPTH` deep) and each list item's the same way; a number is the market's, not
/// the answer's, and is left out.
/// How often: once per error of such an end, and once per error it carries; never on a node with no fired core-held
/// stop.
fn hash_error_shape(
    error: &vike_errors::ErrorCode,
    hasher: &mut impl std::hash::Hasher,
    depth: usize,
) {
    use std::hash::Hash;
    error.id.hash(hasher);
    for param in error.params() {
        hash_param_shape(param, hasher, depth);
    }
}

/// One param's part of [`hash_error_shape`].
/// How often: once per param of such an error; never on a node with no fired core-held stop.
fn hash_param_shape(
    param: &vike_errors::ParamValue,
    hasher: &mut impl std::hash::Hasher,
    depth: usize,
) {
    use std::hash::Hash;
    match param {
        vike_errors::ParamValue::Text(text)
        | vike_errors::ParamValue::Symbol(text)
        | vike_errors::ParamValue::Account(text)
        | vike_errors::ParamValue::Mount(text)
        | vike_errors::ParamValue::Order(text) => {
            refusal_shape(&text.written()).hash(hasher);
        }
        // a venue's and an enum value's code: one word each, as its text was
        vike_errors::ParamValue::Venue(code) => code.hash(hasher),
        vike_errors::ParamValue::Enum(code) => code.hash(hasher),
        vike_errors::ParamValue::Error(inner) if depth < vike_errors::MAX_ERROR_DEPTH => {
            hash_error_shape(&inner.written(), hasher, depth + 1);
        }
        // a list holds no list (`vike_errors::ParamValue::list`), so this recursion is one level deep
        vike_errors::ParamValue::List(list) => {
            list.written().0.iter().for_each(|item| hash_param_shape(item, hasher, depth));
        }
        _ => {}
    }
}

// The hold's bookkeeping below is plain functions, not `CoreThread<C>` methods: a generic method is instantiated in every
// crate that names a core (the benches too) and moves what the compiler does with that crate's hot code (there it moved
// the F0 bench's `gate_judgement` by +4 instructions an order); these are built once, here.

/// The crossing a hold keeps: set its lapse clock to `until` and, when `keep`, keep `f` as its first crossing.
/// How often: once per crossing a hold puts back; only after a restart, while a restored arm is held.
#[cold]
#[inline(never)]
fn keep_held(
    holds: &mut vike_execution::OrderKeyMap<OrderEmulationStopWait>,
    f: &OrderEmulationFire,
    until: i64,
    keep: bool,
) {
    if let Some(h) = holds.get_mut(f.arm) {
        h.until = Some(until);
        if keep {
            h.crossed = Some(f.clone());
        }
    }
}

/// The holds of engine `engine`, taken out, each with the crossing it kept: a reconcile pass of it has landed. An entry
/// hold ([`OrderEmulationStopWaitEnd::Pass`]) goes only with `entries`: the pass ended the first-pass wait. A trade-link
/// hold stays: only its link's return ends it.
/// How often: once per reconcile pass of an engine while a hold exists; never on a node that restored no arm.
#[cold]
#[inline(never)]
fn release_holds_of(
    holds: &mut vike_execution::OrderKeyMap<OrderEmulationStopWait>,
    engine: usize,
    entries: bool,
) -> Vec<(OrderIdKey, Option<OrderEmulationFire>)> {
    let mut released = Vec::new();
    holds.retain(|arm, h| {
        let ends = match h.end {
            OrderEmulationStopWaitEnd::PassOrLapse => true,
            OrderEmulationStopWaitEnd::Pass => entries,
            OrderEmulationStopWaitEnd::TradeLinkUp => false,
        };
        let keep = h.engine != engine || !ends;
        if !keep {
            released.push((arm, h.crossed.take()));
        }
        keep
    });
    released
}

/// Start the lapse clock of every hold that has none, and take out the ones whose window ran out at `now`, each with
/// the crossing it kept. Only a restored stop's hold lapses ([`OrderEmulationStopWaitEnd::PassOrLapse`]).
/// How often: once per stuck-order sweep (15 s) while a hold exists; never on a node that holds none.
#[cold]
#[inline(never)]
fn lapse_holds(
    holds: &mut vike_execution::OrderKeyMap<OrderEmulationStopWait>,
    now: i64,
) -> Vec<(OrderIdKey, Option<OrderEmulationFire>)> {
    let mut lapsed = Vec::new();
    holds.retain(|arm, h| {
        if h.end != OrderEmulationStopWaitEnd::PassOrLapse {
            return true;
        }
        let until = *h.until.get_or_insert(now.saturating_add(RESTORED_STOP_HOLD_MS));
        let keep = now < until;
        if !keep {
            lapsed.push((arm, h.crossed.take()));
        }
        keep
    });
    lapsed
}

/// The trade-link holds ([`OrderEmulationStopWaitEnd::TradeLinkUp`]) of the engines `engines`, taken out, each with the
/// crossing it kept: their account's trade link is back up.
/// How often: once per trade-link up transition of an account while a hold exists; never on a node that holds none.
#[cold]
#[inline(never)]
fn release_link_holds_of(
    holds: &mut vike_execution::OrderKeyMap<OrderEmulationStopWait>,
    engines: &[usize],
) -> Vec<(OrderIdKey, Option<OrderEmulationFire>)> {
    let mut released = Vec::new();
    holds.retain(|arm, h| {
        let keep = h.end != OrderEmulationStopWaitEnd::TradeLinkUp || !engines.contains(&h.engine);
        if !keep {
            released.push((arm, h.crossed.take()));
        }
        keep
    });
    released
}

/// The restore walk's crossing of restored arm `arm` (R28: `ConditionalArms::crossing`), which its hold keeps from the
/// start: the walk's crossing came first (the downtime's), so the release fires it though no live price came, and
/// whatever path that price takes later (a closed bar's included) finds the crossing already kept.
/// How often: once per restored arm a hold is made for (the boot restore, the start of an entry hold); never on the
/// fold.
#[cold]
#[inline(never)]
pub(crate) fn restored_crossing(
    books: &crate::emulator::ConditionalBooks,
    arm: OrderIdKey,
) -> Option<OrderEmulationFire> {
    books.values().find_map(|b| b.crossing(arm)).cloned()
}

/// How many of the `released` holds' arms fire at the release: the ones with a crossing kept.
/// How often: once per release of holds (a reconcile pass, a lapse); never on a node that restored no arm.
fn crossed_count(released: &[(OrderIdKey, Option<OrderEmulationFire>)]) -> usize {
    released.iter().filter(|(_, kept)| kept.is_some()).count()
}

/// The next of the `released` holds' arms that fires, taken out of `released` and out of its book (with any crossing
/// the restore walk seated there, `ConditionalArms::disarm`), with its book's key and the FIRST crossing its hold kept.
/// An arm with none, or in no book (a cancel or a clear took it out), is skipped. `None` once `released` is empty.
/// How often: once per held arm that fires at its release, and once more to end the walk.
#[cold]
#[inline(never)]
fn next_held_crossing(
    books: &mut crate::emulator::ConditionalBooks,
    released: &mut Vec<(OrderIdKey, Option<OrderEmulationFire>)>,
) -> Option<(vike_model::InstrumentKey, OrderEmulationFire)> {
    while !released.is_empty() {
        let (arm, kept) = released.remove(0);
        let Some(f) = kept else {
            continue;
        };
        let Some((key, book)) = books.iter_mut().find(|(_, b)| b.contains(arm)) else {
            continue;
        };
        book.disarm(arm);
        return Some((*key, f));
    }
    None
}

/// The terms of one resting core-held stop, read out of its book.
struct StopTerms {
    key: vike_model::InstrumentKey,
    side: i32,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The fire of restored stop `f` crossed while its account's first pass has not landed: put it back in its
    /// book with its own terms and fire nothing. `true` = held back (the caller `continue`s); `false` = not
    /// a held stop, or its hold LAPSED (it is released and the caller fires it).
    ///
    /// `submit_fired`'s door: its fires are ONE price's (a tick, a paper quote, a mark) or a crossing found before (the
    /// restore walk's), so the FIRST one is kept on the hold ([`OrderEmulationStopWait::crossed`]) and fired the
    /// moment the hold ends ([`Self::fire_held_crossings`]). A closed bar's fires come through
    /// [`Self::submit_bar_fired`] instead.
    /// How often: once per conditional fire (a tick, a paper quote, a mark) while a hold exists; never on a node that
    /// restored no arm.
    #[cold]
    #[inline(never)]
    pub(crate) fn hold_restored_stop(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &OrderEmulationFire,
    ) -> bool {
        self.hold_back(key, f, false)
    }

    /// A closed bar's fires (`fire_armed_conditionals_on_bar`), out of the bar path's line: each one a hold holds back
    /// is put back and NOT kept for the hold's end, since the first bar to close after a restart opened before it and
    /// its OHLC cannot say whether the price that crossed printed while nothing watched; the rest go to `submit_fired`.
    /// How often: once per closed bar of a symbol whose book holds an armed conditional; never in a run that arms none.
    #[cold]
    #[inline(never)]
    pub(crate) fn submit_bar_fired(
        &mut self,
        key: vike_model::InstrumentKey,
        mut fired: Vec<OrderEmulationFire>,
        now: i64,
    ) {
        if !self.cold.stop_holds.is_empty() {
            fired.retain(|f| !self.hold_back(key, f, true));
        }
        self.submit_fired(key, fired, now);
    }

    /// [`Self::hold_restored_stop`]'s body; `bar_close` = a closed bar's fire, put back and never kept.
    ///
    /// Said ONCE per stop, at the crossing it keeps; every other crossing is put back silently. Bounded by the
    /// hold itself: it ends at the pass or at the lapse.
    /// How often: once per conditional fire while a hold exists; never on a node that restored no arm.
    fn hold_back(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &OrderEmulationFire,
        bar_close: bool,
    ) -> bool {
        let (venue, symbol) = (key.venue, key.symbol);
        let Some(hold) = self.cold.stop_holds.get(f.arm) else {
            return false;
        };
        let (engine, until, kept) = (hold.engine, hold.until, hold.crossed.is_some());
        let end = hold.end;
        match end {
            OrderEmulationStopWaitEnd::PassOrLapse => {}
            OrderEmulationStopWaitEnd::Pass => {
                return self.hold_entry_back(key, f, bar_close, engine, kept);
            }
            OrderEmulationStopWaitEnd::TradeLinkUp => return self.hold_link_back(key, f, engine),
        }
        let px = f.armed.trigger_level();
        let now = self.hot.engine.now_ms;
        let first = !bar_close && !kept;
        let until = until.unwrap_or_else(|| now.saturating_add(RESTORED_STOP_HOLD_MS));
        if now >= until {
            self.cold.stop_holds.remove(f.arm);
            let arm_id = self.name_of_key(f.arm);
            let note = NoteCoreHeldStop::HoldLapsed {
                arm: arm_id.clone(),
                secs: RESTORED_STOP_HOLD_MS / 1_000,
            };
            tracing::warn!(target: "vike_core::core", arm_id = %arm_id, "{note}");
            self.say_held_stop(&note);
            return false;
        }
        let back = self.cold.emulated.with(&mut self.rare, |e| {
            e.order_emulation_arms.entry(key).or_default().add(f.arm, f.armed.clone())
        });
        if !back {
            // The arm left this very book an instant ago, so a duplicate id cannot happen; if it ever
            // did, firing is the safe direction for a stop-loss.
            return false;
        }
        keep_held(&mut self.cold.stop_holds, f, until, first);
        if first {
            let account = self.account_key(engine);
            let arm_id = self.name_of_key(f.arm);
            let note = NoteCoreHeldStop::CrossedWhileHeld {
                arm: arm_id.clone(),
                venue,
                symbol,
                trigger: px,
                account,
                secs: RESTORED_STOP_HOLD_MS / 1_000,
            };
            let (venue, symbol) = (venue.word(), symbol.as_str());
            tracing::warn!(target: "vike_core::core", arm_id = %arm_id, venue, symbol, "{note}");
            self.say_held_stop(&note);
        }
        true
    }

    /// [`Self::hold_back`] of an ENTRY hold's crossing (the module doc's "HOLD a restored opening arm"): put back and
    /// kept, said once, while its account owes its first pass and the fire would open; a fire that closes the position
    /// (its quantity within what is left past the closes already in flight,
    /// [`vike_model::reduce_only_room`], so a dust remainder is no close) and one after the wait ended
    /// drop the hold and go as ever.
    /// How often: once per fire of a restored opening arm under an entry hold; only after a restart, until its
    /// account's first pass.
    #[cold]
    #[inline(never)]
    fn hold_entry_back(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &OrderEmulationFire,
        bar_close: bool,
        engine: usize,
        kept: bool,
    ) -> bool {
        let position = self.engine(engine).gate_position_size_of_key(key.symbol);
        let in_flight = self.core_held_closes_in_flight(engine, key.symbol.as_str(), f.side);
        // what is left past the closes in flight, dust none (`POSITION_TOLERANCE`): the fire's own law
        let closes = vike_model::reduce_only_room(f.side, position, in_flight)
            .is_some_and(|room| f.qty <= room);
        if closes || !self.first_pass_owed(engine) {
            self.cold.stop_holds.remove(f.arm);
            return false;
        }
        let back = self.cold.emulated.with(&mut self.rare, |e| {
            e.order_emulation_arms.entry(key).or_default().add(f.arm, f.armed.clone())
        });
        if !back {
            return false;
        }
        let first = !bar_close && !kept;
        if first {
            if let Some(h) = self.cold.stop_holds.get_mut(f.arm) {
                h.crossed = Some(f.clone());
            }
            let account = self.account_key(engine);
            let arm_id = self.name_of_key(f.arm);
            let note = NoteCoreHeldStop::EntryWaitsFirstPass {
                arm: arm_id.clone(),
                venue: key.venue,
                symbol: key.symbol,
                trigger: f.armed.trigger_level(),
                account,
            };
            let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
            tracing::warn!(target: "vike_core::core", arm_id = %arm_id, venue, symbol, "{note}");
            self.say_held_stop(&note);
        }
        true
    }

    /// [`Self::hold_back`] of a TRADE-LINK hold's later crossing (the module doc's "HOLD a stop that crosses while its
    /// trade link is down"): put back silently, the first crossing staying kept. The link's return releases every hold
    /// of its account at once, so a hold found with its link up is a state no path leaves; it is dropped and the stop
    /// fires, the safe direction for a stop-loss.
    /// How often: once per crossing of a stop a trade-link hold holds; only while an account's trade link is down
    /// under a crossed core-held stop.
    #[cold]
    #[inline(never)]
    fn hold_link_back(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &OrderEmulationFire,
        engine: usize,
    ) -> bool {
        if !self.execution_link_is_down(self.account_key(engine)) {
            self.cold.stop_holds.remove(f.arm);
            return false;
        }
        self.cold.emulated.with(&mut self.rare, |e| {
            e.order_emulation_arms.entry(key).or_default().add(f.arm, f.armed.clone())
        })
    }

    /// **Hold engine `engine`'s restored OPENING core arms while it owes its first reconcile pass** (the module doc's
    /// "HOLD a restored opening arm"): every arm routed to it that is not a core-held reduce-only stop (which has its
    /// own lapsing hold) gets an entry hold, the restore walk's crossing kept from the start. Called where the wait
    /// begins (`note_trading_status_fact`'s `FirstBalancePending`, at the assembly and a hot start).
    /// How often: once per engine where its first-pass wait begins (at assembly, an account's hot start); never on the
    /// fold.
    #[cold]
    #[inline(never)]
    pub(crate) fn hold_entry_arms(&mut self, engine: usize) {
        let mut arms: Vec<OrderIdKey> = Vec::new();
        for (key, book) in &self.cold.emulated.order_emulation_arms {
            for (arm, _) in book.iter() {
                // the engine its fire lands on (`submit_fired`): its side record's, else the payload route's (an
                // operator's arm on a single-account box journals no route key and comes back with no record)
                let fires_on = match self.cold.emulated.cond_engine.get(arm) {
                    Some(a) => (!a.reduce_only).then_some(a.engine),
                    None => self.route_of_venue(EngineRoute::Payload, key.venue),
                };
                if fires_on == Some(engine) && !self.cold.stop_holds.contains_key(arm) {
                    arms.push(arm);
                }
            }
        }
        for arm in arms {
            let crossed = restored_crossing(&self.cold.emulated.order_emulation_arms, arm);
            let end = OrderEmulationStopWaitEnd::Pass;
            let hold = OrderEmulationStopWait { engine, until: None, crossed, end };
            self.cold.stop_holds.insert(arm, hold);
        }
    }

    /// A reconcile pass of engine `engine` has landed: release every restored stop waiting for it (and, once the pass
    /// ended its first-pass wait, every entry hold), and fire each one a price crossed while it was held, or the
    /// restore walk found crossed ([`Self::fire_held_crossings`]). Called by `reconcile_reports` after the pass is
    /// folded, only when a hold exists, before the wait is lifted and after it.
    /// How often: once or twice per reconcile pass of an engine while a hold exists; never on a node that restored no
    /// arm.
    #[cold]
    #[inline(never)]
    pub(crate) fn release_stop_holds(&mut self, engine: usize) {
        let entries = !self.first_pass_owed(engine);
        let released = release_holds_of(&mut self.cold.stop_holds, engine, entries);
        if released.is_empty() {
            return;
        }
        let account = self.account_key(engine);
        let (count, crossed) = (released.len(), crossed_count(&released));
        let note = NoteCoreHeldStop::Released { count, account, crossed };
        tracing::info!(target: "vike_core::core", account = %account, "{note}");
        self.say_held_stop(&note);
        self.fire_held_crossings(released, self.core_clock());
    }

    /// **A crossing a hold kept fires the moment the hold ends** (decision 0199's amendment of 2026-12-09, the owner's
    /// ruling Б: "crossed while the node was not watching → fires as soon as it watches"). Each `released` hold's arm
    /// fires with the FIRST crossing its hold kept: the restore walk's when it found one (R28, kept from the restore,
    /// [`restored_crossing`]), else the first a held price made (its terms as they rested then, its limit, its price);
    /// an arm with none stays armed. Its arm
    /// leaves its book as a fire takes it out of the book's check, and the fire goes through `submit_fired`, the one
    /// door, so it is capped to the position as it stands now (the pass has just folded it) and sent at the market as
    /// it stands, or, with that position gone, sends NOTHING and the stop is disarmed, said by name. Nothing is judged
    /// here: no price at all, so none from before the hold. An arm a cancel or a clear took out meanwhile is in no
    /// book and fires nothing.
    /// How often: once per release of holds (a reconcile pass, a lapse); never on a node that restored no arm.
    #[cold]
    #[inline(never)]
    fn fire_held_crossings(
        &mut self,
        mut released: Vec<(OrderIdKey, Option<OrderEmulationFire>)>,
        now: i64,
    ) {
        // one at a time: a fire may take a later arm out of its book (a sibling's cancel), which then fires nothing
        while let Some((key, f)) = self.cold.emulated.with(&mut self.rare, |e| {
            next_held_crossing(&mut e.order_emulation_arms, &mut released)
        }) {
            self.submit_fired(key, vec![f], now);
        }
    }

    /// Record the close a core-held stop just sent (`closes`, the numbers of its orders, empty when it was refused before
    /// it was registered) so [`Self::rearm_failed_core_held_stops`] can read how it ended. `named` is the key of the
    /// operator's explicit id the stop was armed under, which a re-arm is tied to again.
    /// How often: once per fire of a core-held stop; never on a node that holds none.
    #[cold]
    #[inline(never)]
    pub(crate) fn track_fired_stop(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &OrderEmulationFire,
        closes: &[OrderCoreId],
        armed: Option<OrderEmulationArmRoute>,
        named: Option<OrderIdKey>,
    ) {
        let Some(armed_by) = armed else {
            return;
        };
        let fired = OrderEmulationStopClose {
            arm: f.arm,
            key,
            side: f.side,
            qty: f.qty,
            armed: f.armed.clone(),
            engine: armed_by.engine,
            mount: armed_by.mount,
            id: armed_by.id,
            closes: closes.to_vec(),
            rearms: armed_by.rearms,
            at_ms: self.hot.engine.now_ms,
            ended_with: None,
            named,
        };
        self.cold.fired_stops.with(&mut self.rare, |watched| {
            if watched.len() >= FIRED_STOPS_MAX {
                watched.pop_front();
            }
            watched.push_back(fired);
        });
    }

    /// **A core-held stop that crosses while its account's trade link is DOWN is HELD with its crossing** (the module
    /// doc's "HOLD a stop that crosses while its trade link is down"): `submit_fired`'s door, asked before the fire spends
    /// the arm. Its close would never reach the venue, so the stop is put back in its book with its own terms and a hold
    /// only that link's return ends ([`OrderEmulationStopWaitEnd::TradeLinkUp`], [`Self::release_link_holds`]), the
    /// crossing kept, said once. `true` = held back (the caller `continue`s); `false` = not a core-held stop, or its
    /// account's link is up.
    /// How often: once per conditional fire on a node that has seen a trade link go down (`submit_fired` tests
    /// `CoreCold::trade_link` first); never in a backtest (no trade link).
    #[cold]
    #[inline(never)]
    pub(crate) fn hold_for_trade_link(
        &mut self,
        key: vike_model::InstrumentKey,
        f: &OrderEmulationFire,
    ) -> bool {
        let Some(engine) =
            self.cold.emulated.cond_engine.get(f.arm).filter(|a| a.reduce_only).map(|a| a.engine)
        else {
            return false;
        };
        let account = self.account_key(engine);
        if !self.execution_link_is_down(account) {
            return false;
        }
        let back = self.cold.emulated.with(&mut self.rare, |e| {
            e.order_emulation_arms.entry(key).or_default().add(f.arm, f.armed.clone())
        });
        if !back {
            return false; // as `hold_back`: a duplicate cannot happen, and firing is the safe direction
        }
        let (crossed, end) = (Some(f.clone()), OrderEmulationStopWaitEnd::TradeLinkUp);
        let hold = OrderEmulationStopWait { engine, until: None, crossed, end };
        self.cold.stop_holds.insert(f.arm, hold);
        let arm_id = self.name_of_key(f.arm);
        let (venue, symbol, trigger) = (key.venue, key.symbol, f.armed.trigger_level());
        let note = NoteCoreHeldStop::CrossedWhileLinkDown {
            arm: arm_id.clone(),
            venue,
            symbol,
            trigger,
            account,
        };
        let (venue, symbol) = (venue.word(), symbol.as_str());
        tracing::warn!(target: "vike_core::core", arm_id = %arm_id, venue, symbol, "{note}");
        self.say_held_stop(&note);
        true
    }

    /// **The trade link of account `route_key` is back up**: every stop a trade-link hold of it held fires NOW, with the
    /// first crossing its hold kept, at the price then, whether or not the price is still through it (the owner's law Б,
    /// as after a restart: [`Self::fire_held_crossings`]). Called by `note_execution_link`'s up transition, only while a
    /// hold exists.
    /// How often: once per trade-link up transition of an account while a hold exists; never on a node that holds none.
    #[cold]
    #[inline(never)]
    pub(crate) fn release_link_holds(&mut self, route_key: AccountRef, now: i64) {
        let engines: Vec<usize> = (0..=self.hot.extra_engines.len())
            .filter(|&i| self.account_key(i) == route_key)
            .collect();
        let released = release_link_holds_of(&mut self.cold.stop_holds, &engines);
        if released.is_empty() {
            return;
        }
        let note = NoteCoreHeldStop::ReleasedLinkUp { count: released.len(), account: route_key };
        tracing::warn!(target: "vike_core::core", account = %route_key, "{note}");
        self.say_held_stop(&note);
        self.fire_held_crossings(released, now);
    }

    /// The venue ended order `close` (its number) unfilled, the way `ended` numbers (its `OrderRejected` or
    /// `OrderCanceled`, folded): when that order is a fired core-held stop's close, remember it for the sweep
    /// ([`Self::rearm_core_held_stop`]). Reached from `fold_venue_event` only while a fired stop is watched; the first
    /// end heard stands.
    /// How often: once per unfilled end of an order while a fired core-held stop is watched; never on a node with none.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_fired_stop_end(&mut self, close: OrderCoreId, ended: RefusalShape) {
        if let Some(fs) = self.cold.fired_stops.iter_mut().find(|fs| fs.closes.contains(&close))
            && fs.ended_with.is_none()
        {
            fs.ended_with = Some(ended);
        }
    }

    /// A mass-cancel or market-exit takes the fired stops of its scope out of the re-arm watch: its sender asked
    /// for the book to be emptied, and a stop re-armed behind that would undo it. Same scope rule as
    /// [`Self::clear_conditional_scope`], which calls this: `owner` (a mount's own `mass_cancel`) narrows it to the
    /// stops that mount armed, so an operator's and another mount's stay watched (decisions 0199 and 0237).
    /// How often: once per mass cancel or market exit while a fired core-held stop is watched; never on a node with
    /// none.
    #[cold]
    #[inline(never)]
    pub(crate) fn forget_fired_stops(
        &mut self,
        venue: Option<vike_model::Venue>,
        symbol: Option<vike_marketdata::Symbol>,
        engines: Option<&[usize]>,
        owner: Option<usize>,
    ) {
        self.cold.fired_stops.with(&mut self.rare, |watched| {
            watched.retain(|fs| {
                let in_scope = venue.is_none_or(|v| fs.key.venue == v)
                    && symbol.is_none_or(|s| fs.key.symbol == s)
                    && engines.is_none_or(|e| e.contains(&fs.engine))
                    && owner.is_none_or(|m| fs.mount == Some(m));
                !in_scope
            })
        });
    }

    /// **A cancel naming a core-held stop that FIRED and waits for its close's verdict** (by the operator's id it was
    /// armed under, or by its spent arm id; a MOUNT's stop also by its close's key, which its strategy's id names after
    /// the fire, decision 0313, and which its unmount cancels) takes the stop out of the re-arm watch, so no re-arm
    /// follows behind the cancel, and says so once (`true` when it did). An operator's close is the venue's order now and
    /// is not touched.
    /// Live state only: the watch is in no `Snapshot` and a replay core keeps none (it re-applies no re-arm either), and
    /// the caller's own cancel path runs unchanged, so the fenced state folds alike live and on replay.
    /// How often: once per cancel that names an order by its id (one bit of the rare word); its work only while a fired
    /// core-held stop is watched.
    #[inline]
    pub(crate) fn withdraw_fired_stop(&mut self, key: OrderIdKey) -> bool {
        self.rare & RARE_FIRED_STOPS != 0 && self.withdraw_watched_stop(key)
    }

    /// [`Self::withdraw_fired_stop`]'s work, out of line.
    /// How often: once per cancel by id while a fired core-held stop is watched; never on a node with none.
    #[cold]
    #[inline(never)]
    fn withdraw_watched_stop(&mut self, key: OrderIdKey) -> bool {
        let orders = &self.hot.orders;
        let named = |fs: &OrderEmulationStopClose| {
            fs.names(key)
                || (fs.mount.is_some() && fs.closes.iter().any(|&c| orders.key(c) == Some(key)))
        };
        let Some(at) = self.cold.fired_stops.iter().position(named) else {
            return false;
        };
        // `at` was found just above, so the ring holds it
        let Some(fs) = self.cold.fired_stops.with(&mut self.rare, |watched| watched.remove(at))
        else {
            return false;
        };
        let close = if fs.closes.is_empty() {
            NoteCoreHeldClose::RefusedBeforeRegistered
        } else {
            NoteCoreHeldClose::VenuesOrder { closes: self.closes_of(&fs.closes) }
        };
        let arm_id = self.name_of_key(fs.arm);
        let id = self.name_of_key(key); // the note names the cancelled id
        let note = NoteCoreHeldStop::Withdrawn {
            id: id.clone(),
            arm: arm_id.clone(),
            venue: fs.key.venue,
            symbol: fs.key.symbol,
            close,
        };
        tracing::warn!(target: "vike_core::core", arm_id = %arm_id, order_client_id = id.as_str(), "{note}");
        self.say_held_stop(&note);
        true
    }

    /// The order client ids of the orders numbered `orders`, listed for a note.
    /// How often: once per note that lists a fired core-held stop's closes; never on a node with none.
    fn closes_of(&self, orders: &[OrderCoreId]) -> vike_errors::List {
        vike_errors::List::texts(orders.iter().map(|&o| self.name_of_number(o)))
    }

    /// The sweep of the core-held stops, run by the stuck-order clock: start the lapse clock of the
    /// holds, clear the stops whose position went away and re-arm the ones whose close failed.
    /// How often: once per stuck-order sweep (15 s) of a live node; two emptiness tests on a node that holds no
    /// core-held stop.
    #[cold]
    #[inline(never)]
    pub(crate) fn sweep_core_held_stops(&mut self, now: i64) {
        if self.cold.emulated.cond_engine.is_empty() && self.cold.fired_stops.is_empty() {
            return;
        }
        self.age_stop_holds(now);
        self.clear_stale_core_held_stops(now);
        self.rearm_failed_core_held_stops(now);
    }

    /// Start the lapse clock of every hold that has none (at the first sweep after the restart, so the
    /// window is counted from boot and not from a crossing that may be hours away), forget a hold whose arm
    /// is gone, and release the ones whose window ran out, firing each one a price crossed while it was held, or the
    /// restore walk found crossed ([`Self::fire_held_crossings`]).
    /// How often: once per stuck-order sweep while a conditional is armed or a fired stop is watched; never on a node
    /// with neither.
    fn age_stop_holds(&mut self, now: i64) {
        if self.cold.stop_holds.is_empty() {
            return;
        }
        let (live, books) =
            (&self.cold.emulated.cond_engine, &self.cold.emulated.order_emulation_arms);
        // an entry hold's arm may have no side record (`hold_entry_arms`): it is gone when no book holds it
        self.cold.stop_holds.retain(|arm, h| {
            live.contains_key(arm)
                || (h.end == OrderEmulationStopWaitEnd::Pass
                    && books.values().any(|b| b.contains(arm)))
        });
        let lapsed = lapse_holds(&mut self.cold.stop_holds, now);
        if lapsed.is_empty() {
            return;
        }
        let note = NoteCoreHeldStop::HoldsLapsed {
            count: lapsed.len(),
            secs: RESTORED_STOP_HOLD_MS / 1_000,
            crossed: crossed_count(&lapsed),
        };
        tracing::warn!(target: "vike_core::core", "{note}");
        self.say_held_stop(&note);
        self.fire_held_crossings(lapsed, now);
    }

    /// The terms of resting arm `arm`: its book's key and its side. `None` when no book holds it.
    /// How often: once per armed core-held stop per stuck-order sweep (15 s); never on a node that holds none.
    fn stop_terms(&self, arm: OrderIdKey) -> Option<StopTerms> {
        self.cold.emulated.order_emulation_arms.iter().find_map(|(key, book)| {
            book.iter()
                .find(|(k, _)| *k == arm)
                .map(|(_, a)| StopTerms { key: *key, side: a.order.side })
        })
    }

    /// Clear every core-held stop that was covered by a position and whose position is now flat or on the
    /// other side (another order closed it: a take-profit, a strategy's exit, a liquidation, a flatten), by the
    /// R33b law the paper book shares ([`vike_model::closed_or_turned`]).
    /// Also marks a stop covered the first time a sweep finds its position.
    /// How often: once per stuck-order sweep while a conditional is armed or a fired stop is watched; never on a node
    /// with neither.
    fn clear_stale_core_held_stops(&mut self, now: i64) {
        let mut held: Vec<(OrderClientId, OrderIdKey, usize, bool)> = self
            .cold
            .emulated
            .cond_engine
            .iter()
            .filter(|(_, a)| a.reduce_only)
            .map(|(arm, a)| (self.name_of_key(arm), arm, a.engine, a.covered))
            .collect();
        // SORTED by arm id (its TEXT, as a person and the journal read it, never the process's key order): a sweep that
        // clears several stops journals their disarms in one order, a live core's and its replay's alike.
        held.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (id, arm, engine, covered) in held {
            // A stopped account's stops are the operator's to look at, not this sweep's to clear.
            if self.is_retired(engine) {
                continue;
            }
            let Some(terms) = self.stop_terms(arm) else {
                continue;
            };
            let position = self.engine(engine).gate_position_size_of_key(terms.key.symbol);
            let reduces = !vike_model::closed_or_turned(terms.side, position);
            if reduces {
                if !covered && let Some(a) = self.cold.emulated.route_mut(arm) {
                    a.covered = true;
                }
            } else if covered {
                self.clear_core_held_stop(&id, arm, &terms, position, now);
            }
        }
    }

    /// Disarm core-held stop `id` (its key `arm`) because its position is gone, and say so in ONE line.
    /// How often: once per core-held stop whose position went away; never on a node that holds none.
    fn clear_core_held_stop(
        &mut self,
        id: &OrderClientId,
        arm: OrderIdKey,
        terms: &StopTerms,
        position: f64,
        now: i64,
    ) {
        self.journal_conditional_disarmed(now, arm);
        if let Some(book) = self.cold.emulated.book_mut(terms.key) {
            book.disarm(arm);
        }
        self.cold.emulated.with(&mut self.rare, |e| e.forget_arm(arm));
        self.cold.stop_holds.remove(arm);
        self.refresh_tick_conditionals();
        let (venue, symbol) = (terms.key.venue, terms.key.symbol);
        let note = if position.abs() <= POSITION_TOLERANCE {
            NoteCoreHeldStop::ClearedFlat { id: id.clone(), venue, symbol }
        } else {
            NoteCoreHeldStop::ClearedOtherSide { id: id.clone(), venue, symbol, position }
        };
        tracing::warn!(target: "vike_core::core", arm_id = %id, venue = %terms.key.venue, symbol = %terms.key.symbol, "{note}");
        self.say_held_stop(&note);
        self.hot.dirty = true;
    }

    /// Judge the close of every fired core-held stop whose close has ended and arm the stop again when
    /// the position is still open (the close was refused, or filled only in part).
    /// How often: once per stuck-order sweep while a conditional is armed or a fired stop is watched; never on a node
    /// with neither.
    fn rearm_failed_core_held_stops(&mut self, now: i64) {
        if !self.cold.stop_refusals.is_empty() {
            // A re-armed stop that was disarmed, cleared or spent without a judged close leaves nothing to compare.
            let live = &self.cold.emulated.cond_engine;
            let watched = &self.cold.fired_stops;
            self.cold
                .stop_refusals
                .retain(|arm, _| live.contains_key(arm) || watched.iter().any(|fs| fs.arm == arm));
        }
        if self.cold.fired_stops.is_empty() {
            return;
        }
        let mut keep: Vec<OrderEmulationStopClose> = Vec::new();
        let watched = self.cold.fired_stops.with(&mut self.rare, std::mem::take);
        for fs in watched {
            if self.is_retired(fs.engine) || now.saturating_sub(fs.at_ms) > FIRED_STOP_WATCH_MS {
                continue;
            }
            let live = fs
                .closes
                .iter()
                .any(|&c| self.figures_of_number(c).is_some_and(|o| o.status.is_live()));
            if live {
                keep.push(fs);
                continue;
            }
            let position = self.engine(fs.engine).gate_position_size_of_key(fs.key.symbol);
            if vike_model::closed_or_turned(fs.side, position) {
                // Flat, or on the other side: the close took everything, or something else did.
                continue;
            }
            let in_flight =
                self.core_held_closes_in_flight(fs.engine, fs.key.symbol.as_str(), fs.side);
            let Some(room) = vike_model::reduce_only_room(fs.side, position, in_flight) else {
                // Other closes cover what is left; they may still fail, so keep watching.
                if in_flight > POSITION_TOLERANCE {
                    keep.push(fs);
                }
                continue;
            };
            self.rearm_core_held_stop(&fs, room, now);
        }
        // a `Vec` becomes the ring in place: no entry moves, nothing is allocated
        self.cold.fired_stops.with(&mut self.rare, |watched| *watched = keep.into());
    }

    /// Arm the stop of fired record `fs` again for `min(armed qty, room)` at its own trigger, or say that
    /// the node gave up.
    /// How often: once per fired core-held stop whose close ended with its position still open; never on a node that
    /// holds none.
    fn rearm_core_held_stop(&mut self, fs: &OrderEmulationStopClose, room: f64, now: i64) {
        let close = if fs.closes.is_empty() {
            NoteCoreHeldClose::RefusedBeforeRegistered
        } else {
            NoteCoreHeldClose::EndedOpen { closes: self.closes_of(&fs.closes) }
        };
        let open = NoteCoreHeldOpen::Open { room, venue: fs.key.venue, symbol: fs.key.symbol };
        let arm_id = self.name_of_key(fs.arm);
        let arm = arm_id.clone();
        // ⚠ A DETERMINISTIC refusal is not re-armed into a loop (the live FXCM demo of 2026-11-16: a stop-limit's close was
        // refused ORA-20115 four times, the stop re-armed three times against the same answer, then gave up). The venue
        // ending this close the same way as the close of the stop it was re-armed after, its numbers aside, is the
        // answer it will give again: say so and give up now.
        // ⚠ Only a close that filled NOTHING counts: one that reduced the position is progress, whatever its words (an
        // FXCM close over six trades that closes two per command, each ending "time bound ... trade # and # more"), and
        // re-arms under the cap. Its words are not remembered either, so the attempt after it is judged on its own.
        let filled_nothing = fs
            .closes
            .iter()
            .filter_map(|&c| self.figures_of_number(c))
            .all(|o| o.filled_qty.abs() <= POSITION_TOLERANCE);
        let shape = fs.ended_with.filter(|_| filled_nothing);
        let before = self.cold.stop_refusals.remove(fs.arm);
        if let (Some(shape), Some(before)) = (shape, before)
            && shape == before
        {
            // the refusal is the close's row (its `error`, which only a screen renders): the note names none
            let note = NoteCoreHeldStop::GaveUpSameRefusal { arm, close, open };
            tracing::warn!(target: "vike_core::core", arm_id = %arm_id, "{note}");
            self.say_held_stop(&note);
            return;
        }
        if fs.rearms >= MAX_STOP_REARMS {
            let note = NoteCoreHeldStop::GaveUpMaxRearms { arm, close, max: MAX_STOP_REARMS, open };
            tracing::warn!(target: "vike_core::core", arm_id = %arm_id, "{note}");
            self.say_held_stop(&note);
            return;
        }
        let qty = fs.qty.min(room);
        // The same terms on the same book (`OrderEmulationArm::rearmed`: an activated trailing arm trails from the mark
        // again).
        let intent = fs.armed.rearmed(qty).intent(fs.key.venue, fs.key.symbol);
        // The same logical stop under a new arm id (the note below names both): tied again to the operator's id it was
        // armed under, so `cancel <that id>` keeps reaching it (the fire forgot the old arm's tie).
        match self.arm_conditional_as(intent, true, fs.named, now, EngineRoute::Engine(fs.engine)) {
            Some((new_arm, new_id)) => {
                if let Some(a) = self.cold.emulated.route_mut(new_arm) {
                    a.rearms = fs.rearms + 1;
                    a.covered = true;
                    a.mount = fs.mount;
                    a.id = fs.id;
                }
                if let Some(shape) = shape {
                    self.cold.stop_refusals.insert(new_arm, shape);
                }
                let note = NoteCoreHeldStop::Rearmed {
                    arm,
                    new_arm: new_id.clone(),
                    close,
                    open,
                    qty,
                    trigger: fs.armed.trigger_level(),
                    n: fs.rearms + 1,
                    max: MAX_STOP_REARMS,
                };
                tracing::warn!(target: "vike_core::core", arm_id = %arm_id, new_arm_id = %new_id, "{note}");
                self.say_held_stop(&note);
            }
            None => {
                let note = NoteCoreHeldStop::RearmFailed { arm, close, open };
                tracing::warn!(target: "vike_core::core", arm_id = %arm_id, "{note}");
                self.say_held_stop(&note);
            }
        }
        self.hot.dirty = true;
    }

    /// Whether arm `id` is held for its account's first reconcile pass (a RESTORED hold): what a listing's `held` says,
    /// in words that name that pass. A trade-link hold is not.
    /// How often: once per arm row of a snapshot publish while a conditional is armed; never on a node with none.
    pub(crate) fn restored_hold(&self, id: OrderIdKey) -> bool {
        let link = OrderEmulationStopWaitEnd::TradeLinkUp;
        self.cold.stop_holds.get(id).is_some_and(|h| h.end != link)
    }

    /// The armed core-held stops, for the snapshot (`CoreSnapshot::core_held_stops`): one walk of the armed books with
    /// a binary search per arm, and `Copy`s of the core's typed ids and names per core-held stop (nothing rendered).
    /// How often: once per snapshot publish of a live run (no gate); an empty `Vec` and one emptiness test on a node
    /// with no conditional.
    pub(crate) fn core_held_stop_views(&self) -> Vec<vike_execution::OrderEmulationStopView> {
        if self.cold.emulated.cond_engine.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (key, book) in &self.cold.emulated.order_emulation_arms {
            for (id, arm) in book.iter() {
                let Some(a) = self.cold.emulated.cond_engine.get(id).filter(|a| a.reduce_only)
                else {
                    continue;
                };
                out.push(vike_execution::OrderEmulationStopView {
                    arm_id: id,
                    venue: key.venue,
                    symbol: key.symbol,
                    route_key: self.account_key(a.engine),
                    side: arm.order.side,
                    qty: arm.order.size,
                    trigger_price: arm.trigger_level(),
                    held: self.restored_hold(id),
                    rearms: a.rearms,
                    order_client_id: a.named,
                });
            }
        }
        out
    }
}
