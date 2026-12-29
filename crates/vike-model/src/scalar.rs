//! Small shared scalar primitives for order/price arithmetic — hoisted here (the common
//! vike-model ancestor) so vike-execution and vike-market-making/vike-core stop each carrying their own copy,
//! while the down-only crate layering holds (vike-market-making depends on vike-model ONLY, so it can't
//! reach into vike-execution's `risk::round_to`). No I/O; pure `f64`/`i32` math.

/// Round `value` onto a `step` grid using round-half-to-EVEN (banker's rounding): the count
/// `(value / step).round_ties_even()`, read back as a price by
/// [`vike_marketdata::TickFraction`], the rule `L2Book` reads its levels by. So an order snapped
/// here and the book's level at the same tick are the same number: 35 ticks of 0.01 is 0.35, where
/// `count * step` was 0.35000000000000003 (owner ruling 2026-11-13, P5.1 point 2).
///
/// Half-to-EVEN, hence `round_ties_even()` and **never** `round()` (which is half-away-from-zero
/// and would move every `.5` boundary); that half of the old `exec/risk.py` `_round_to` parity
/// stands. [`round_to`] and the self-consistent `vike_market_making::avellaneda::snap_to_tick` compute
/// through here; both keep their own `step > 0.0` / `tick > 0.0` guard.
///
/// **A tie is judged on the GUARDED count** (the owner's ruling of 2026-12-22, decision 0346): a count within
/// [`snap_guard`] of a half IS that half, so float dust never picks the side. 0.35 on 0.1 is `3.4999999999999996`
/// steps in f64, a tie, and goes to the even 4, 0.4 (the raw count gave 0.3). A count that is not within the guard of
/// a half rounds as it always did.
///
/// This fn intentionally does NOT guard `step` — callers own that. A `0.0` step yields the raw
/// `inf * 0.0 = NaN` (or `NaN` for a `NaN` step), and a negative step the plain product, exactly
/// as `count * step` did ([`vike_marketdata::TickFraction`]'s third rule).
///
/// How often: once per size or price rounded to nearest (the pre-trade gate's size on its lot, once per order), and
/// per position or size read on its lot ([`on_step`]).
/// `inline(always)`: the gate rounds one order on one step up to four times, and in line the step's fraction
/// (`TickFraction::new`) is read once for all of them; under `#[inline]` the guarded tie left it one copy to call
/// (callgrind 2026-12-28, `sampled-core 100000 rules`: -8.65 instr/bar with the mark).
#[inline(always)]
pub fn round_to_step(value: f64, step: f64) -> f64 {
    let count = value / step;
    let nearest = count.round_ties_even();
    // A count further from a half than its guard is no tie, and its nearest step stands. `count - nearest` is exact,
    // and the count's distance to its half is `0.5 - |count - nearest|`, which `tie_on_guard` computes exactly from a
    // quarter step up to 2^52 steps (under a quarter it is past every guard; from 2^51 the guard is over a half and
    // the count goes there anyway). So a rounded `|count - nearest| + guard` under 0.5, a real sum under it, is a
    // count the guarded tie leaves to nearest. Every other count, a NaN and an infinity too, takes the guarded tie.
    let count = if (count - nearest).abs() + snap_guard(count) < 0.5 {
        nearest
    } else {
        tie_on_guard(count)
    };
    vike_marketdata::TickFraction::new(step).price_of(count)
}

/// [`round_to_step`]'s count within its [`snap_guard`] of a half, or one the plain test cannot place: the half, to
/// even, when the guard is under half a step (a count below about 5.6e14), else the count to nearest, half to even;
/// a count ON the grid would read as a tie past that.
///
/// How often: once per count rounded within a billionth of a step (or its ulps) of a half, a NaN or an infinity.
#[cold]
#[inline(never)]
fn tie_on_guard(count: f64) -> f64 {
    let half = count.floor() + 0.5;
    let guard = snap_guard(count);
    let count = if guard < 0.5 && (count - half).abs() <= guard { half } else { count };
    count.round_ties_even()
}

/// Guarded [`round_to_step`]: `None`, a `0.0` step, or a NEGATIVE step all fall through to
/// identity. This is the form every SymbolProperties-driven call site wants — hoisted from
/// `vike_execution::risk` (PR #481) so vike-simulator's `OrderBrokerSimulator` stops
/// reaching UP into vike-execution for four lines of arithmetic.
///
/// PARITY: the `step > 0.0` guard is load-bearing and is NOT the same as calling
/// [`round_to_step`] directly — [`nz_step`] admits a negative step (it only rejects `0.0`), and
/// a negative step here must round to identity, not compute.
#[inline]
pub fn round_to(value: f64, step: Option<f64>) -> f64 {
    match step {
        Some(s) if s > 0.0 => round_to_step(value, s), // Python round() = half-even
        _ => value,
    }
}

/// A level this many ticks off the grid counts as on it: a level a percentage lands exactly on the
/// grid may come out of f64 a few ulps past it, and without this it would snap a whole tick away.
const SNAP_GUARD_TICKS: f64 = 1e-9;

/// f64's own noise in a count of `count` steps: four ulps of the count. The whole guard of a count on a step no cap
/// judges on ([`floor_to_step_ulps`]), and the part of [`snap_guard`] that grows with the count.
///
/// How often: once per guarded count (a sized entry, a snap, a tie); never per bar or per fill that sizes nothing.
#[inline]
fn ulp_guard(count: f64) -> f64 {
    // one product: `(c · ε) · 4` and `c · 4ε` are the same double unless `c · ε` is subnormal (a count under 1e-292
    // steps), where `snap_guard`'s billionth covers either and a floor of the count plus either is the same
    count.abs() * (4.0 * f64::EPSILON)
}

/// The guard, in steps, of a size or a level that is `count` steps: [`SNAP_GUARD_TICKS`], or four ulps of the count
/// ([`ulp_guard`]) when that is more, as f64's own noise grows with the count (past about 1.1e6 steps). What is shared
/// is the GUARD, the ONE judgement of float dust (decision 0346): a position's lot reading, a floor to a step
/// ([`floor_to_step`]), a tie ([`round_to_step`]), a band's judgement of a price ([`on_step`]) and a cap
/// ([`cap_on_step`]) take it as what is ON a step; a price's snap takes the same guard, then cuts four decimals of a
/// tick ([`TICK_CUT`]), so a level within a ten-thousandth of a tick of the grid snaps onto it.
#[inline]
fn snap_guard(count: f64) -> f64 {
    SNAP_GUARD_TICKS.max(ulp_guard(count))
}

/// **A position as its `lot` reads it**: a size within its lot's guard of a whole number of lots IS that number of
/// lots, any other size is as it stands. A fill leaves a raw f64 sum (`crate::money::fill`'s `compute_fill`): long 0.3,
/// then 0.1 sold, is `0.19999999999999998`, and long 0.1, then 0.2 bought, is `0.30000000000000004`; on a 0.1 lot that
/// dust is no part of the position, which the venue holds as 0.2 or 0.3. The guard is the one a price's snap takes
/// ([`snap_guard`]): [`SNAP_GUARD_TICKS`] of a lot, or four ulps of the count of lots when that is more, so a 1e-8 lot
/// (OKX spot, alpaca crypto), whose 1e-9 is under one ulp of 0.2, still reads its dust. The pre-trade gate reads a
/// reduce's position AND its asked size by it (`vike_risk::RiskGate`'s reduce lanes), so a full close the core sized
/// from the book is no overshoot and, under a halt, no trap. No lot, a `0.0` or a negative one: as it stands.
#[inline]
pub fn position_on_lot(position: f64, lot: Option<f64>) -> f64 {
    let Some(lot) = lot.filter(|l| *l > 0.0) else {
        return position;
    };
    on_step(position, lot).unwrap_or(position)
}

/// **`value` read as a whole number of `step`s**: that whole number's value ([`round_to_step`]) when `value` lies within
/// its [`snap_guard`] of it, `None` when it does not. The one test of what is ON a step: a position's lot reading
/// ([`position_on_lot`]), a banded grid's judgement of a price (`crate::GridTickBands::off_band`), the gatewayhub's and
/// the door's reading of an order on a grid and the IBKR bridge's nesting of two increments all take it, so no second
/// epsilon says otherwise. `step` is a positive number; the caller owns that.
#[inline]
pub fn on_step(value: f64, step: f64) -> Option<f64> {
    let on = round_to_step(value, step);
    ((value - on).abs() <= step * snap_guard(value / step)).then_some(on)
}

/// **The highest figure `cap` admits**: `cap` and the float dust of the judgement. `scale` is the largest magnitude
/// summed into the cap or the figure judged against it (the cap itself when neither is a sum); `step_value` is what one
/// step of the judged quantity is worth (a tick, a lot's cost), `0.0` with none. The dust is [`SNAP_GUARD_TICKS`] of a
/// step or four ulps of `scale`, whichever is more, plus four ulps of `scale` for the figure's own products. A cap reads
/// `figure > cap_on_step(cap, ..)`; a floor (a bound a figure must not fall below) `floor > cap_on_step(figure, ..)`. A
/// dust that is not finite is none, so an infinite cap answers itself and a NaN stays NaN.
///
/// **The plain comparison goes first, and the dust only on its failing side.** The dust added is never negative:
/// `ulps` is a magnitude (or NaN), `f64::max` passes over a NaN, so the sum is a non-negative number, an infinity or
/// a NaN, and the last two add none. So `cap_on_step(cap, ..)` is never below `cap` (a NaN `cap` stays NaN), and with
/// the same arguments, bit for bit:
/// - a cap: `figure > cap_on_step(cap, ..)` is `figure > cap && figure > cap_on_step(cap, ..)`;
/// - a floor: `floor > cap_on_step(figure, ..)` is `floor > figure && floor > cap_on_step(figure, ..)`;
/// - an admit: `x <= cap_on_step(room, ..)` is `x <= room || x <= cap_on_step(room, ..)`;
///
/// a NaN on either side failing both. Every judge of a cap writes it so, with the dust and everything computed only
/// for it (a lot's worth, a scale) in a `#[cold]` function behind the plain test: a judgement far from its cap pays
/// one compare (`crates/vike-model/tests/scalar_property_tests.rs`'s `a_cap_judged_plain_first_is_the_cap_judged_whole`
/// holds the three forms equal).
#[inline]
#[must_use]
pub fn cap_on_step(cap: f64, scale: f64, step_value: f64) -> f64 {
    let ulps = scale.abs().max(cap.abs()) * f64::EPSILON * 4.0;
    let dust = (SNAP_GUARD_TICKS * step_value.abs()).max(ulps) + ulps;
    cap + if dust.is_finite() { dust } else { 0.0 }
}

/// The lot a reduce is read on ([`position_on_lot`]): the symbol's `lot` when it is a positive one and the order's
/// `side` opposes the `position`, else none, so an order that reduces nothing pays no snap. The pre-trade gate's
/// reduce lanes read on it (`vike_risk::RiskGate`), and every reader beside the gate through [`reduce_on_lot`].
#[inline]
pub fn reduce_lot(lot: Option<f64>, side: i32, position: f64) -> Option<f64> {
    match lot {
        Some(lot) if lot > 0.0 && is_reducing_direction(side, position) => Some(lot),
        _ => None,
    }
}

/// **A reduce as its lot reads it**: an order of `side` that opposes `position` reads the position AND its size `qty` on
/// `lot` ([`position_on_lot`] on [`reduce_lot`]), so a fill's float dust in either is no part of the comparison; any
/// other order reads both as they stand, since it compares no size to the position. The pre-trade gate's reading of a
/// reduce, for a reader beside the gate that must not judge a close otherwise.
#[inline]
pub fn reduce_on_lot(side: i32, position: f64, qty: f64, lot: Option<f64>) -> (f64, f64) {
    let on = reduce_lot(lot, side, position);
    (position_on_lot(position, on), position_on_lot(qty, on))
}

/// A raw level keeps four decimals of a tick, cut toward zero, before it snaps, so a level within a
/// ten-thousandth of a tick of the grid stays on it and one further off snaps, at most one tick.
/// MEASURED only at a 0.01 tick (ETHUSDT), where it is 6 decimals of price, and picked by 12 rows of
/// the strategy lab's set A, with three other readings fitting those rows equally well; at any other
/// tick it is an assumption with no reference list behind it. The owner ruled it ONE rule wherever an
/// order runs (decision 0269, row 27), so an order's price never depends on where it runs.
///
/// It is a cut of the PRICE, not float dust, so [`on_step`] does not read it: f64's noise at a level is a few ulps of its
/// count of ticks (9e-12 of a 0.01 tick at 100.00), which [`snap_guard`] covers on either side, while the cut forgives a
/// level up to 1e-4 of a tick past a line, and only away from zero (100.0000005 at 0.01 snaps to 100.00 both ways,
/// 99.9999995 leaves a sell stop at 99.99), ten million times that noise.
const TICK_CUT: f64 = 10_000.0;

/// Snapshot a STOP's level onto the `tick` grid by its side: a buy stop UP, a sell stop DOWN, so it never
/// fires before the level stated. [`round_to`] rounds to nearest, which is not this. `None`, a `0.0`
/// or a negative tick is identity, as [`round_to`]'s guard is. A stop-limit's TRIGGER snaps as a
/// limit ([`snap_limit`]), and its limit too.
#[inline]
pub fn snap_stop(side: i32, price: f64, tick: Option<f64>) -> f64 {
    snap_by_side(price, tick, side > 0)
}

/// Snapshot a LIMIT's level onto the `tick` grid by its side: a buy limit DOWN, a sell limit UP, so it
/// never pays more than the level stated. The guard and the cut are [`snap_stop`]'s.
#[inline]
pub fn snap_limit(side: i32, price: f64, tick: Option<f64>) -> f64 {
    snap_by_side(price, tick, side <= 0)
}

/// **The limit price and the size an order goes out at on a grid of `tick` and `lot`**: the limit on the tick in the
/// trader's favour ([`snap_limit`]; a non-finite one as stated, a snapped infinity being a NaN) and the size on the lot
/// ([`round_to`], half to even). ONE law for the pre-trade gate's normalize (`vike_risk::RiskGate`) and the tradehub
/// door, which judges an order on the grid it holds and says what the order goes out as.
#[inline]
pub fn sent_on_grid(
    side: i32,
    limit: Option<f64>,
    qty: f64,
    tick: Option<f64>,
    lot: Option<f64>,
) -> (Option<f64>, f64) {
    let limit = limit.map(|p| if p.is_finite() { snap_limit(side, p, tick) } else { p });
    (limit, round_to(qty, lot))
}

/// The one side-directed snap: the level in ticks, cut ([`TICK_CUT`]) with the guard added first,
/// then ceiled or floored with the guard. The guard goes in first, or f64 noise takes a level on the
/// grid under its line and a down-snap then loses a tick: a plain cut does that to 8,356 of the
/// 400,001 exact prices from 1000 to 5000 at 0.01. It grows with the level once f64's own noise
/// outgrows [`SNAP_GUARD_TICKS`], past about 1.1e6 ticks. A tick that divides one unit of price (0.01,
/// 0.25) counts the ticks in one unit; any other tick (5, 0.3) counts in the tick. The snapped count
/// reads back through [`vike_marketdata::TickFraction`], so a snapped level is the double nearest
/// its decimal value (3 ticks of 0.01 is 0.03, not 0.030000000000000002; 3 ticks of 0.3 is 0.9).
///
/// shortcut: past about 1e10 ticks that noise reaches the decimals kept, so a level 3 ulps off the
/// grid can lose a tick (exact grid prices still hold); no list is near it, and only decimal
/// arithmetic would cure it.
fn snap_by_side(price: f64, tick: Option<f64>, up: bool) -> f64 {
    let Some(tick) = tick.filter(|t| *t > 0.0) else {
        return price;
    };
    let in_one = (1.0 / tick).round();
    let divides = in_one >= 1.0 && (in_one * tick - 1.0).abs() < 1e-9;
    let ticks = if divides { price * in_one } else { price / tick };
    let guard = snap_guard(ticks);
    let cut = ((ticks + guard) * TICK_CUT).trunc() / TICK_CUT;
    let snapped = if up { (cut - guard).ceil() } else { (cut + guard).floor() };
    vike_marketdata::TickFraction::new(tick).price_of(snapped)
}

/// `qty` counted in `step`s: a step that is one over a whole number `n` (0.00001, 0.5, 1) counts by multiplying by `n`, any
/// other step (5, 0.3) by dividing by itself.
#[inline]
fn steps_in(qty: f64, step: f64) -> f64 {
    let per_unit = (1.0 / step).round();
    if per_unit >= 1.0 && (per_unit * step - 1.0).abs() <= f64::EPSILON {
        qty * per_unit
    } else {
        qty / step
    }
}

/// **The whole `step`s in `qty`**: its count of steps ([`steps_in`]) floored, a count within [`snap_guard`] under a whole
/// one being that whole one. The ONE guarded count: [`floor_to_step`] reads it back as a size, and
/// `crate::money::margin`'s `amount_to_order` walks from it. `step` is a positive number; the caller owns that.
///
/// How often: once per sized entry (a size worked out from money, a share, a cut, a rebalance child, a target walk).
#[inline]
pub(crate) fn whole_steps(qty: f64, step: f64) -> f64 {
    let steps = steps_in(qty, step);
    (steps + snap_guard(steps)).floor()
}

/// `qty` floored to a whole number of `step`s, as a venue's quantity filter takes a size. The floor is GUARDED
/// ([`whole_steps`], decision 0346): a count within [`snap_guard`] under a whole number of steps IS that number, so
/// float dust costs no lot. 0.3 of money at a price of 0.1 is `2.9999999999999996` units in f64 and is 3 on a step of 1
/// (a bare floor gave 2); 0.29 on a step of 0.01 (`0.29 · 100` is `28.999999999999996`) is 0.29 (a bare floor gave
/// 0.28). What a counted step costs over the money it was worked out from is the dust every cap admits
/// ([`cap_on_step`]), so three lots of 0.1 fit a cap of 0.3 and a fourth is refused. One law for a size worked out from
/// money, a position's whole lots and the share of one a rule closes (a signed position floors its magnitude: the
/// caller keeps the sign). The count reads back through [`vike_marketdata::TickFraction`], so the answer is the double
/// nearest its decimal, which the count times the step, rounded twice, can miss. A step that is not a positive number
/// leaves `qty` as it is.
///
/// How often: once per sized entry; never per bar or per fill that sizes nothing.
pub fn floor_to_step(qty: f64, step: f64) -> f64 {
    if step.is_nan() || step <= 0.0 {
        return qty;
    }
    vike_marketdata::TickFraction::new(step).price_of(whole_steps(qty, step))
}

/// [`floor_to_step`] on a `step` no cap judges on (a run's own quantity step that is not the gate's lot,
/// `vike_tactics::TacticsSizing::floor`): the guard is f64's own noise alone ([`ulp_guard`]), so `2.9999999999999996`
/// steps count 3 and `2.99999999995` count 2. A count the ulps round up costs at most four ulps of its money, which
/// every cap's own ulps cover; the billionth of a step [`floor_to_step`] forgives is covered only by a cap on that same
/// step, so it is left out here.
///
/// How often: once per size a strategy floors on a run step that is not the gate's lot (the strategy lab's desk).
pub fn floor_to_step_ulps(qty: f64, step: f64) -> f64 {
    if step.is_nan() || step <= 0.0 {
        return qty;
    }
    let steps = steps_in(qty, step);
    vike_marketdata::TickFraction::new(step).price_of((steps + ulp_guard(steps)).floor())
}

/// The quantity that spends `share` of `equity` with its commission: `(share · equity − per_order) / (unit · (1 + rate) +
/// per_unit)`, `unit` being what one unit of quantity is worth at the entry's price
/// ([`crate::ContractValue::unit_value`]), `rate` the commission as a fraction of the value, `per_unit` per unit of
/// quantity and `per_order` per order, both in the money of `equity`. A zero commission subtracts, scales and adds nothing (an
/// IEEE no-op on each term), so with none it is `share · equity / unit` bit for bit; `0.0` when the denominator is.
/// The one percent-of-equity law: `vike_portfolio::sizing::PositionSizerPercentEquity` and `vike_tactics::TacticsSizing` both size by it.
#[inline]
pub fn share_quantity(
    share: f64,
    equity: f64,
    unit: f64,
    rate: f64,
    per_unit: f64,
    per_order: f64,
) -> f64 {
    let denominator = unit * (1.0 + rate) + per_unit;
    if denominator != 0.0 { (share * equity - per_order) / denominator } else { 0.0 }
}

/// The `SymbolProperties` → [`round_to`] convention: `0.0` means UNCONSTRAINED, so it becomes
/// `None`; every other value (including a nonsensical negative, which [`round_to`]'s own guard
/// then neutralizes) passes through as `Some`.
#[inline]
pub fn nz_step(x: f64) -> Option<f64> {
    (x != 0.0).then_some(x)
}

/// Order notional as a MAGNITUDE: `|qty| · |ref_price| · |multiplier|`.
///
/// All three factors enter ABSOLUTE, deliberately. A COMBO's price is the SIGNED net limit
/// (`OrderCombo::net_limit`) and goes negative for a credit structure; a signed factor would make
/// a `notional < min_notional` floor spuriously trip (denying every credit combo) while a
/// `notional > cap` check could never trip — so an arbitrarily large credit combo would escape
/// the per-order cap entirely. The multiplier is part of the notional for the same reason it is
/// part of [`crate::money::margin::initial_margin`] and of `OrderBrokerSimulator::apply_fill`'s fill gate: omitting
/// it made the same floor judge multiplier != 1 instruments (options, inverse perps) differently
/// live vs backtest. `multiplier` is 1.0 for ordinary instruments, and `x * 1.0` is an IEEE-754
/// no-op, so those notionals are bit-identical either way.
#[inline]
pub fn order_notional(qty: f64, ref_price: f64, multiplier: f64) -> f64 {
    qty.abs() * ref_price.abs() * multiplier.abs()
}

/// SIGNED position notional: `size · price · multiplier`, sign and all — a long contributes `+`,
/// a short `−`, so a hedged pair NETS to (near) zero.
///
/// This is the THIRD notional shape in the workspace and it is deliberately NOT
/// [`order_notional`]: this one values a HELD position (net exposure, equity marks, the cash a
/// fill moves), where the sign IS the answer. Stripping it would make a net exposure report gross,
/// `equity_now` count a short as a credit, and `cash -= delta · price · mult` move cash the wrong
/// way on a sell.
///
/// The factor ORDER is load-bearing: f64 multiplication is commutative but NOT associative, so
/// this computes `(size · price) · multiplier` exactly as every hand-rolled site it replaces did.
/// A `1.0` multiplier is an IEEE-754 no-op, so ordinary instruments are bit-identical either way.
#[inline]
pub fn signed_notional(size: f64, price: f64, multiplier: f64) -> f64 {
    size * price * multiplier
}

/// GROSS position notional: `|size| · price · multiplier` — magnitude in the SIZE ONLY.
///
/// The SECOND notional shape, and the one most easily confused with the other two. It differs
/// from [`signed_notional`] in stripping the position's DIRECTION (a hedged pair sums to its two
/// legs' notionals, never zero — the gross-exposure / margin-base / notional-at-risk fold) and
/// from [`order_notional`] in leaving `price` and `multiplier` SIGNED. That asymmetry is not an
/// oversight: [`order_notional`] prices an ORDER whose reference price may be a signed combo net
/// limit, whereas the price feeding a position fold is a venue MARK — already positive — and every
/// hand-rolled site this replaces (`Account::gross_notional_priced`, the liquidation notional
/// folds) passes marks through unmodified. Wrapping them in `.abs()` here would be a silent
/// behavior change on any negative-price instrument, so the hoist preserves exactly what was there.
///
/// Factor order is load-bearing for the same reason as [`signed_notional`]:
/// `(|size| · price) · multiplier`.
#[inline]
pub fn gross_notional(size: f64, price: f64, multiplier: f64) -> f64 {
    size.abs() * price * multiplier
}

/// The DIRECTION half of the reduce predicate: the order pushes against a non-zero position
/// (`side · position_size < 0.0`). Says nothing about whether the position COVERS the order —
/// a reversal that flips through flat satisfies this too.
///
/// This is deliberately its own fn because the two consumers genuinely differ:
/// [`is_covered_reduce`] adds a coverage requirement, while `OrderBrokerSimulator::apply_fill`'s
/// opening/closing split is direction-ONLY (a flip is its closing fill, and only a below-min one is
/// cut down to the close). Naming the
/// shared half lets both share code without pretending they are the same rule.
#[inline]
pub fn is_reducing_direction(side: i32, position_size: f64) -> bool {
    side as f64 * position_size < 0.0
}

/// The pure-reduce predicate (LEAN's) every bypass of the gate reads, DERIVED FROM STATE ONLY: the
/// order opposes a non-zero position AND that position covers it, i.e. it shrinks `abs(position)`
/// without flipping through flat.
///
/// It takes no `reduce_only` flag, and that is the rule, not an omission. The flag is
/// caller-asserted; it may not widen this predicate, and both requirements stand with or without it:
///
/// * COVERAGE (`|position| >= |qty|`): `OrderBrokerSimulator::apply_fill` (the reference for the anti-stranding
///   rule) never consults a flag and derives closing-ness from the ACTUAL position. A flat-book
///   "reduce_only" order is an OPENING order and must stay floor-gated, or a buggy strategy tagging
///   entries `reduce_only` would put sub-floor opening orders on the wire.
/// * DIRECTION (`is_reducing_direction`): a `reduce_only`-tagged SAME-DIRECTION ADD — one that
///   INCREASES exposure but happens to be magnitude-covered (long 5, BUY 2 tagged reduce_only) —
///   is NOT a reduce. Without this guard the coverage check alone admitted it, laundering an
///   exposure-increasing order past the floor/margin/impact bypasses (a live-vs-backtest
///   asymmetry: `apply_fill`'s direction-only opening split floor-gates the very same order).
///   Real venues (binance/bybit) REJECT a reduce_only order that would increase the position, so
///   trusting the flag to reduce when the direction says it adds is a contradiction.
#[inline]
pub fn is_covered_reduce(side: i32, position_size: f64, qty: f64) -> bool {
    is_reducing_direction(side, position_size) && position_size.abs() >= qty.abs()
}

/// **Whether an order is taken for a CLOSE where only a close may leave** (the control door's `order_closes`, and the
/// core's drain while an account's first reconcile pass is owed, decision 0246's amendment of 2026-12-20): the
/// position covers it ([`is_covered_reduce`]), or it asserts `reduce_only` on a venue that puts the flag on the wire
/// and cuts it at the account's net (`venue_enforces_reduce_only`, [`crate::Venue::clips_reduce_only`]), which cannot
/// open with it.
/// Anywhere else a flagged order goes out plain and can open, so the position alone decides; an order past the
/// position is an open, WHOLE, never split into its close and its rest.
#[inline]
pub fn order_closes_position(
    side: i32,
    position_size: f64,
    qty: f64,
    reduce_only: bool,
    venue_enforces_reduce_only: bool,
) -> bool {
    is_covered_reduce(side, position_size, qty) || (reduce_only && venue_enforces_reduce_only)
}

/// The side (`+1` / `-1`) of the order that CLOSES a signed `position_size`: `-1` for a long
/// (`> 0.0`), `+1` for a short — and `+1` for a flat (`0.0`) position too. Matches the three
/// ported sites byte-for-byte (`Account::apply_liquidation`, the `margin_call` liquidation
/// intent, and the runtime `Flatten` intent), including the flat/`0.0 → +1` edge.
#[inline]
pub fn closing_side(position_size: f64) -> i32 {
    if position_size > 0.0 { -1 } else { 1 }
}

/// **The dust boundary of both reduce-only laws** ([`reduce_only_room`] and [`closed_or_turned`]): a position, or what
/// is left of it past the closes in flight, at or under this (absolute) is NONE. One number, so "is a position still
/// open on the side this order closes?" and "how much is left to close?" never disagree about dust; the live core
/// names it for its own core-held stop lines too, and `vike_risk::closing_only` reads it as its tolerance.
pub const POSITION_TOLERANCE: f64 = 1e-12;

/// **The reduce-only law at the fill** (R33, the live core's form): the most a reduce-only order of `side` may fill
/// against `position`, less the closes of that side already `in_flight`, so it never opens or flips the position.
/// `None` when nothing is left to reduce: `side` does not reduce `position` (a flat book, or a position on the side it
/// would add to: [`is_reducing_direction`]), or the room is at or under [`POSITION_TOLERANCE`], or NaN.
/// The live core's `core_held_fire_quantity`, `rearm_failed_core_held_stops` and `hold_entry_back` and the paper book's
/// `reduce_only_ended` (with `in_flight` 0) ask it, and so do `vike_simulator`'s
/// `OrderBrokerSimulator::reduce_only_size` and its order list's intake (both with `in_flight` 0), and the per-owner
/// closing-only law (`vike_risk::closing_only`, with the owner's own resting closes in flight). Here, in the
/// vocabulary, because that law sits below the fill crates (decision 0322's crate, layer 15).
#[inline]
pub fn reduce_only_room(side: i32, position: f64, in_flight: f64) -> Option<f64> {
    // a NaN room is no room: `>` is false for it
    is_reducing_direction(side, position)
        .then(|| position.abs() - in_flight)
        .filter(|room| *room > POSITION_TOLERANCE)
}

/// **Whether nothing is left for a reduce-only order of `side` to close** (R33b, the live core's form): `position` is
/// flat (at or under [`POSITION_TOLERANCE`], absolute), on the side `side` would add to, or NaN. The live core's
/// `core_held_fire_quantity`, `clear_stale_core_held_stops`, `rearm_failed_core_held_stops` and the arm's `covered`
/// mark ask it with the side of the stop; the paper book's `end_reduce_only_exits` with the closing side of the
/// position a fill pass found (a pass that found the book flat closed nothing), and ends that side's reduce-only
/// orders. The simulator has no copy: it keeps such an order and drops it at its fill.
#[inline]
pub fn closed_or_turned(side: i32, position: f64) -> bool {
    !(is_reducing_direction(side, position) && position.abs() > POSITION_TOLERANCE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_to_step_is_half_to_even() {
        // The load-bearing parity property: ties round to the nearest EVEN multiple
        // (Python round() / round_ties_even), NOT half-away-from-zero.
        assert_eq!(round_to_step(0.5, 1.0), 0.0);
        assert_eq!(round_to_step(1.5, 1.0), 2.0);
        assert_eq!(round_to_step(2.5, 1.0), 2.0);
        assert_eq!(round_to_step(3.5, 1.0), 4.0);
        // same property on a 0.5 grid (every intermediate value is exact in f64)
        assert_eq!(round_to_step(2.25, 0.5), 2.0); // 4.5 -> 4 (even)
        assert_eq!(round_to_step(2.75, 0.5), 3.0); // 5.5 -> 6 (even)
    }

    #[test]
    fn covered_reduce_requires_direction_and_coverage() {
        // A REVERSAL opposes the position but is NOT covered by it.
        assert!(!is_covered_reduce(-1, 1.0, 3.0));
        // A capped flatten, and SELL 2 into a long 5, oppose it and are covered.
        assert!(is_covered_reduce(-1, 3.0, 1.0));
        assert!(is_covered_reduce(-1, 5.0, 2.0));
        // A FLAT book covers nothing: an order on it is OPENING however it is tagged.
        assert!(!is_covered_reduce(1, 0.0, 2.0), "flat is still opening");
        // A SAME-DIRECTION ADD (BUY 2 into a long 5) is NOT a reduce, even though the position
        // magnitude-covers it: the direction half refuses it, so it is the opening order it is.
        // (This was the latent asymmetry: the gate admitted it while `OrderBrokerSimulator::apply_fill`
        // floor-gated it as an opening fill; binance/bybit reject a reduce_only order that would
        // increase the position.)
        assert!(!is_covered_reduce(1, 5.0, 2.0), "same-direction add is not a covered reduce");
    }

    /// A reduce-only order fills at most the position it reduces, less the closes in flight; nothing on the wrong side
    /// (a flat book, or the side it would add to), and nothing at a room of `1e-12` or under, or NaN.
    #[test]
    fn reduce_only_room_is_the_position_it_reduces_less_the_closes_in_flight() {
        assert_eq!(reduce_only_room(-1, 3.0, 0.0), Some(3.0), "a sell reduces a long");
        assert_eq!(reduce_only_room(1, -3.0, 0.0), Some(3.0), "a buy reduces a short");
        assert_eq!(reduce_only_room(1, 3.0, 0.0), None, "a buy adds to a long");
        assert_eq!(reduce_only_room(-1, 0.0, 0.0), None, "a flat book reduces nothing");
        assert_eq!(reduce_only_room(-1, 3.0, 1.0), Some(2.0), "the closes in flight come off");
        assert_eq!(reduce_only_room(-1, 3.0, 3.0), None, "the closes in flight cover it");
        assert_eq!(reduce_only_room(-1, 1e-12, 0.0), None, "a room of 1e-12 is none");
        assert_eq!(reduce_only_room(-1, 3.0, f64::NAN), None, "a NaN room is none");
        assert_eq!(reduce_only_room(-1, f64::NAN, 0.0), None, "a NaN position reduces nothing");
    }

    /// ONE dust boundary: with nothing in flight, a position has room to close exactly when it is not closed or
    /// turned, on every side, sign, dust size, NaN and infinity; dust past the closes in flight is no room either.
    #[test]
    fn both_reduce_only_laws_read_one_dust_boundary() {
        let positions = [
            0.0,
            -0.0,
            1e-13,
            5e-13,
            POSITION_TOLERANCE,
            2e-12,
            1.0,
            -1e-13,
            -POSITION_TOLERANCE,
            -2e-12,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for side in [-1, 0, 1] {
            for p in positions {
                let room = reduce_only_room(side, p, 0.0);
                assert_eq!(room.is_some(), !closed_or_turned(side, p), "side {side}, position {p}");
            }
        }
        assert!(closed_or_turned(-1, 1e-13), "a dust position is flat");
        assert_eq!(reduce_only_room(-1, 1e-13, 0.0), None, "…and leaves no room");
        let dust_left = reduce_only_room(-1, 1.0, 1.0 - 1e-13);
        assert_eq!(dust_left, None, "dust past the closes in flight is no room");
        // with closes in flight: a room just over the boundary is room, one at or under it is none
        assert_eq!(reduce_only_room(-1, 3e-12, 1.5e-12), Some(1.5e-12), "1.5e-12 left is room");
        let over = reduce_only_room(1, -1.0, 1.0 - 1.5e-12);
        assert!(over.is_some_and(|room| room > POSITION_TOLERANCE), "a short's too: {over:?}");
        assert_eq!(reduce_only_room(-1, 2e-12, 1e-12), None, "exactly 1e-12 left is none");
        assert_eq!(reduce_only_room(-1, 3e-12, 2.5e-12), None, "under it too");
    }

    /// Nothing is left to close when the position is flat (at or under 1e-12, absolute) or on the other side; a
    /// position over 1e-12 on the side the order reduces is still there.
    #[test]
    fn closed_or_turned_reads_the_position_against_the_side_that_closes_it() {
        assert!(closed_or_turned(-1, 0.0), "flat");
        assert!(closed_or_turned(-1, 1e-12) && closed_or_turned(1, -1e-12), "1e-12 is flat");
        assert!(!closed_or_turned(-1, 2e-12) && !closed_or_turned(1, -2e-12), "2e-12 is open");
        assert!(closed_or_turned(-1, -1.0) && closed_or_turned(1, 1.0), "turned");
        assert!(!closed_or_turned(-1, 1e6), "absolute: any size over 1e-12");
        assert!(closed_or_turned(-1, f64::NAN), "a NaN reads as closed");
    }

    #[test]
    fn a_close_is_covered_or_flagged_where_the_venue_puts_the_flag_on_the_wire() {
        // covered, flag or no flag, on any venue
        assert!(order_closes_position(-1, 10.0, 10.0, false, false));
        // a reversal past flat is an open, whole: the flag on a venue that drops it saves nothing
        assert!(!order_closes_position(-1, 10.0, 35.0, false, true));
        assert!(!order_closes_position(-1, 10.0, 35.0, true, false));
        // a flagged order on a flat book closes only where the venue enforces the flag
        assert!(order_closes_position(-1, 0.0, 4.0, true, true));
        assert!(!order_closes_position(-1, 0.0, 4.0, true, false));
    }

    #[test]
    fn reducing_direction_matches_every_spelling_it_replaced() {
        // Each form was a hand-spelled site. `is_reducing_direction` must reproduce it EXACTLY over
        // the reachable domain (side is always +/-1; position is finite): this pins the hoist as
        // behavior-preserving. Outside that domain the forms part ways (a side of 0, a NaN size).
        for side in [1i32, -1] {
            for p in [0.0f64, -0.0, 1.0, -1.0, 1e-12, -1e-12, 1e18, -1e18] {
                let reducing = is_reducing_direction(side, p);
                let opening = p == 0.0 || (p > 0.0) == (side > 0); // the sim's opening splits
                assert_eq!(!reducing, opening, "side={side} p={p}");
                let closing = p != 0.0 && (p > 0.0) != (side > 0); // `cap_to_leverage`, the min-hold
                assert_eq!(reducing, closing, "side={side} p={p}");
                let credited = p != 0.0 && (side as f64 * p) < 0.0; // `reduces`, the reversal credits
                assert_eq!(reducing, credited, "side={side} p={p}");
                let door = p != 0.0 && (side > 0) == (p < 0.0); // the control door's Modify reads
                assert_eq!(reducing, door, "side={side} p={p}");
            }
        }
    }

    #[test]
    fn order_notional_is_a_magnitude() {
        assert_eq!(order_notional(2.0, 3.0, 1.0), 6.0);
        // a credit combo's SIGNED net limit must still yield a positive notional, or the floor
        // trips spuriously while the cap can never trip
        assert_eq!(order_notional(2.0, -3.0, 1.0), 6.0);
        assert_eq!(order_notional(-2.0, 3.0, -1.0), 6.0);
        // multiplier 1.0 is an IEEE-754 no-op, so ordinary instruments are bit-identical
        assert_eq!(order_notional(0.1, 0.2, 1.0), 0.1f64.abs() * 0.2f64.abs());
    }

    #[test]
    fn the_three_notional_shapes_are_genuinely_different() {
        // A SHORT position (size < 0) at a positive mark is where all three part ways — the exact
        // divergence that makes flattening them into one call a silent risk-arithmetic bug.
        assert_eq!(signed_notional(-2.0, 3.0, 1.0), -6.0); // net exposure: direction kept
        assert_eq!(gross_notional(-2.0, 3.0, 1.0), 6.0); // gross exposure: direction stripped
        assert_eq!(order_notional(-2.0, 3.0, 1.0), 6.0); // order gate: magnitude

        // A NEGATIVE price (a credit combo's signed net limit) is where the remaining two part
        // ways: only the order gate strips the price's sign.
        assert_eq!(gross_notional(2.0, -3.0, 1.0), -6.0);
        assert_eq!(order_notional(2.0, -3.0, 1.0), 6.0);
        // A negative multiplier likewise survives both position folds and dies in the order gate.
        assert_eq!(signed_notional(2.0, 3.0, -1.0), -6.0);
        assert_eq!(gross_notional(2.0, 3.0, -1.0), -6.0);
        assert_eq!(order_notional(2.0, 3.0, -1.0), 6.0);
    }

    #[test]
    fn notional_helpers_keep_left_to_right_association() {
        // f64 multiplication is NOT associative, so the hoisted helpers must fold in the same
        // order the hand-rolled sites did — `(size · price) · multiplier`, never `size · (price ·
        // multiplier)`. These operands are chosen so the two groupings genuinely disagree.
        let (s, p, m) = (0.1_f64, 0.2_f64, 0.3_f64);
        assert_eq!(signed_notional(s, p, m), (s * p) * m);
        assert_eq!(gross_notional(s, p, m), (s.abs() * p) * m);
        assert_eq!(order_notional(s, p, m), (s.abs() * p.abs()) * m.abs());
    }

    #[test]
    fn nz_step_and_round_to_guard_together() {
        assert_eq!(nz_step(0.0), None);
        assert_eq!(nz_step(0.5), Some(0.5));
        assert_eq!(round_to(1.23, None), 1.23); // unconstrained -> identity
        assert_eq!(round_to(1.23, Some(0.0)), 1.23); // 0 step -> identity, NOT NaN
        // nz_step admits a negative; round_to's own `step > 0.0` guard neutralizes it
        assert_eq!(round_to(1.23, nz_step(-0.5)), 1.23);
        assert_eq!(round_to(2.5, Some(1.0)), 2.0); // still half-to-EVEN
    }

    #[test]
    fn a_stop_snaps_away_from_the_market_and_a_limit_toward_its_own_side() {
        let t = Some(0.01);
        assert_eq!(snap_stop(1, 1234.561, t), 1234.57, "a buy stop rounds up");
        assert_eq!(snap_stop(-1, 1234.569, t), 1234.56, "a sell stop rounds down");
        assert_eq!(snap_limit(1, 1234.569, t), 1234.56, "a buy limit rounds down");
        assert_eq!(snap_limit(-1, 1234.561, t), 1234.57, "a sell limit rounds up");
        // a level on the grid stays, either side, either kind; three ticks of 0.01 is the double 0.03
        for side in [1, -1] {
            assert_eq!(snap_stop(side, 1234.56, t), 1234.56);
            assert_eq!(snap_limit(side, 1234.56, t), 1234.56);
            assert_eq!(snap_stop(side, 0.03, t), 0.03);
        }
        // 1.1 × 100 is 110 on paper and 110.00000000000001 in f64: the guard and the cut keep a level
        // a few ulps past the grid from snapping a whole tick away
        assert_eq!(1.1 * 100.0, 110.00000000000001);
        assert_eq!(snap_stop(1, 1.1 * 100.0, t), 110.0);
        assert_eq!(snap_limit(-1, 1.1 * 100.0, t), 110.0);
    }

    #[test]
    fn the_cut_keeps_four_decimals_of_a_tick() {
        let t = Some(0.01);
        // 1e-5 of a tick over the grid is cut away: it stays on the grid
        assert_eq!(snap_stop(1, 100.0000001, t), 100.0);
        // 1e-3 of a tick over survives the cut: a buy stop moves up one tick, no more
        assert_eq!(snap_stop(1, 100.00001, t), 100.01);
        assert_eq!(snap_stop(-1, 100.00999, t), 100.0);
    }

    #[test]
    fn a_tick_that_does_not_divide_one_unit_snaps_in_the_tick_itself() {
        let five = Some(5.0);
        assert_eq!(snap_stop(1, 101.0, five), 105.0);
        assert_eq!(snap_stop(-1, 101.0, five), 100.0);
        assert_eq!(snap_limit(1, 104.0, five), 100.0);
        assert_eq!(snap_limit(-1, 100.0, five), 100.0);
        let quarter = Some(0.25);
        assert_eq!(snap_stop(1, 10.1, quarter), 10.25);
        assert_eq!(snap_limit(1, 10.1, quarter), 10.0);
    }

    #[test]
    fn no_tick_is_identity() {
        for tick in [None, Some(0.0), Some(-0.01)] {
            assert_eq!(snap_stop(1, 1234.567, tick), 1234.567);
            assert_eq!(snap_limit(-1, 1234.567, tick), 1234.567);
        }
    }

    #[test]
    fn a_position_within_its_lots_dust_is_that_many_lots() {
        assert_eq!(position_on_lot(0.3 - 0.1, Some(0.1)), 0.2, "0.19999999999999998 is 0.2");
        assert_eq!(position_on_lot(-(0.3 - 0.1), Some(0.1)), -0.2, "a short too");
        assert_eq!(position_on_lot(0.1 + 0.7, Some(0.1)), 0.8, "0.7999999999999999 is 0.8");
        assert_eq!(
            position_on_lot(0.1 + 0.2, Some(0.1)),
            0.3,
            "0.30000000000000004: dust OVER the lots"
        );
        // A 1e-8 lot (OKX spot's `lotSz`, alpaca crypto): the guard scales with the count of lots, as a price's does,
        // so dust past one ulp of the size still reads as the lots.
        assert_eq!(position_on_lot(0.3 - 0.1, Some(1e-8)), 0.2, "a 1e-8 lot, dust under");
        assert_eq!(position_on_lot(0.1 + 0.2, Some(1e-8)), 0.3, "a 1e-8 lot, dust over");
        assert_eq!(position_on_lot(-(0.1 + 0.2), Some(1e-8)), -0.3, "a 1e-8 lot, a short");
        assert_eq!(
            position_on_lot(0.2 + 1e-14, Some(1e-8)),
            0.2 + 1e-14,
            "a millionth of a 1e-8 lot is no dust"
        );
        assert_eq!(position_on_lot(18.0, Some(5.0)), 18.0, "off its lot by more than dust");
        assert_eq!(
            position_on_lot(0.19999, Some(0.1)),
            0.19999,
            "a ten-thousandth of a lot is no dust"
        );
        for lot in [None, Some(0.0), Some(-0.1)] {
            assert_eq!(position_on_lot(0.3 - 0.1, lot), 0.3 - 0.1, "{lot:?}: as it stands");
        }
    }

    /// A position on its lot floors to itself, its dust under or over the lots too, long or short (the magnitude
    /// floors, the caller keeps the sign); a position truly between two lots goes to the lot nearer flat, as a size goes
    /// down. The one guarded floor: a position's whole lots are [`floor_to_step`]'s, as a size's are.
    #[test]
    fn a_position_on_its_lot_floors_to_all_the_lots_it_holds() {
        for (position, lot, held) in [
            (0.29, 0.01, 0.29),
            (0.57, 0.01, 0.57),
            (0.3 - 0.1, 0.1, 0.2),
            (0.1 + 0.2, 0.1, 0.3),
            (0.29, 1e-8, 0.29),
            (-0.29, 0.01, -0.29),
            (-0.295, 0.01, -0.29),
            (0.295, 0.01, 0.29),
            (0.29 - 1e-6, 0.01, 0.28),
            (18.0, 5.0, 15.0),
        ] {
            let floored = floor_to_step(f64::abs(position), lot).copysign(position);
            assert_eq!(floored, held, "{position} on {lot}");
        }
        for lot in [0.0, -0.01, f64::NAN] {
            assert_eq!(floor_to_step(0.29, lot), 0.29, "{lot}: as it stands");
        }
    }

    /// **A size worked out from money floors on the GUARDED count** (decision 0346; this test was round 11's
    /// `a_size_worked_out_from_money_floors_bare`, flipped by the owner's ruling of 2026-12-22): float dust under a
    /// whole step is that step, so `0.29 * 100`, `28.999999999999996` in f64, is 29 steps (was 28) and 0.3 of money at
    /// 0.1, `2.9999999999999996` units, is 3 on a step of 1 (was 2); the cap that judges them admits the same dust
    /// ([`cap_on_step`]). A size truly between two steps still goes down.
    #[test]
    fn a_size_worked_out_from_money_floors_on_the_guarded_count() {
        assert_eq!(0.29 * 100.0, 28.999999999999996, "the product under test");
        assert_eq!(floor_to_step(0.29, 0.01), 0.29, "was 0.28: dust under 29 steps is 29 steps");
        assert_eq!(floor_to_step(0.57, 0.01), 0.57, "was 0.56: dust under 57 steps is 57 steps");
        assert_eq!(0.3 / 0.1, 2.9999999999999996, "the count under test");
        assert_eq!(floor_to_step(0.3 / 0.1, 1.0), 3.0, "was 2: dust under 3 lots is 3 lots");
        assert!(
            3.0 * 0.1 <= cap_on_step(0.3, 0.3, 0.1),
            "and the three fit the 0.3 they came from"
        );
        assert_eq!(floor_to_step(0.295, 0.01), 0.29, "between two steps");
        assert_eq!(floor_to_step(0.35, 0.1), 0.3, "between two steps");
        assert_eq!(floor_to_step(18.0, 5.0), 15.0, "off its step");
        assert_eq!(
            floor_to_step(0.29 - 1e-6, 0.01),
            0.28,
            "a ten-thousandth of a step short is no dust"
        );
        assert_eq!(floor_to_step(2.999_999_999_95, 1.0), 3.0, "within a billionth of a step");
        assert_eq!(floor_to_step(2.999_999_99, 1.0), 2.0, "a hundred-millionth of a step short");
        // a step no cap judges on: f64's own noise alone
        assert_eq!(floor_to_step_ulps(0.3 / 0.1, 1.0), 3.0, "a few ulps under 3 steps");
        assert_eq!(floor_to_step_ulps(0.29, 0.01), 0.29);
        assert_eq!(floor_to_step_ulps(2.999_999_999_95, 1.0), 2.0, "past the ulps");
        for bad in [0.0, -0.01, f64::NAN] {
            assert_eq!(floor_to_step_ulps(0.29, bad), 0.29, "{bad}: as it stands");
        }
    }

    /// **A tie is judged on the guarded count, half to even** (the owner's «(б)» of 2026-12-22, decision 0346): 0.35 on
    /// 0.1 is `3.4999999999999996` steps in f64, a tie, and goes to the even 4 (the raw count gave 3). An exact tie, a
    /// count off the half by more than the guard and a count on the grid answer as they always did.
    #[test]
    fn a_tie_is_judged_on_the_guarded_count() {
        assert_eq!(0.35 / 0.1, 3.4999999999999996, "the count under test");
        assert_eq!(
            round_to_step(0.35, 0.1),
            0.4,
            "was 0.3: dust under the half is the half, to even"
        );
        assert_eq!(round_to_step(-0.35, 0.1), -0.4, "a negative value alike");
        assert_eq!(round_to_step(0.15, 0.1), 0.2, "1.4999999999999998 steps: was 0.1");
        assert_eq!(round_to_step(1.15, 0.1), 1.2, "11.499999999999998 steps: was 1.1");
        // exact ties, and dust beside a half whose even side is the one the raw count took
        assert_eq!(round_to_step(0.25, 0.1), 0.2);
        assert_eq!(round_to_step(0.45, 0.1), 0.4);
        assert_eq!(
            round_to_step(1.005, 0.01),
            1.0,
            "100.49999999999999 steps: the even 100, as before"
        );
        assert_eq!(round_to_step(2.675, 0.01), 2.68);
        // off the half by more than the guard: nearest, as always
        assert_eq!(round_to_step(0.34, 0.1), 0.3);
        assert_eq!(round_to_step(0.36, 0.1), 0.4);
        assert_eq!(
            round_to_step(0.35 - 2e-10, 0.1),
            0.3,
            "two billionths of a step under the half"
        );
        assert_eq!(round_to_step(0.35 + 2e-10, 0.1), 0.4);
        // float dust OVER a half is that half too: 2.5000000001 steps go to the even 2 (the raw count gave 3)
        assert_eq!(round_to_step(0.25 + 1e-11, 0.1), 0.2);
        assert_eq!(
            round_to_step(0.25 + 1e-9, 0.1),
            0.3,
            "a hundred-millionth of a step over is over"
        );
        // on the grid: itself, whatever the count's size (past 5.6e14 steps the guard is no tie test)
        assert_eq!(round_to_step(0.3, 0.1), 0.3);
        assert_eq!(round_to_step(4e14 + 1.0, 1.0), 4e14 + 1.0, "an odd whole count stays");
        assert_eq!(round_to_step(1e15 + 1.0, 1.0), 1e15 + 1.0, "an odd whole count stays");
        assert!(round_to_step(f64::NAN, 0.1).is_nan());
        assert_eq!(round_to_step(f64::INFINITY, 0.1), f64::INFINITY);
        assert!(round_to_step(1.0, 0.0).is_nan(), "a zero step: the raw inf * 0");
    }

    /// A cap admits its own dust and no real step: 3 lots of 0.1 fit a 0.3 cap, a fourth does not; an infinite cap is
    /// itself, a NaN cap stays NaN, and a NaN or infinite step value or scale leaves the ulps of what is finite.
    #[test]
    fn a_cap_admits_its_float_dust_and_no_real_step() {
        let three = 0.1 + 0.1 + 0.1;
        assert_eq!(three, 0.30000000000000004, "the cost under test");
        assert!(three <= cap_on_step(0.3, 0.3, 0.1), "three lots of 0.1 fit a 0.3 cap");
        assert!(0.4 > cap_on_step(0.3, 0.3, 0.1), "a fourth lot is a real excess");
        assert!(0.3 > cap_on_step(0.2999, 0.3, 0.1), "a ten-thousandth of a step short is no dust");
        assert_eq!(cap_on_step(f64::INFINITY, f64::INFINITY, 0.1), f64::INFINITY);
        assert_eq!(cap_on_step(f64::NEG_INFINITY, f64::INFINITY, 0.1), f64::NEG_INFINITY);
        assert!(cap_on_step(f64::NAN, 0.3, 0.1).is_nan());
        let ulps = 0.3 * f64::EPSILON * 4.0;
        assert_eq!(cap_on_step(0.3, 0.3, f64::INFINITY), 0.3, "an infinite step value: no dust");
        assert_eq!(
            cap_on_step(0.3, 0.3, f64::NAN),
            0.3 + (ulps + ulps),
            "a NaN step value: the ulps"
        );
        assert_eq!(
            cap_on_step(0.3, f64::NAN, 0.1),
            0.3 + (1e-9 * 0.1 + ulps),
            "a NaN scale: the cap's"
        );
    }

    /// What is on a step is the guard's: dust either side of a whole count is on it, a millionth of a step is not.
    #[test]
    fn a_value_within_its_guard_of_a_whole_count_is_on_the_step() {
        assert_eq!(on_step(0.3 - 0.1, 0.1), Some(0.2));
        assert_eq!(on_step(0.1 + 0.2, 0.1), Some(0.3));
        assert_eq!(on_step(1_000_000.000_5, 0.001), None, "half a lot off");
        assert_eq!(on_step(1.000_001, 1.0), None, "a millionth of a step off");
        assert_eq!(on_step(0.05, 0.01), Some(0.05));
    }

    #[test]
    fn closing_side_flips_by_sign() {
        assert_eq!(closing_side(3.0), -1); // long closes with a sell
        assert_eq!(closing_side(-3.0), 1); // short closes with a buy
        assert_eq!(closing_side(0.0), 1); // flat -> +1 (matches the ported sites)
    }

    proptest::proptest! {
        /// **A round judged plain first is the guarded tie's round**, bit for bit ([`round_to_step`]'s plain test,
        /// then [`tie_on_guard`], against the guarded tie of every count): the count is any number, or a half with a
        /// few ulps or a few billionths of a step on either side (where the guard decides), on steps decimal, whole,
        /// not dividing one, and any.
        #[test]
        fn a_round_judged_plain_first_is_the_round_judged_whole(
            bare in proptest::num::f64::ANY,
            whole in -1e16f64..1e16,
            ulps in -40i32..40,
            billionths in -3.0f64..3.0,
            step in proptest::prop_oneof![
                proptest::strategy::Just(0.1),
                proptest::strategy::Just(0.01),
                proptest::strategy::Just(1e-8),
                proptest::strategy::Just(1.0),
                proptest::strategy::Just(5.0),
                proptest::strategy::Just(0.3),
                proptest::strategy::Just(0.0),
                proptest::strategy::Just(f64::NAN),
                proptest::num::f64::ANY,
                1e-9f64..1e3,
            ],
            near in 0u8..4,
        ) {
            let half = whole.trunc() + 0.5;
            let value = match near {
                0 => bare,
                1 => (half + f64::from(ulps) * half.abs() * f64::EPSILON) * step,
                2 => (half + billionths * 1e-9) * step,
                _ => whole * step,
            };
            let tie = tie_on_guard(value / step);
            let whole_tie = vike_marketdata::TickFraction::new(step).price_of(tie);
            let plain_first = round_to_step(value, step);
            proptest::prop_assert_eq!(plain_first.to_bits(), whole_tie.to_bits(), "{} on {}", value, step);
        }
    }
}
