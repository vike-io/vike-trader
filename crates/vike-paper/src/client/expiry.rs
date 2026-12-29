//! Time-in-force deadlines: the `OrderExpiry` state, kept once at an order's birth, and the `expire_due` sweep
//! (GTD/DAY only), which a bar or a print answers with ONE compare against the book's nearest deadline.

use vike_model::TimeInForce;
use vike_model::events::{Event, OrderExpired};
use vike_model::orders::client_id::OrderIdKey;

use super::ExecutionClientPaper;

/// Time-in-force expiry state for one resting order (kept OUT of `OrderResting` so the fill
/// primitives stay TIF-blind, exactly like [`Contingency`]): its DEADLINE, computed once where the book takes the
/// order ([`ExecutionClientPaper::keep_deadline`]) by the one law, `vike_model::time_in_force_deadline`, so nothing
/// re-derives it per bar.
///
/// Recorded ONLY for orders whose TIF is expiring — `Gtc` (the default everywhere) inserts
/// nothing, so the resting book, the fill pass and the r7 gate are byte-identical when the
/// feature is unused.
///
/// **Session concept:** this crate has no exchange-session calendar (no venue trading hours are
/// modeled anywhere in vike-backtest), so `Day` is scoped to the **UTC calendar day** — the day
/// the order was BORN on ([`day_anchor_of`]): the core stamps `OrderRequest::timestamp` with its
/// own clock when it takes the order (vike-core's `CoreThread::enter_operator_order` for an operator's
/// order, the drain for a strategy's: the coordinator's T2 rulings of 2026-12-21 and 2026-12-22),
/// so a sender's skewed stamp (the classic seconds-vs-ms mixup) never reaches here,
/// and an order placed Friday evening is expired by Monday's first bar rather than living all
/// Monday. An UNSTAMPED request (`0`, a caller handing the book a `..Default::default()` request
/// directly) anchors on the first bar it sees instead, so it is never born expired in 1970.
///
/// **Not handled here — `Ioc`/`Fok` are NOT enforced and rest exactly like `Gtc`.** They are
/// immediate-execution semantics, not a resting deadline: enforcing them means changing the FILL
/// pass (fill-or-cancel on the arrival bar), which is a separate change to a parity-gated path.
/// This type enforces **GTD/DAY resting deadlines only** — do not read it as full server-side TIF
/// emulation.
#[derive(Debug, Clone, Copy)]
pub(super) struct OrderExpiry {
    /// The instant the order expires (inclusive): `vike_model::time_in_force_deadline` of its lifetime, its
    /// `gtd_expiry` and its [`day_anchor_of`]. `None` only for an UNSTAMPED `day` order, until the first bar it sees
    /// anchors it (`expire_due`).
    pub(super) deadline: Option<i64>,
}

impl OrderExpiry {
    /// The deadline an order of lifetime `tif`, dated `gtd_expiry`, holds when born at `anchor` (`None`: unstamped);
    /// `None` when the law never expires it (a `gtd` with no date), which keeps no entry.
    fn of(tif: TimeInForce, gtd_expiry: Option<i64>, anchor: Option<i64>) -> Option<Self> {
        match (tif, anchor) {
            (TimeInForce::Day, None) => Some(Self { deadline: None }),
            (tif, anchor) => {
                vike_model::time_in_force_deadline(tif, gtd_expiry, anchor.unwrap_or_default())
                    .map(|at| Self { deadline: Some(at) })
            }
        }
    }

    /// Where it counts toward the book's nearest deadline: an unanchored one at once, so the next bar anchors it.
    fn nearest_part(&self) -> i64 {
        self.deadline.unwrap_or(i64::MIN)
    }
}

/// The instant a `Day` order's day is read from, taken where the book takes the order (`submit`, and
/// `rest_journaled` at a boot, so a restored order keeps the live one's day): its release instant (it
/// never expires before it is released), else its request's stamp, the core's clock at the order's
/// birth (a modify's replacement keeps its original's), unless that is `0`: an unstamped request,
/// which the first bar anchors (`expire_due`). Read only in the cold [`ExecutionClientPaper::keep_deadline`], so
/// `submit`'s line never reads the stamp (read there it cost every order, `Gtc` ones too, 2 instructions: F0
/// 2026-12-22, `core-msg`).
fn day_anchor_of(request: &vike_model::OrderRequest) -> Option<i64> {
    request.release.map(|r| r.at).or((request.timestamp != 0).then_some(request.timestamp))
}

/// The book's nearest deadline over `expiry` (`i64::MAX` when it holds none): what `expire_due`'s one compare reads.
fn nearest_of(expiry: &[(u64, OrderIdKey, OrderExpiry)]) -> i64 {
    expiry.iter().map(|(_, _, e)| e.nearest_part()).min().unwrap_or(i64::MAX)
}

impl ExecutionClientPaper {
    /// Keep the deadline of the order numbered `key` (`submit`'s, or a boot's `rest_journaled`), its day read from
    /// [`day_anchor_of`], else `fallback` (a restored unstamped order's registration), computed here once, and lower
    /// the book's nearest deadline to it; a quote asks the cold door from now on (`quote_cold`). An order the law
    /// never expires keeps nothing. Cold and out of line: `submit`'s line holds only this call, for an expiring
    /// lifetime only.
    #[cold]
    #[inline(never)]
    pub(super) fn keep_deadline(
        &mut self,
        key: u64,
        request: &vike_model::OrderRequest,
        fallback: Option<i64>,
    ) {
        let Some(expiry) = OrderExpiry::of(
            request.time_in_force,
            request.gtd_expiry,
            day_anchor_of(request).or(fallback),
        ) else {
            return;
        };
        self.quote_cold = true;
        self.expiry_next = self.expiry_next.min(expiry.nearest_part());
        // under its number (the newest, so the list stays ascending), with its id for the sweep
        self.expiry.edit(&mut self.busy).push((key, request.order_client_id, expiry));
    }

    /// Time-in-force sweep, run as simulated time advances (once per `on_bar`, BEFORE the fill
    /// pass) — the paper twin of a venue's server-side **GTD/DAY** deadline enforcement, which a
    /// backtest otherwise lacks entirely (a `Gtd` order would rest forever). `Ioc`/`Fok` are NOT
    /// enforced here; see [`OrderExpiry`].
    ///
    /// Every resting order whose [`OrderExpiry`] says it is expired as of `now_ms` is removed from the
    /// book and terminalized with **`Event::OrderExpired`** — the model's purpose-built expiry
    /// vocabulary, the same variant binance/bybit/aster emit, so a paper GTD elapse drives
    /// `OrderEventKind::Expired` and the OMS `OrderStatus::Expired` exactly as the live venue does
    /// (`Accepted -> Expired` is a legal FSM edge; `submit` publishes `OrderAccepted`). It fires
    /// exactly once — the map entry is dropped with the order, and a filled/canceled order has
    /// already left both, so no order can expire twice or expire after it terminated.
    ///
    /// **Resolution caveat (real bars):** `now_ms` is `Bar.ts`, which is the bar's OPEN time, while
    /// a closed bar covers `[ts, ts+interval)`. The deadline is therefore evaluated at bar OPENS
    /// only: an order expires on **the first bar whose OPEN ts is at or past its deadline**, so a
    /// deadline lying strictly INSIDE a bar interval lets the order survive — and fill off that
    /// bar's full range — for up to one interval past the deadline. That coarseness is inherent to
    /// bar-resolution simulation; it is pinned by `a_deadline_inside_a_bar_overshoots_to_the_next`.
    ///
    /// Within a bar the ordering is deliberate: an order the sweep has already retired **cannot
    /// fill on that bar**. Expiry is a state change at the bar's timestamp and the bar's fills are
    /// attributed to that same timestamp, so filling an already-dead order would be a look-back.
    /// Cancels never touch the fill path or `position`.
    ///
    /// **ONE compare a bar**: nothing is due before the book's nearest deadline (`expiry_next`, kept by every add and
    /// removal, [`Self::keep_deadline`] and [`forget_deadline`]), so a bar before it returns at once, however many
    /// timed orders rest; only a bar at or past it walks the deadlines, expires the due ones and keeps the next. An
    /// unstamped `day` order holds the nearest at `i64::MIN` until the first bar it sees anchors it here. No-op (early
    /// return, no allocation) whenever no expiring-TIF order is resting — which is every `Gtc`-only run.
    pub(super) fn expire_due(&mut self, now_ms: i64) {
        if now_ms < self.expiry_next {
            return;
        }
        // An UNSTAMPED `Day` order's session is the UTC day of the FIRST bar it sees: its deadline is kept here, once.
        // See [`day_anchor_of`]. The due ones are taken out below; the rest keep the nearest.
        let mut due: Vec<(u64, OrderIdKey)> = Vec::new();
        let mut next = i64::MAX;
        for (qid, order_client_id, e) in self.expiry.edit_held(&mut self.busy).into_iter().flatten()
        {
            let deadline = *e.deadline.get_or_insert_with(|| {
                vike_model::time_in_force_deadline(TimeInForce::Day, None, now_ms)
                    .unwrap_or(i64::MAX)
            });
            if now_ms >= deadline {
                due.push((*qid, *order_client_id));
            } else {
                next = next.min(deadline);
            }
        }
        self.expiry_next = next;
        for (qid, order_client_id) in due {
            if let Some(expiry) = self.expiry.edit_held(&mut self.busy) {
                forget_deadline(expiry, &mut self.expiry_next, qid);
            }
            // only a still-RESTING order expires; anything already gone emits nothing. A resting
            // COMBO expires as one order too (its whole leg set leaves the book together).
            // the order its deadline was kept under, by its key (`forget_deadline` above dropped the deadline)
            let rested = self.unrest_key(qid);
            let combos = self.combos.len();
            if let Some(held) = self.combos.edit_held(&mut self.busy) {
                held.retain(|(c, _)| *c != order_client_id);
            }
            if rested.is_none() && self.combos.len() == combos {
                continue;
            }
            self.contingency.remove(order_client_id);
            // named by the core's number of it when it rested under one
            let expired = Event::OrderExpired(OrderExpired { order_client_id, timestamp: now_ms });
            match rested.flatten() {
                Some(order) => self.emit_numbered(expired, Some(order)),
                None => self.emit(expired),
            }
            self.expire_children_of(order_client_id, now_ms);
        }
        self.refresh_held();
        self.drop_marks_if_idle(); // the expired order may have been the last resting combo
    }

    /// `fill` (one `emit_fill` of the order `qid`) with the order's deadline held out across it, then put back by its
    /// number: the fill drops the deadline of the order it fills, and these fills leave a rest resting, which keeps the
    /// deadline it was born with (a queue partial's, `client/book_fill.rs`'s `fill_partials`; a volume-capped
    /// market-to-limit's, `client/judge.rs`'s `fill_volume_capped`). The list and `expiry_next` end as they were; a rest
    /// that then leaves the book drops it as any order does (`unrest_key`, `retire_unfilled`). Both callers are cold.
    pub(super) fn fill_keeping_deadline(&mut self, qid: u64, fill: impl FnOnce(&mut Self)) {
        let at = self.expiry.binary_search_by_key(&qid, |e| e.0).ok();
        let kept = at.map(|at| self.expiry.edit(&mut self.busy).remove(at));
        fill(self);
        if let Some(kept) = kept {
            let expiry = self.expiry.edit(&mut self.busy);
            expiry.insert(expiry.partition_point(|e| e.0 < qid), kept);
        }
    }
}

/// Drop the deadline of the order numbered `qid` from `expiry` (`ExecutionClientPaper::expiry`, ascending by
/// number): found by the number, never by the id's text. Every order that leaves the book takes its deadline with
/// it here: its fill (`emit_fill`), its expiry (`expire_due`), a cancel or a link's cascade (`unrest`, which resolves
/// the order first) and an order a pass retires unfilled (`retire_unfilled`). The book's nearest deadline, `next`
/// (`ExecutionClientPaper::expiry_next`), moves to the one after it when it was the nearest. A free function so the
/// one resolving pass over the book's ids (`unrest`) can call it on the fields it borrows.
pub(super) fn forget_deadline(
    expiry: &mut Vec<(u64, OrderIdKey, OrderExpiry)>,
    next: &mut i64,
    qid: u64,
) {
    if let Ok(at) = expiry.binary_search_by_key(&qid, |(key, ..)| *key) {
        let (_, _, gone) = expiry.remove(at);
        if gone.nearest_part() == *next {
            *next = nearest_of(expiry);
        }
    }
}
