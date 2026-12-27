//! Multi-leg combos: the resting combo book, leg pricing off fresh marks and the all-or-none fill.

use vike_fills::broker_sim::{adverse_fill_amount, adverse_fill_price};
use vike_fills::market_impact::{ImpactCharge, ImpactLane};
use vike_marketdata::{Bar, BarSides, Symbol};
use vike_model::events::{Event, FillEvent, LiquiditySide, OrderFilled, OrderPartiallyFilled};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{Fill, OrderComboLeg, combo_legs_cross, combo_net_cross};

use super::ExecutionClientPaper;
use super::judge::takes_after_close;

/// One leg's `(ratio, price)` pair as fed to [`vike_model::combo_net_cross`] — named so the
/// per-leg vectors below never spell a bare nested tuple type (clippy `type_complexity`).
type OrderComboLegQuote = (i32, f64);

/// A combo leg's mark (`ExecutionClientPaper::leg_marks`): when its last bar was, and the touch each side met at
/// its close.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LegMark {
    /// The clock the freshness gate reads: the close the core said the bar's moment closes at
    /// (`RestingCombo::moment_close`), else the bar's own stamp.
    pub(super) timestamp: i64,
    /// The bar's own stamp, its window's start: a combo the core clocks is stamped at its legs' latest
    /// (`ExecutionClientPaper::fill_combos`).
    pub(super) window_start: i64,
    /// What a sell met: the bid that stood at the bar's close with quote sides, else the close.
    pub(super) bid: f64,
    /// What a buy met: the ask that stood at the bar's close with quote sides, else the close.
    pub(super) ask: f64,
}

impl LegMark {
    /// `bar` as a mark: with quote `sides`, the bid and the ask that stood at its close, never its mid or its print
    /// (decision 0285); without, its close for both.
    pub(super) fn of(bar: &Bar, sides: Option<&BarSides>) -> Self {
        let (bid, ask) = sides.map_or((bar.close, bar.close), |s| (s.bid.close, s.ask.close));
        LegMark { timestamp: bar.timestamp, window_start: bar.timestamp, bid, ask }
    }
}

/// The price a leg trades at off its mark: the ASK of a leg the combo buys, the BID of one it sells.
fn touch(mark: &LegMark, want_ask: bool) -> f64 {
    if want_ask { mark.ask } else { mark.bid }
}

/// One resting multi-leg combo order (combo PR-3). Kept in its OWN book, separate from the
/// single-symbol `pending` list, because a combo is not a `OrderResting`: it has no single symbol,
/// its `price` is a SIGNED NET per combo unit (negative for a credit structure), and it must fill
/// **all legs or none** — none of which the single-symbol fill primitives model.
///
/// One combo is ONE order downstream: one order client id, one event stream, exactly one terminal event —
/// the invariant `vike_model`'s combo vocabulary is built around (see [`vike_model::OrderCombo`]).
///
/// **Downstream requirement:** the fills this combo eventually emits carry each LEG's own symbol,
/// so the consuming `Engine` must accept every leg symbol (`extra_symbols`) or the bare
/// fills are dropped while the FSM wraps still land — order Filled, Account flat. See
/// `emit_combo_fills` and `tests/combo_engine_fold.rs`.
///
/// **Contingency links are NOT supported on a combo** — `submit` terminally rejects a combo
/// request carrying `parent_order_id` / `linked_order_ids` / `contingency_type`, because the
/// OTO-hold and expire-cascade machinery enforce against the single-symbol `pending` book only.
/// (The one enforced direction: a PLAIN order may OCO-link a resting combo — `apply_contingency`
/// sweeps the combo book for siblings — and a combo's FILL arms plain OTO children as any fill
/// does.)
#[derive(Debug, Clone)]
pub(super) struct RestingCombo {
    /// +1 buy the combo / -1 sell it. Legs flip with it; NEVER 0 (`OrderCombo::validate`).
    pub(super) side: i32,
    /// combo UNITS (a leg trades `|ratio| × qty` of its own instrument)
    pub(super) qty: f64,
    /// SIGNED net limit per combo unit. `None` = combo MARKET (fills as soon as every leg carries
    /// a FRESH mark — see `combo_mark_staleness_ms`), unless the legs carry their own limits.
    /// **Never clamped, never absolute-valued** — a credit combo's limit is negative.
    pub(super) net_limit: Option<f64>,
    /// 2..=N legs in venue-creation order — the fold order `combo_net` pins. A leg's own
    /// [`OrderComboLeg::limit`] rides here: a combo priced by its legs states one on every leg and no
    /// `net_limit` (`submit` refuses any other mix).
    pub(super) legs: Vec<OrderComboLeg>,
    /// The instant the core had said bars closed at when the combo was submitted (`ExecutionClient::bars_closed`),
    /// `i64::MIN` when it said none (every backtest): no bar that opened before it fills the combo.
    pub(super) placed_after: i64,
    /// The core's clock as the book took the combo (its request's stamp), `i64::MIN` for a restored one: a pass whose
    /// bar closed at or before it does not fill the combo (`takes_after_close`, the single orders' law).
    pub(super) taken: i64,
    /// The close the core said the bars it hands next close at (`ExecutionClient::moment_close`, told to every resting
    /// combo alike): the clock its legs are marked and their freshness judged by, so legs of two intervals meet on
    /// their bars of one moment; its fills are stamped at the latest open of the legs' bars (`LegMark::window_start`).
    /// `None` until the core says one (a direct driver never does): the pass bar's open is the clock and the stamp
    /// then, as before the seam.
    pub(super) moment_close: Option<i64>,
}

impl ExecutionClientPaper {
    /// Price every leg of `combo` off the recorded marks, or `None` if ANY leg is still unmarked
    /// **or marked staler than [`Self::combo_mark_staleness_ms`] as of `now_timestamp`** (the triggering
    /// pass's clock: the close the core said, else its bar's ts, `RestingCombo::moment_close`). A stale mark is
    /// treated exactly like no mark at all.
    ///
    /// This all-or-nothing return is the FIRST half of combo atomicity: a combo whose legs are not
    /// all priceable AT THE SAME MOMENT produces no quote at all, so it can neither half-fill on
    /// the legs that happen to have ticked nor trigger off a net whose leg prices never coexisted.
    ///
    /// Side selection mirrors [`vike_model::combo_net_from_legs`] exactly: the combo pays the ASK
    /// on a leg it buys and receives the BID on a leg it sells, i.e. `want_ask = side · ratio > 0`.
    /// A bar that came with no quote sides marks its close for both sides ([`LegMark::of`]).
    fn quote_legs(
        &self,
        combo: &RestingCombo,
        now_timestamp: i64,
    ) -> Option<Vec<OrderComboLegQuote>> {
        let mut quotes: Vec<OrderComboLegQuote> = Vec::with_capacity(combo.legs.len());
        for leg in &combo.legs {
            let mark = self.leg_marks.get(&leg.symbol)?;
            // The engine's staleness convention verbatim (strict `age > bound`; bound 0 = only a
            // mark stamped at this very pass's ts). The mark's ts IS its bar's clock (its moment's close
            // the core said, else its ts) — bar streams are the clock here, exactly as in the engine's
            // stale-price wait lane.
            if vike_fills::staleness::is_stale(
                Some(mark.timestamp),
                now_timestamp,
                self.combo_mark_staleness_ms,
            ) {
                return None;
            }
            let want_ask = leg.side(combo.side) > 0;
            quotes.push((leg.ratio, touch(mark, want_ask)));
        }
        Some(quotes)
    }

    /// Combo-book hygiene: `leg_marks` exists ONLY to price a resting combo's legs, so the moment
    /// the last combo leaves the book (filled / canceled / expired / OCO-canceled) every recorded
    /// mark is dropped. This keeps the field's contract literal — marks live only while a combo is
    /// resting — and makes mark RESURRECTION structurally impossible: a combo submitted later can
    /// never price off a mark recorded during an earlier combo's life, no matter how permissive
    /// `combo_mark_staleness_ms` is. (The freshness bound alone already refuses old marks; this is
    /// the belt to that suspenders, and it also frees the map on every combo-free run.)
    ///
    /// Never called from inside `emit_combo_fills`: `fill_combos` drains `self.combos` via
    /// `mem::take` while iterating, so the book is transiently empty there and clearing marks
    /// mid-pass would starve the other combos in the same pass.
    pub(super) fn drop_marks_if_idle(&mut self) {
        if self.combos.is_empty() && !self.leg_marks.is_empty() {
            self.leg_marks.edit(&mut self.busy).clear();
        }
    }

    /// The combo twin of the single-symbol fill pass: for each resting combo, price its legs, test
    /// the COMBO's net against its net limit, and fill **every leg or none**.
    ///
    /// The trigger is the aggregate net only ([`vike_model::combo_net_cross`], which owns both the
    /// `Σ(ratio · px)` sign law and the buy-`net ≤ limit` / sell-`net ≥ limit` crossing law). The
    /// net is SIGNED and is never compared as a magnitude: a credit spread's net and limit are both
    /// negative and cross exactly like a debit's, which is why nothing here takes an `abs()`.
    ///
    /// A combo MARKET (`net_limit == None`) has no trigger — it fills as soon as every leg carries
    /// a FRESH mark (see `quote_legs`; freshness is the same gate the limit trigger runs behind).
    ///
    /// A combo PRICED BY ITS LEGS ([`OrderComboLeg::limit`]) runs behind the same freshness gate and
    /// then [`vike_model::combo_legs_cross`], the per-leg law the simulator shares, on the same
    /// marks `quote_legs` read: every leg must cross its own limit on this pass or none fills, and
    /// each fills at the price that crossed it.
    ///
    /// Each leg then fills at its OWN price; the net is only the trigger, never a fill price. This
    /// is deliberate: downstream accounting must see real per-instrument fills, not one synthetic
    /// blended fill on a symbol that does not exist.
    ///
    /// **The net limit binds PRE-slippage.** The trigger compares the RAW leg quotes; per-leg
    /// adverse slippage is applied afterwards in `emit_combo_fills`, so with `slippage > 0` the
    /// EXECUTED net lands through the limit by slippage × gross(Σ|ratio·px|). This is not an
    /// oversight — it is the same law as this book's single-symbol path (`FillModelBar` triggers
    /// off raw bar prices; `emit_fill` then applies `adverse_fill_price`) and as LEAN's
    /// `ComboLimitFill`, which also crosses on raw quotes. Folding slippage into the trigger here
    /// would make a combo limit STRICTER than a plain limit under the identical cost model.
    /// Pinned by `slippage_is_adverse_per_leg_side`.
    ///
    /// Out of line and cold: `on_bar_sides` calls it only while a combo or a leg mark rests, and inlined there its
    /// body cost every bar of a plain book registers (F0 measured +4 instructions a bar).
    #[cold]
    #[inline(never)]
    pub(super) fn fill_combos(&mut self, ts: i64) {
        if self.combos.is_empty() {
            // the book may have emptied since the last pass (cancel / OCO) — drop dead marks
            self.drop_marks_if_idle();
            return;
        }
        // a combo the core took after this pass's bar closed takes no part in it, by the single orders' law; the close
        // is the one the core said (`RestingCombo::moment_close`, told to every combo alike), so with none said no
        // combo is held by its take
        let combos = &self.combos;
        let held_from = combos
            .iter()
            .find_map(|(_, c)| c.moment_close)
            .filter(|&close| {
                let takes = combos.iter().map(|(_, c)| c.taken);
                takes_after_close(&mut self.clock_agrees, ts, close, takes)
            })
            .unwrap_or(i64::MAX);
        let mut still: Vec<(OrderIdKey, RestingCombo)> = Vec::new();
        for (order_client_id, combo) in std::mem::take(self.combos.edit(&mut self.busy)) {
            // submitted after the core said bars closed then (`bars_closed`): no bar that opened before fills it
            if ts < combo.placed_after || combo.taken >= held_from {
                still.push((order_client_id, combo));
                continue;
            }
            // the moment's close the core said, else the pass bar's open (`RestingCombo::moment_close`)
            let clock = combo.moment_close.unwrap_or(ts);
            let Some(mut quotes) = self.quote_legs(&combo, clock) else {
                still.push((order_client_id, combo)); // a leg is unmarked or stale — cannot fill any leg
                continue;
            };
            // Leg limits = the per-leg law, each leg at the price that crossed it. Else a `None` net
            // limit = combo market: no crossing test at all; `Some` = LEAN's `ComboLimitFill`
            // aggregate crossing law, sign-preserving.
            if combo.legs.iter().any(|l| l.limit.is_some()) {
                // every leg is marked and fresh here (`quote_legs`); a NaN crosses nothing
                let px = |symbol: Symbol, want_ask: bool| {
                    self.leg_marks.get(&symbol).map_or(f64::NAN, |mark| touch(mark, want_ask))
                };
                let Some(prices) = combo_legs_cross(combo.side, &combo.legs, px) else {
                    still.push((order_client_id, combo)); // a leg has not crossed its limit — none fills
                    continue;
                };
                for (quote, p) in quotes.iter_mut().zip(prices) {
                    quote.1 = p;
                }
            } else if let Some(limit) = combo.net_limit
                && combo_net_cross(combo.side, limit, &quotes).is_none()
            {
                still.push((order_client_id, combo)); // net has not crossed — the whole combo rests on
                continue;
            }
            // a clocked combo at its legs' latest bar open, so two intervals stamp alike whichever leg came last
            // (equal opens on one interval: `ts` itself); an unclocked one at the pass bar's, as always
            let stamp = if combo.moment_close.is_some() {
                let marks = combo.legs.iter().filter_map(|l| self.leg_marks.get(&l.symbol));
                marks.map(|m| m.window_start).max().unwrap_or(ts)
            } else {
                ts
            };
            self.emit_combo_fills(order_client_id, &combo, &quotes, stamp);
        }
        *self.combos.edit(&mut self.busy) = still;
        self.drop_marks_if_idle();
    }

    /// Emit the per-leg fills of ONE crossed combo — the SECOND half of atomicity: this runs only
    /// after `fill_combos` has proved every leg priceable and the net (or every leg) crossed, and it
    /// emits all `n` legs unconditionally, so there is no path on which a subset of legs fills.
    ///
    /// Event shape follows `emit_fill`'s dual-publish rule per leg (bare `Fill` first, then the FSM
    /// wrap) and keeps the ONE-order invariant: legs `0..n-1` wrap as `OrderPartiallyFilled` and
    /// the LAST leg as `OrderFilled`, so the combo's single order client id reaches exactly one terminal
    /// event, exactly as a single-symbol order does.
    ///
    /// **The consuming engine must admit every LEG symbol** — via `Engine::extra_symbols`
    /// (the mount-side lowering wires this at combo registration; it also carries leg
    /// Funding/PositionLiquidated events, which fill-routing cannot), AND, since combo gate 4,
    /// the engine's own `owns_fill_symbol` order-client-id-ownership route folds a bare leg fill whose
    /// `order_client_id` names the registered combo even when the leg was never admitted — the
    /// safety net that retired the old failure shape (order Filled via the order-client-id-routed wraps,
    /// Account flat, strategy blind). Both are proven by `tests/combo_engine_fold.rs`.
    ///
    /// **`OrderRecord` counts a combo in COMBO units** (`OrderRecord::apply`'s combo fold): its
    /// `filled_qty` is the units every leg has executed, so it ends at `request.qty` (3 for a 1×2
    /// ratio spread of 3) and the LAST leg's `OrderFilled` closes the combo because every leg is then
    /// complete; `average_fill_price` is the net per combo unit, `combo_net`'s law over the legs' fill
    /// prices. Per-leg truth lives in the bare `Fill`s (Account) — pinned by
    /// `tests/combo_engine_fold.rs`.
    ///
    /// **Fill prices are the raw quotes worsened by per-leg adverse slippage** — the net limit the
    /// trigger enforced binds pre-slippage (see `fill_combos`).
    ///
    /// `self.position` is deliberately NOT moved: it tracks this book's own single `symbol` for
    /// `resolve_intrabar_fills`' bracket guard, while combo legs are other instruments. Folding
    /// foreign-instrument quantities into it would corrupt the single-symbol fill pass.
    fn emit_combo_fills(
        &mut self,
        order_client_id: OrderIdKey,
        combo: &RestingCombo,
        quotes: &[OrderComboLegQuote],
        ts: i64,
    ) {
        // a combo holds no deadline (GTC only, `combo_refusal`), so a fill of one drops none
        // maker/taker by ORDER KIND, matching `emit_fill`: a net or leg-limit combo books maker.
        let is_maker = combo.net_limit.is_some() || combo.legs.iter().any(|l| l.limit.is_some());
        let n = combo.legs.len();
        for (i, leg) in combo.legs.iter().enumerate() {
            let raw_price = quotes[i].1;
            // selling the combo flips every leg (the venue convention `OrderComboLeg` documents)
            let leg_side = leg.side(combo.side);
            let leg_quantity = leg.qty(combo.qty);
            // the flat `slippage` plus the opt-in impact charge on the LEG's own bars (a priced combo books
            // maker and pays the fraction alone), then the opt-in fixed amount, which a priced combo's limit
            // bounds: the simulator's combo fill (`slippage_for` + `fill_terms` with `priced` as both flags); a combo
            // fills on the bar clock, so its context is the bars, and a leg carries no limit of its own fill
            let inverse = self.leg_inverse_unit(leg.symbol);
            // with no impact model the fraction is `slippage` itself and no charge is built (`booked_price`'s)
            let slip = if !self.impact_armed() {
                self.slippage
            } else {
                let charge = ImpactCharge {
                    lane: ImpactLane::Bar,
                    is_maker,
                    side: leg_side,
                    size: leg_quantity,
                    price: raw_price,
                    coin: self.coin_counted(ImpactLane::Bar, inverse),
                    limit: None,
                };
                self.slippage_for(leg.symbol, ts, &charge)
            };
            let px = adverse_fill_price(raw_price, leg_side, slip);
            let (px, _) = adverse_fill_amount(px, leg_side, self.slippage_amount, is_maker);
            // Each leg fills on its OWN instrument, so the underlying source (if wired) is queried
            // per LEG symbol; a non-`PercentOfUnderlying`/no-source combo is byte-identical.
            let commission =
                self.commission_for(is_maker, leg_quantity, px, leg.symbol, ts, inverse);
            let fill = FillEvent {
                // the single-symbol path's namespace and counter, so each leg's id is its own
                trade_id: self.next_trade_id(order_client_id),
                order_client_id,
                venue: self.venue,
                // the LEG's own instrument — never the (empty) combo symbol
                symbol: leg.symbol,
                side: leg_side,
                last_qty: leg_quantity,
                last_price: px,
                commission,
                commission_asset: Self::commission_asset_for(inverse),
                liquidity_side: LiquiditySide::from_maker(is_maker),
                timestamp: ts,
                mark_price: None,
                position_side: vike_model::events::PositionSide::Both,
            };
            if self.capture_fills {
                self.fills.lock().unwrap().push(Fill {
                    side: leg_side,
                    size: leg_quantity,
                    price: px,
                    commission,
                    timestamp: ts,
                    is_maker,
                    symbol: fill.symbol,
                    // a combo keeps the bar clock (`on_bar_sides`' `fill_combos`)
                    mode: vike_model::FillMode::NextOpen,
                    order_strategy_id: None,
                    rebalance_strategy_id: None,
                });
            }
            self.emit(Event::Fill(fill.clone()));
            let wrap = if i + 1 == n {
                Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp: ts })
            } else {
                Event::OrderPartiallyFilled(OrderPartiallyFilled {
                    order_client_id,
                    fill,
                    timestamp: ts,
                })
            };
            self.emit(wrap);
        }
        // no fill price: a combo carries no links (`submit` refuses them), so it reduces nothing
        self.apply_contingency(order_client_id, combo.qty, 0.0, ts);
    }
}
