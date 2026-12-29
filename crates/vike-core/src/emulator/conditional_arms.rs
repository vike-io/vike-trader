//! `ConditionalArms`' methods: arming and disarming, the restore's marks and crossings, and each price lane's check.

use super::*;
use vike_marketdata::BarSides;
use vike_model::one_price_bar;

impl ConditionalArms {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.orders.is_empty()
    }

    pub fn len(&self) -> usize {
        self.orders.len()
    }

    /// Whether the arm `arm` is resting in the book (the disarm lowering's routing probe).
    pub fn contains(&self, arm: OrderIdKey) -> bool {
        self.orders.iter().any(|(k, ..)| *k == arm)
    }

    /// Any resting `Some(Mark)` arms? The runtime's mark-lane fast-path guard: one integer
    /// compare per conflated mark tick when nobody asked for Mark (the default), so the hot
    /// drain never walks a book (nor allocates a key) for nothing.
    pub fn has_mark_arms(&self) -> bool {
        self.mark_arms > 0
    }

    /// Walk every resting arm in INSERTION (= fire) order — the `Snapshot` capture surface
    /// (emulator PR-3): `write_snap` reads each arm's CURRENT terms (a trailing arm's ratcheted
    /// extreme included, its `trigger_by` too) into the journal's `Snapshot.conditionals`, so a
    /// restart can re-arm the book exactly as it rested. Read-only; snapshot cadence, never the
    /// per-tick fold.
    pub fn iter(&self) -> impl Iterator<Item = (OrderIdKey, &OrderEmulationArm)> {
        self.orders.iter().map(|(arm, a, _)| (*arm, a))
    }

    /// Insert one armed order under `arm`, REFUSING a duplicate key: `true` = armed, `false` =
    /// an arm with this key already rests and the book is UNCHANGED (the existing arm is never
    /// silently replaced — the arm id is the disarm key, so it must name exactly one arm). Live ids
    /// are minted by a monotone counter and cannot collide; this is the structural backstop.
    fn insert_unique(
        &mut self,
        arm: OrderIdKey,
        order: OrderResting,
        trigger_by: Option<TriggerBy>,
    ) -> bool {
        if self.contains(arm) {
            return false;
        }
        if trigger_by == Some(TriggerBy::Mark) {
            self.mark_arms += 1;
        }
        self.orders.push((arm, OrderEmulationArm { order, trigger_by }, false));
        true
    }

    /// Arm `armed` under `arm`: any of the six kinds, built by [`OrderEmulationArm::from_record`] or
    /// carried by a [`OrderEmulationFire`] that is put back. Returns `false` (book unchanged) on a
    /// duplicate key — see [`Self::insert_unique`] — and on terms the oracle could not judge.
    #[must_use]
    pub fn add(&mut self, arm: OrderIdKey, armed: OrderEmulationArm) -> bool {
        armed.is_holdable() && self.insert_unique(arm, armed.order, armed.trigger_by)
    }

    /// **A restored arm a tick lane judges comes back as a tick judged it** (path B of the double-judgement audit, the
    /// module doc's "A bar its ticks judged does not judge again" across a restart): `arm`, just restored, is marked.
    /// The restore calls it for the arms a tick lane judges: under the profile's knob or a core-held reduce-only stop
    /// (the arms [`Self::check_tick`] judges, `restore_conditional_books_into`) and a paper engine's
    /// ([`OrderEmulationBook::mark_restored_on_paper`]). The ticks judged it before the stop and the downtime is a gap,
    /// so the bar open across the restart does not judge it again; the next tick judges it where the price is. A
    /// bar-law arm stays unmarked, and that bar judges it whole, as the backtest does. Cold: once per restored arm, at a
    /// boot or a late join.
    #[cold]
    #[inline(never)]
    pub(crate) fn mark_restored(&mut self, arm: OrderIdKey) {
        if let Some((_, _, ticked)) = self.orders.iter_mut().rev().find(|(k, ..)| *k == arm) {
            *ticked = true;
        }
    }

    /// Arm a fixed stop: fires when the bar crosses `price` (gap-open adverse fill law) on the
    /// lane its `trigger_by` names (see [`OrderEmulationArm`]; `None` = Last, today's law).
    /// `arm` is the key of the runtime-minted name this arm carries into the journal. Returns `false`
    /// (book unchanged) on a duplicate key — see [`Self::insert_unique`].
    #[must_use]
    pub fn add_stop(
        &mut self,
        arm: OrderIdKey,
        side: i32,
        qty: f64,
        price: f64,
        trigger_by: Option<TriggerBy>,
    ) -> bool {
        let mut o = OrderResting::new(OrderKind::Stop, side, qty);
        o.price = Some(price);
        self.insert_unique(arm, o, trigger_by)
    }

    /// Arm a trailing stop with the extreme seeded from the current mark (the caller
    /// refuses mark <= 0, mirroring `live_portfolio_engine.py::submit_trailing`). Evaluates —
    /// AND ratchets — on the lane its `trigger_by` names. Returns `false` (book unchanged) on a
    /// duplicate id — see [`Self::insert_unique`].
    #[must_use]
    pub fn add_trailing(
        &mut self,
        arm: OrderIdKey,
        side: i32,
        qty: f64,
        trail: f64,
        extreme: f64,
        trigger_by: Option<TriggerBy>,
    ) -> bool {
        let mut o = OrderResting::new(OrderKind::Trailing, side, qty);
        o.trail = Some(trail);
        o.extreme = Some(extreme);
        self.insert_unique(arm, o, trigger_by)
    }

    /// Drop THE one arm `arm` names; `true` when it was present. The individual-cancel
    /// primitive behind [`vike_model::OrderIntent::DisarmConditional`] (`MassCancel` stays the
    /// coarse verb). Exactly-one is BY CONSTRUCTION (one arm per key); the removal shifts the
    /// survivors up (never a swap), so fire order across a disarm is unchanged. Unknown key =
    /// `false`, never a panic (stale-click tolerance).
    pub fn disarm(&mut self, arm: OrderIdKey) -> bool {
        let Some(at) = self.orders.iter().position(|(k, ..)| *k == arm) else {
            return false;
        };
        let (_, a, _) = self.orders.remove(at);
        if a.trigger_by == Some(TriggerBy::Mark) {
            self.mark_arms -= 1;
        }
        // a crossed arm cancelled before its first price takes its crossing with it, so a later arm under its id rests
        if !self.crossed.is_empty() {
            self.crossed.retain(|f| f.arm != arm);
        }
        true
    }

    /// Seat `fire`, the restore walk's crossing of the arm it keys (`fire.arm`, resting here), for the book's next
    /// Last-lane check to fire ([`Self::crossed`]); a tick checks only once the book's lane order admits its lane
    /// ([`Self::check_tick`]), which a restart's first price of any lane is.
    pub(crate) fn cross(&mut self, fire: OrderEmulationFire) {
        self.crossed.push(fire);
    }

    /// The restore walk's crossing of arm `arm` seated here ([`Self::cross`]) and not yet fired: what a restored
    /// core-held stop's hold keeps from the start (`CoreCold::stop_holds`, decision 0199's amendment of 2026-12-09).
    pub(crate) fn crossing(&self, arm: OrderIdKey) -> Option<&OrderEmulationFire> {
        self.crossed.iter().find(|f| f.arm == arm)
    }

    /// **A restored arm the restore walk found CROSSED fires at its book's first live price, wherever that price is**
    /// (R28–R30, the owner's ruling A of 2026-12-09, as R27(a) fires a stop crossed while the node was not watching):
    /// each leaves the book, as a check's fire takes an arm out, and goes out as the fire the walk found, ahead of the
    /// check's own. Out of line and in no generic body (a crossed-arm test written in the core's lanes moved every
    /// trading bar row +0.21 instr/bar, F0 2026-12-09). The fires are pushed onto `fired`, the check's list.
    #[cold]
    #[inline(never)]
    fn take_crossed(&mut self, fired: &mut Vec<OrderEmulationFire>) {
        for f in std::mem::take(&mut self.crossed) {
            if self.disarm(f.arm) {
                tracing::warn!(
                    target: "vike_core::core",
                    arm = ?f.arm,
                    trigger = f.trigger_price,
                    "RESTORED ARM FIRES at the first live price: the restore walk found the stored bars crossed it \
                     while the node was not watching"
                );
                fired.push(f);
            }
        }
    }

    /// Check the arms resting on `lane` against a bar: fired orders are REMOVED and returned;
    /// survivors keep their (possibly ratcheted) trailing extremes — the oracle's partition
    /// semantics (`conditionals.py::check`). Arms on the OTHER lane are untouched: not fired,
    /// not ratcheted — their price series simply did not tick. Walk + fire order is the book's
    /// insertion order (`Vec::retain_mut` preserves it).
    ///
    /// SIDE-AWARE (owner, 2026-11-15): a SELL arm meets `bid` and a BUY arm meets `ask`, the side it would
    /// exit or enter at; a bar (or one price) passes itself as both. A side with no bar (a dead side of a
    /// quote) leaves that side's arms resting, untouched.
    ///
    /// `bar_close`: a closed bar, which skips (and unmarks) an arm a tick judged since the last one; any other check
    /// is a tick's, and marks each arm it judges (the module doc's "A bar its ticks judged does not judge again").
    ///
    /// The fires are pushed onto `fired`, the caller's list, empty when it is handed in.
    fn check_lane(
        &mut self,
        bid: Option<&Bar>,
        ask: Option<&Bar>,
        lane: OrderEmulationPriceLane,
        bar_close: bool,
        judged: impl Fn(OrderIdKey) -> bool,
        fired: &mut Vec<OrderEmulationFire>,
    ) {
        if lane == OrderEmulationPriceLane::Last && !self.crossed.is_empty() {
            self.take_crossed(fired);
        }
        let mark_arms = &mut self.mark_arms;
        self.orders.retain_mut(|(arm, armed, ticked)| {
            if !armed.evaluates_on(lane) || !judged(*arm) {
                return true;
            }
            let Some(bar) = (if armed.order.side > 0 { ask } else { bid }) else {
                return true;
            };
            if !bar_close {
                *ticked = true;
            } else if std::mem::take(ticked) {
                return true;
            }
            if armed.fire(*arm, bar, fired).is_none() {
                return true;
            }
            if armed.trigger_by == Some(TriggerBy::Mark) {
                *mark_arms -= 1;
            }
            false
        });
    }

    /// Check every Last-lane conditional against a closed bar. Mark arms never fire here (see [`Self::check_mark`]).
    ///
    /// SIDE-AWARE when the bar carries its QUOTE SIDES (owner, 2026-11-15/16: a stop triggers on its side, never the
    /// mid): a SELL arm is judged on the bid's path (`sides.bid`: its low triggers a sell stop, its open is the gap
    /// fill) and a BUY arm on the ask's (`sides.ask`). A bar with no sides (a venue candle no quote came beside, a
    /// backtest bar) is judged on its own OHLC for both sides, today's law.
    ///
    /// An arm a tick judged since the last bar is not judged on this one (the module doc's "A bar its ticks judged
    /// does not judge again"), and the next bar judges it unless a tick judges it first.
    pub fn check_bar(&mut self, bar: &Bar, sides: Option<&BarSides>) -> Vec<OrderEmulationFire> {
        let mut fired = Vec::new();
        self.check_bar_into(bar, sides, &mut fired);
        fired
    }

    /// [`Self::check_bar`] onto `fired`, the caller's list (empty when handed in): the core's bar path hands in its
    /// own list, kept across bars (`OrderEmulationBook::fired`), so a bar that fires allocates no list of its own.
    ///
    /// How often: once per closed bar of a symbol whose book holds an armed conditional
    /// (`CoreThread::fire_armed_conditionals_on_bar`); never in a run that arms none.
    pub(crate) fn check_bar_into(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        fired: &mut Vec<OrderEmulationFire>,
    ) {
        let (bid, ask) = sides.map_or((bar, bar), |s| (&s.bid, &s.ask));
        self.check_lane(Some(bid), Some(ask), OrderEmulationPriceLane::Last, true, |_| true, fired);
    }

    /// Whether [`Self::check_bar`] of `bar` with no quote sides would fire nothing and leave the book as it is: no
    /// restored crossing waits, and every arm it judges is a fixed stop, not marked by a tick, whose trigger `bar` does
    /// not reach and whose adjustment level (if any) `bar` does not reach either. Both are the stop law's own tests
    /// (`vike_model::stop_trigger_reached`, `vike_model::stop_adjust_reached`), which `vike_model::order_fill_price`
    /// and `vike_model::apply_stop_adjust` judge with. Any other arm a bar judges (a trailing, a take-profit, a
    /// stop-limit) answers `false`: its walk is asked as before.
    ///
    /// How often: once per step of a one-series history run while some conditional is armed (`run_bar_owes`); never
    /// on a run that arms none.
    pub(crate) fn check_bar_quiet(&self, bar: &Bar) -> bool {
        self.crossed.is_empty()
            && self.orders.iter().all(|(_, armed, ticked)| {
                if !armed.evaluates_on(OrderEmulationPriceLane::Last) {
                    return true;
                }
                let o = &armed.order;
                let (OrderKind::Stop, Some(price), false) = (o.kind, o.price, *ticked) else {
                    return false;
                };
                !vike_model::stop_trigger_reached(o.side, bar.high, bar.low, price)
                    && !o.adjust.as_deref().is_some_and(|adj| {
                        vike_model::stop_adjust_reached(o.side, bar.high, bar.low, adj.at)
                    })
            })
    }

    /// [`Self::check_quote`] at ONE price for both sides: the tests' door.
    #[cfg(test)]
    pub fn check_price(&mut self, px: f64, ts: i64) -> Vec<OrderEmulationFire> {
        self.check_quote(px, px, ts)
    }

    /// Tick-price check (Rust-native upgrade): a degenerate OHLC bar per side runs the same oracle
    /// predicate, a SELL arm at `bid` and a BUY arm at `ask` (a trade print passes its price twice) — a
    /// Last-lane stop crossed by this tick fires now, not at bar close. A side that is not a finite
    /// positive price evaluates none of its arms.
    pub fn check_quote(&mut self, bid: f64, ask: f64, ts: i64) -> Vec<OrderEmulationFire> {
        self.check_sides(bid, ask, ts, OrderEmulationPriceLane::Last, |_| true)
    }

    /// [`Self::check_quote`] over the arms `judged` says yes to (by arm key) alone: the rest are untouched,
    /// as an arm of the other lane is. A paper engine's arms meet every quote this way while a demo or live
    /// engine's arms in the same book keep their bar-close law (`CoreThread::fire_paper_conditionals`).
    pub fn check_quote_of(
        &mut self,
        bid: f64,
        ask: f64,
        ts: i64,
        judged: impl Fn(OrderIdKey) -> bool,
    ) -> Vec<OrderEmulationFire> {
        self.check_sides(bid, ask, ts, OrderEmulationPriceLane::Last, judged)
    }

    /// The tick lane's check (`CoreThread::fire_conditionals_at_quote`): [`Self::check_quote_of`] over every arm
    /// when `all` (the profile's `conditionals_on_ticks`), else over the core-held reduce-only arms of `routes`
    /// alone, so a plain arm keeps its bar-close law whatever core-held arm rests on the node.
    ///
    /// First the book's tick lane order (the module doc's "One lane at a time"): a tick of `venue`'s `lane` that the
    /// order refuses at `clock` (the core's dispatch clock; the tick's own `ts` before the first dispatch) judges no
    /// arm and sets no mark.
    ///
    /// `#[inline(never)]`, and here rather than in that caller: the same filter written in its body moved every
    /// trading bar row (core, core-msg, folio-core) +0.21 instr/bar by how the crate compiled, none of it run (F0
    /// 2026-12-09, against 6a02e0ee5e); here those rows stay flat.
    #[inline(never)]
    pub(crate) fn check_tick(
        &mut self,
        bid: f64,
        ask: f64,
        ts: i64,
        venue: vike_model::Venue,
        lane: vike_model::StreamLabel,
        clock: Option<i64>,
        all: bool,
        routes: &vike_execution::OrderKeyMap<OrderEmulationArmRoute>,
    ) -> Vec<OrderEmulationFire> {
        if !self.tick_lanes.admits(LaneOrder::tick_rank(venue, lane), clock.unwrap_or(ts)) {
            return Vec::new();
        }
        self.check_quote_of(bid, ask, ts, |arm| {
            all || routes.get(arm).is_some_and(|r| r.reduce_only)
        })
    }

    /// MARK-lane twin of [`Self::check_quote`]: the same degenerate-bar oracle predicate, fed a
    /// mark tick (a venue's real mark passes its price twice; the price tap's top of book its two
    /// sides), evaluating ONLY the `Some(Mark)` arms (their trailing extremes ratchet here
    /// too). The runtime calls this off the conflated mark drain, guarded by
    /// [`Self::has_mark_arms`].
    pub fn check_mark(&mut self, bid: f64, ask: f64, ts: i64) -> Vec<OrderEmulationFire> {
        self.check_sides(bid, ask, ts, OrderEmulationPriceLane::Mark, |_| true)
    }

    /// The mark lane's check (`CoreThread::fire_conditionals_at_mark`): [`Self::check_mark`] once the book's mark lane
    /// order admits the source ranked `rank` ([`LaneOrder::VENUE_MARK`], [`LaneOrder::TAP_TOP`]) at `clock` (the core's
    /// dispatch clock; `ts` before the first dispatch). A refused source judges nothing.
    #[inline(never)]
    pub(crate) fn check_mark_lane(
        &mut self,
        bid: f64,
        ask: f64,
        ts: i64,
        rank: u8,
        clock: Option<i64>,
    ) -> Vec<OrderEmulationFire> {
        if !self.mark_lanes.admits(rank, clock.unwrap_or(ts)) {
            return Vec::new();
        }
        self.check_mark(bid, ask, ts)
    }

    /// One degenerate bar per live side, then [`Self::check_lane`].
    fn check_sides(
        &mut self,
        bid: f64,
        ask: f64,
        ts: i64,
        lane: OrderEmulationPriceLane,
        judged: impl Fn(OrderIdKey) -> bool,
    ) -> Vec<OrderEmulationFire> {
        let side = |px: f64| (px.is_finite() && px > 0.0).then(|| one_price_bar(ts, px));
        let (bid, ask) = (side(bid), side(ask));
        let mut fired = Vec::new();
        self.check_lane(bid.as_ref(), ask.as_ref(), lane, false, judged, &mut fired);
        fired
    }

    /// Drop every resting conditional (`cancel_all` clears the book — oracle semantics).
    pub fn clear(&mut self) {
        self.orders.clear();
        self.mark_arms = 0;
        self.crossed.clear();
    }
}
