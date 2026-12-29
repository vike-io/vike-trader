//! Funding-rate CARRY controller — the #517 controller → executor seam consuming the #521 live
//! funding feed: rank the observed venues by perp FUNDING-RATE DIFFERENTIAL net of round-trip taker
//! fees, then open a delta-neutral pair — **LONG the low/negative-funding leg, SHORT the
//! high/positive-funding leg** — collecting the differential each settlement while the legs' price
//! exposure cancels. It only DECIDES: the runtime books the funding
//! (`vike_execution::Account::apply_funding` adds `FundingEvent.amount` to the balance).
//!
//! ```toml
//! [strategy]
//! runs_on = "backtest"
//! why = """\
//!     TWO-LEG and cross-venue: needs one declared mount leg per carry venue, and \
//!     a strategy declares legs on its mount's own venue only \
//!     (`vike_model::Strategy::symbols`; the paper builder refuses a leg on another \
//!     venue)"""
//! routes = "multi_leg"
//! multi_leg_why = """\
//!     TWO-LEG and cross-venue by construction: `venues` is the per-leg venue map its carry \
//!     book is built from (≥2 venues, or there is no carry to open) and an EMPTY `symbol` is \
//!     its REAL two-leg mode, so no value of these keys is required to name the mount's own \
//!     single market. `LIVE_CAPABLE` refuses the name for the same missing mount legs"""
//!
//! [params.symbol]
//! type = "text"
//! default = ""
//! route = "symbol"
//!
//! [params.qty]
//! type = "number"
//! default = 1.0
//!
//! [params.tp]
//! type = "number"
//!
//! [params.sl]
//! type = "number"
//!
//! [params.time_limit_ms]
//! type = "integer"
//!
//! [params.trailing]
//! type = "number"
//!
//! [params.hold_periods]
//! type = "number"
//! default = 1.0
//!
//! [params.entry_threshold]
//! type = "number"
//! default = 0.0
//!
//! [params.venue]
//! type = "text"
//! default = "sim"
//! route = "venue"
//!
//! [params.cooldown_ms]
//! type = "integer"
//! default = 0
//!
//! [params.venues]
//! type = "table"
//! route = "venue_map"
//! ```
//!
//! ## Sign conventions (the funding-carry law, frozen here)
//! On every wired perp venue a POSITIVE `funding_rate` means **longs pay shorts**
//! (`amount = funding_rate × notional` flows long → short): per interval per unit notional a
//! LONG's cashflow is `−funding_rate` and a SHORT's `+funding_rate`. Long `L` + short `S` therefore
//! collects `funding_S − funding_L` (the **gross differential**), maximized and non-negative by
//! putting the LONG on the LOWER rate — exactly what [`rank_best_carry`] does.
//!
//! Each leg crosses as a taker on entry AND exit, so the round trip costs `2 × (taker_L + taker_S)`
//! ([`roundtrip_taker_cost`]). The **net edge** `hold_periods × gross − roundtrip_cost`
//! ([`net_carry_edge`]) is the ranking metric and the gate against `entry_threshold`.
//!
//! ## The [`Controller`] seam
//! [`FundingCarryController`] keeps a per-venue FUNDING BOOK for its symbol, fed by
//! [`FundingCarryController::observe_funding`] and, inside [`Controller::evaluate`], auto-observed
//! from the asked symbol's perp metrics under that symbol's venue: the newest row carrying a
//! `funding_rate` of its input `perp_metrics:VENUE:SYMBOL` (decision 0328, read through
//! `OrderBroker::perp_metrics`; [`FundingCarryController::funding_legs`] names one per leg, so a
//! backtest loads each and a live mount reads each from the datahub). When that venue is a LEG of
//! the best carry clearing `entry_threshold`, `evaluate` returns that leg's correctly-SIDED
//! [`PositionExecutorIntent`] for [`ControllerHarness`] to open as a [`vike_strategy::PositionExecutor`].
//!
//! MULTI-VENUE (WIRED): the controller's per-symbol venue routing (the `venues` key, `symbol ->
//! venue`; an unrouted symbol is the `venue` key's) puts each series of ONE mount under its own
//! venue, filling the cross-venue book. It is read off each symbol's name ONCE, the first time the
//! harness asks about the symbol's id, never per event. `symbol` EMPTY (the default)
//! ⇒ TWO-LEG delta-neutral, one executor per leg of the best carry; `symbol` SET ⇒ SINGLE-LEG (only
//! that symbol's leg; the opposite venue's price exposure stays open). The book observes every
//! venue either way. A leg is a `venues` row, or the `symbol` key under its venue when no row routes
//! it: an unrouted symbol the `symbol` key does not name has no perp metrics to read, so its venue
//! never enters the book. Backtest: a `[strategy.params.venues]` table, each leg's perp metrics in
//! the store, and `run.attach_funding` for the charges (see `crates/vike-backtest/tests/funding_carry_demo.rs`,
//! which runs this file).
//!
//! DELIBERATE LIMITATION: the COMPRESSION / FLIP close ([`should_close_carry`]) is a pure, tested
//! function but NOT wired — [`Controller::evaluate`] is invited only while a pair is FLAT, so a
//! held carry exits via its leg [`vike_model::TripleBarrier`]. Wiring it needs a controller-level
//! per-settlement hook.
//!
//! OFF / additive: nothing mounts it by default; an under-fed controller (fewer than two venues, or
//! the best net edge below threshold) emits NO intent. No Python twin.

use vike_model::{PositionControllerParams, TripleBarrier};
use vike_venues::commission_schedule_for_row;

use vike_model::params::{ParamValue, Params};
use vike_model::{InputId, OrderBroker, Strategy, SymbolId};
use vike_strategy::{Controller, ControllerHarness, PositionExecutorIntent};

/// The strategy this file runs, built from the profile's `[strategy.params]`: the controller's own
/// knobs read by [`FundingCarryController::from_params`], the harness-level one by
/// [`controller_harness`].
pub fn events<B: OrderBroker + 'static>(params: &Params) -> Box<dyn Strategy<B> + Send> {
    Box::new(controller_harness(FundingCarryController::from_params(params), params))
}

/// What each declared key RESOLVED to, in the header's order (the mount's "effective params" line).
/// An absent barrier leg reads `(unarmed)`; the `venue` fallback `sim` is a tag no venue answers to
/// and is reported for exactly that reason; a `venues` row whose value is not a string is
/// dropped by the reader, so the SURVIVING map is printed.
pub fn echo(params: &Params) -> Vec<(&'static str, String)> {
    fn number(v: f64) -> String {
        format!("{v}")
    }
    fn opt_number(v: Option<f64>) -> String {
        v.map(number).unwrap_or_else(|| "(unarmed)".to_string())
    }
    fn opt_ms(v: Option<i64>) -> String {
        v.map(|i| i.to_string()).unwrap_or_else(|| "(unarmed)".to_string())
    }
    fn venues(map: &[(String, String)]) -> String {
        if map.is_empty() {
            return "(none)".to_string();
        }
        map.iter().map(|(s, v)| format!("{s}:{v}")).collect::<Vec<_>>().join(",")
    }
    let c = FundingCarryController::from_params(params);
    let b = c.barriers();
    vec![
        (
            "symbol",
            if c.symbol().is_empty() { "(both legs)".to_string() } else { c.symbol().to_string() },
        ),
        ("qty", number(c.qty())),
        ("tp", opt_number(b.take_profit)),
        ("sl", opt_number(b.stop_loss)),
        ("time_limit_ms", opt_ms(b.time_limit_ms)),
        ("trailing", opt_number(b.trailing)),
        ("hold_periods", number(c.hold_periods())),
        ("entry_threshold", number(c.entry_threshold())),
        ("venue", c.venue.clone()),
        ("cooldown_ms", harness_cooldown_ms(params).to_string()),
        ("venues", venues(&c.venues)),
    ]
}

/// Read a [`TripleBarrier`] from a params table — every leg OPTIONAL (absent ⇒ un-armed):
/// `tp`/`sl`/`trailing` are absolute price offsets from the entry fill, `time_limit_ms` the max
/// holding duration.
fn barriers_from_params(params: &Params) -> TripleBarrier {
    TripleBarrier::new(
        params.get("tp").and_then(ParamValue::as_f64),
        params.get("sl").and_then(ParamValue::as_f64),
        params.get("time_limit_ms").and_then(ParamValue::as_integer),
        params.get("trailing").and_then(ParamValue::as_f64),
    )
}

/// Wrap a [`Controller`] in its portable [`ControllerHarness`], reading the harness-level knob (NOT
/// a controller knob) from the same params table: `cooldown_ms` (post-exit re-open spacing, default
/// `0`). The controller's OWN knobs, its venue routing included, were read by its `from_params`.
fn controller_harness<C: Controller>(controller: C, params: &Params) -> ControllerHarness<C> {
    ControllerHarness::new(controller, harness_cooldown_ms(params))
}

/// The `venue` key: the venue a symbol the `venues` table does not route trades on. ⚠ The fallback is
/// the literal `"sim"`, which on a LIVE mount is a tag no venue answers to — [`echo`] reports it for
/// exactly that reason.
fn param_venue(params: &Params) -> &str {
    params.get("venue").and_then(ParamValue::as_str).unwrap_or("sim")
}

/// Post-exit re-open spacing, default `0`. Split out of [`controller_harness`] so the mount and the
/// echo read it ONCE, in one place: two copies of a default is how an echo starts lying about a mount.
fn harness_cooldown_ms(params: &Params) -> i64 {
    params.get("cooldown_ms").and_then(ParamValue::as_integer).unwrap_or(0)
}

/// Optional per-symbol venue routing: a `[strategy.params.venues]` table (`SYMBOL = "venue"`) lets
/// this CROSS-VENUE controller observe each series under its OWN venue from ONE mount. Absent ⇒
/// every symbol routes to the `venue` key's.
///
/// ⚠ A row whose VALUE is not a string is dropped silently by the `filter_map` — a per-ROW coercion
/// no key-level type check reaches, which is why the echo prints the surviving map rather than the
/// table that was typed.
fn param_venue_map(params: &Params) -> Vec<(String, String)> {
    params
        .get("venues")
        .and_then(ParamValue::as_table)
        .map(|t| {
            t.iter()
                .filter_map(|(symbol, v)| v.as_str().map(|ven| (symbol.clone(), ven.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// One venue's funding observation for one perp symbol — a [`rank_best_carry`] input row. Both
/// rates are per-notional FRACTIONS (`0.0001` = 1 bp); `taker_fee` is `≥ 0`.
#[derive(Debug, Clone, PartialEq)]
pub struct FundingQuote {
    pub venue: String,
    /// Latest funding rate (signed fraction of notional per funding interval).
    pub funding_rate: f64,
    /// Taker fee (fraction of notional per crossing).
    pub taker_fee: f64,
}

impl FundingQuote {
    pub fn new(venue: impl Into<String>, funding_rate: f64, taker_fee: f64) -> Self {
        FundingQuote { venue: venue.into(), funding_rate, taker_fee }
    }
}

/// A ranked carry: LONG `long_venue` (lower funding), SHORT `short_venue` (higher).
/// `gross_differential` (`≥ 0`) is the per-interval funding collected, `roundtrip_cost` the
/// one-time taker cost of BOTH legs, `net_edge` the scored metric ([`net_carry_edge`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RankedCarry {
    pub long_venue: String,
    pub short_venue: String,
    pub gross_differential: f64,
    pub roundtrip_cost: f64,
    pub net_edge: f64,
}

/// Round-trip taker cost of a two-leg carry (per-notional fraction): each leg crosses as a taker on
/// BOTH entry and exit, so the pair pays `2 × (long_taker + short_taker)`.
#[inline]
pub fn roundtrip_taker_cost(long_taker: f64, short_taker: f64) -> f64 {
    2.0 * (long_taker + short_taker)
}

/// The net edge of holding a carry `hold_periods` funding intervals:
/// `hold_periods × gross_differential − roundtrip_cost`. `1.0` is the conservative single-period
/// breakeven (ONE interval must clear the whole round trip).
#[inline]
pub fn net_carry_edge(gross_differential: f64, roundtrip_cost: f64, hold_periods: f64) -> f64 {
    hold_periods * gross_differential - roundtrip_cost
}

/// The best venue PAIR by [`net_carry_edge`] over `hold_periods`, oriented LONG = lower funding;
/// `None` below two venues. EVERY pair is scored because fees are per-venue: the max-GROSS pair is
/// not always the max-NET one. Ties keep the FIRST (insertion-order) candidate — replay-stable.
pub fn rank_best_carry(quotes: &[FundingQuote], hold_periods: f64) -> Option<RankedCarry> {
    let mut best: Option<RankedCarry> = None;
    for (i, a) in quotes.iter().enumerate() {
        for b in &quotes[i + 1..] {
            // Orient: LONG the lower funding, SHORT the higher (gross_differential ≥ 0). A tie
            // orients `a` (the earlier-observed venue) as the long leg — deterministic.
            let (long, short) = if a.funding_rate <= b.funding_rate { (a, b) } else { (b, a) };
            let gross = short.funding_rate - long.funding_rate;
            let cost = roundtrip_taker_cost(long.taker_fee, short.taker_fee);
            let cand = RankedCarry {
                long_venue: long.venue.clone(),
                short_venue: short.venue.clone(),
                gross_differential: gross,
                roundtrip_cost: cost,
                net_edge: net_carry_edge(gross, cost, hold_periods),
            };
            // Strictly-greater replaces, so an equal-edge later pair does NOT displace the first.
            let keep = matches!(&best, Some(current) if current.net_edge >= cand.net_edge);
            if !keep {
                best = Some(cand);
            }
        }
    }
    best
}

/// [`rank_best_carry`] filtered by `net_edge ≥ entry_threshold`; `None` = nothing worth opening.
/// A threshold of `0.0` opens any pair whose differential over `hold_periods` beats its round trip.
pub fn best_carry_to_open(
    quotes: &[FundingQuote],
    hold_periods: f64,
    entry_threshold: f64,
) -> Option<RankedCarry> {
    rank_best_carry(quotes, hold_periods).filter(|c| c.net_edge >= entry_threshold)
}

/// The position side `venue` should take in `carry`: `+1` (LONG) if it is the long leg, `−1` (SHORT)
/// if the short leg, `None` if `venue` is neither leg.
#[inline]
pub fn carry_leg_side(carry: &RankedCarry, venue: &str) -> Option<i32> {
    if carry.long_venue == venue {
        Some(1)
    } else if carry.short_venue == venue {
        Some(-1)
    } else {
        None
    }
}

/// Why a held funding carry should be CLOSED (the reasons [`should_close_carry`] returns).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarryCloseReason {
    /// The funding differential REVERSED (`current_differential < 0`): the pair now PAYS to hold, so
    /// flatten immediately. The protective, most-urgent signal (checked first).
    Flipped,
    /// The accrued funding PnL reached the profit target.
    ProfitTarget,
    /// The differential COMPRESSED to/below the exit threshold (edge gone, still non-negative).
    Compressed,
}

/// Whether to CLOSE a held carry given its CURRENT differential (`short_funding − long_funding`),
/// the compression `exit_threshold`, `accrued_pnl` and an optional `profit_target`; `None` = hold.
///
/// Precedence is protective first (as [`vike_model::evaluate_barriers`]' stop-before-target):
/// **Flipped → ProfitTarget → Compressed**. A flip is defined by SIGN alone, so the compression
/// check (which a negative differential also satisfies) never masks it.
pub fn should_close_carry(
    current_differential: f64,
    exit_threshold: f64,
    accrued_pnl: f64,
    profit_target: Option<f64>,
) -> Option<CarryCloseReason> {
    if current_differential < 0.0 {
        return Some(CarryCloseReason::Flipped);
    }
    if let Some(target) = profit_target
        && accrued_pnl >= target
    {
        return Some(CarryCloseReason::ProfitTarget);
    }
    if current_differential <= exit_threshold {
        return Some(CarryCloseReason::Compressed);
    }
    None
}

/// The delta-neutral funding-carry [`Controller`] (module doc: the carry law, the seam, the
/// unwired early close). Mount it like any [`Controller`], e.g. `ControllerHarness::new(
/// FundingCarryController::new("BTCUSDT", 1.0, barriers).with_venues("binance", Vec::new()), 0)`;
/// it is `Send`. Feed cross-venue funding via [`observe_funding`](Self::observe_funding).
#[derive(Debug, Clone)]
pub struct FundingCarryController {
    /// The perp symbol this carry trades on every venue (single-symbol; the carry is cross-VENUE).
    symbol: String,
    /// The venue a symbol [`venues`](Self::venues) does not route trades on (the `venue` key).
    venue: String,
    /// Per-symbol venue routing (`symbol -> venue`, the `venues` key), insertion order. EMPTY ⇒ every
    /// symbol is [`venue`](Self::venue)'s, so the book never holds two venues and nothing opens.
    venues: Vec<(String, String)>,
    /// What each asked symbol is to this carry, by [`SymbolId::index`]: read off its name the first
    /// time the harness asks about it, then kept, so no event matches a name.
    legs: Vec<Option<CarryLeg>>,
    /// Size (units) each leg's [`PositionExecutorIntent`] carries.
    qty: f64,
    /// Funding intervals the entry economics amortize the round trip over (default `1.0`). NOT in
    /// the [`PositionControllerParams`] bag, so [`apply_params`](Controller::apply_params) leaves it alone.
    hold_periods: f64,
    /// Minimum net carry edge to OPEN. Default `0.0`. Hot-swapped from
    /// [`PositionControllerParams::threshold`].
    entry_threshold: f64,
    /// The triple barrier guarding each opened leg (its protective stop / time-limit exit).
    barriers: TripleBarrier,
    /// Latest funding rate per venue for `symbol`, in INSERTION order (linear scan, no map:
    /// replay-stable), each with its venue's TAKER fee, read once when the venue is first seen
    /// ([`commission_taker_perpetual`]). STATE, not a tunable: [`apply_params`](Controller::apply_params) keeps it.
    funding_book: Vec<FundingQuote>,
}

impl FundingCarryController {
    /// A carry controller on `symbol`, `qty` per leg, each leg guarded by `barriers`. Defaults:
    /// `hold_periods = 1.0`, `entry_threshold = 0.0`, an empty book (opens NOTHING below two
    /// venues).
    pub fn new(symbol: impl Into<String>, qty: f64, barriers: TripleBarrier) -> Self {
        FundingCarryController {
            symbol: symbol.into(),
            venue: "sim".to_string(),
            venues: Vec::new(),
            legs: Vec::new(),
            qty,
            hold_periods: 1.0,
            entry_threshold: 0.0,
            barriers,
            funding_book: Vec::new(),
        }
    }

    /// Read a harness/registry params table (`BuyHold::from_params` reader convention): `symbol`
    /// (default `""`), `qty` (default `1.0`), the barrier keys of `barriers_from_params`, the venue
    /// routing (`venue`, `venues`), and `hold_periods` / `entry_threshold` (else the
    /// [`new`](Self::new) defaults). The registry wraps it in a [`ControllerHarness`] to make it a
    /// `Strategy`.
    pub fn from_params(params: &Params) -> Self {
        let f = |k: &str| params.get(k).and_then(ParamValue::as_f64);
        let symbol = params.get("symbol").and_then(ParamValue::as_str).unwrap_or("").to_string();
        let qty = f("qty").unwrap_or(1.0);
        let mut c = FundingCarryController::new(symbol, qty, barriers_from_params(params))
            .with_venues(param_venue(params), param_venue_map(params));
        if let Some(h) = f("hold_periods") {
            c = c.with_hold_periods(h);
        }
        if let Some(t) = f("entry_threshold") {
            c = c.with_entry_threshold(t);
        }
        c
    }

    /// Override the holding horizon (funding intervals) the round trip is amortized over.
    pub fn with_hold_periods(mut self, hold_periods: f64) -> Self {
        self.hold_periods = hold_periods;
        self
    }

    /// Override the minimum net carry edge to open.
    pub fn with_entry_threshold(mut self, entry_threshold: f64) -> Self {
        self.entry_threshold = entry_threshold;
        self
    }

    /// Route symbols to venues: `venues` (`symbol -> venue`) names a symbol's venue, `venue` every
    /// other symbol's. Before the first [`evaluate`](Controller::evaluate): a symbol already asked
    /// about keeps the venue it was read with.
    pub fn with_venues(mut self, venue: impl Into<String>, venues: Vec<(String, String)>) -> Self {
        self.venue = venue.into();
        self.venues = venues;
        self
    }

    /// Record `venue`'s latest funding rate: a first-seen venue is appended, a re-observe
    /// overwrites its slot in place (deterministic order).
    pub fn observe_funding(&mut self, venue: &str, funding_rate: f64) {
        observe(&mut self.funding_book, venue, funding_rate);
    }

    /// The legs whose perp metrics this carry reads, `(symbol, venue)` in input order (place `k` is the `k`-th,
    /// [`Controller::inputs`]): every `venues` row, then the `symbol` key under the `venue` key when no row routes it.
    pub fn funding_legs(&self) -> Vec<(String, String)> {
        let mut legs = self.venues.clone();
        if !self.symbol.is_empty() && !legs.iter().any(|(s, _)| *s == self.symbol) {
            legs.push((self.symbol.clone(), self.venue.clone()));
        }
        legs
    }

    /// The best carry to open now over the observed book ([`best_carry_to_open`]), or `None`.
    pub fn best_carry(&self) -> Option<RankedCarry> {
        best_carry_to_open(&self.funding_book, self.hold_periods, self.entry_threshold)
    }

    /// The traded symbol.
    pub fn symbol(&self) -> &str {
        &self.symbol
    }
    /// The per-leg size.
    pub fn qty(&self) -> f64 {
        self.qty
    }
    /// The assumed holding horizon (funding intervals).
    pub fn hold_periods(&self) -> f64 {
        self.hold_periods
    }
    /// The minimum net carry edge to open.
    pub fn entry_threshold(&self) -> f64 {
        self.entry_threshold
    }
    /// The per-leg triple barrier.
    pub fn barriers(&self) -> TripleBarrier {
        self.barriers
    }
}

impl Controller for FundingCarryController {
    /// When the asked symbol's venue is a LEG of the best carry clearing the entry gate, that leg's
    /// correctly-sided market [`PositionExecutorIntent`]. `None` otherwise: a foreign symbol, fewer than
    /// two venues, the best edge below threshold, or the venue not in the winning pair.
    fn evaluate<B: OrderBroker>(
        &mut self,
        broker: &B,
        symbol: SymbolId,
    ) -> Option<PositionExecutorIntent> {
        let i = symbol.index();
        if self.legs.len() <= i {
            self.legs.resize_with(i + 1, || None);
        }
        if self.legs[i].is_none() {
            let name = broker.symbol_name(symbol);
            let venue = self.venues.iter().find(|(s, _)| s == name).map_or(&self.venue, |(_, v)| v);
            // its perp metrics' place among the inputs, read off its name once (none for an unrouted, unnamed symbol)
            let input = (self.funding_legs().iter())
                .position(|(s, v)| s == name && v == venue)
                .map(InputId::nth);
            // Symbol gate (module doc, MULTI-VENUE): SET ⇒ single-leg on that symbol, EMPTY ⇒ two-leg.
            // It gates OPENING only, never the book.
            let opens = self.symbol.is_empty() || name == self.symbol;
            self.legs[i] = Some(CarryLeg { venue: venue.clone(), opens, input });
        }
        let leg = self.legs[i].as_ref()?;
        // Auto-observe the asked venue's funding FIRST, for ANY symbol: the cross-venue book needs
        // every venue's series, including ones this controller never opens on. The newest settlement seen.
        let rows = leg.input.map_or(&[][..], |input| broker.perp_metrics(input));
        if let Some(f) = rows.iter().rev().find_map(|row| row.funding_rate) {
            observe(&mut self.funding_book, &leg.venue, f);
        }
        if !leg.opens {
            return None;
        }
        let carry = self.best_carry()?;
        let venue = self.legs[i].as_ref().map(|leg| leg.venue.as_str())?;
        let side = carry_leg_side(&carry, venue)?; // None ⇒ the venue is not a leg of the best carry
        Some(PositionExecutorIntent::market(symbol, side, self.qty, self.barriers))
    }

    /// Hot-swap from a live re-tune: `qty`, `barriers`, and [`PositionControllerParams::threshold`] as
    /// `entry_threshold` (the generic decision-knob slot, as `MomentumController` reads it).
    /// `cooldown_ms` is the HARNESS's; `hold_periods` and the `funding_book` STATE are preserved.
    /// Future opens only.
    fn apply_params(&mut self, params: &PositionControllerParams) {
        self.qty = params.qty;
        self.barriers = params.barriers;
        self.entry_threshold = params.threshold;
    }

    /// Each leg's perp metrics ([`FundingCarryController::funding_legs`]): `perp_metrics:VENUE:SYMBOL`, place for place.
    fn inputs(&self) -> Vec<String> {
        self.funding_legs()
            .iter()
            .map(|(symbol, venue)| format!("perp_metrics:{venue}:{symbol}"))
            .collect()
    }
}

/// What one symbol of the universe is to a [`FundingCarryController`]: its venue and whether the symbol
/// gate lets it open.
#[derive(Debug, Clone)]
struct CarryLeg {
    venue: String,
    opens: bool,
    /// Its perp metrics' place among the inputs ([`FundingCarryController::funding_legs`]); `None` reads none.
    input: Option<InputId>,
}

/// [`FundingCarryController::observe_funding`] on the book alone, so `evaluate` can hold its leg.
fn observe(book: &mut Vec<FundingQuote>, venue: &str, funding_rate: f64) {
    if let Some(slot) = book.iter_mut().find(|quote| quote.venue == venue) {
        slot.funding_rate = funding_rate;
    } else {
        book.push(FundingQuote::new(venue, funding_rate, commission_taker_perpetual(venue)));
    }
}

/// **`venue`'s TAKER commission on a linear perpetual**, from the venue's commission table by the ROW law
/// ([`vike_venues::commission_schedule_for_row`]): a carry trades perpetuals only (it reads funding), so this
/// file STATES its leg's class as a row and reads no symbol's name. A word that names no venue is charged nothing.
///
/// ⚠ An ESTIMATE of the carry's cost, never a charge, and it errs BOTH ways:
/// - **High** on aster's cheaper classes (a USD1-settled or a stock perpetual): only a symbol's KEPT row states
///   them, and a strategy file holds no kept list, so such a leg is estimated at the plain perpetual's rate and
///   fewer carries open.
/// - **Lower than before** on a symbol named without `.P`: while the name was read it was estimated at its venue's
///   PAIR row (binance and bybit: 10 bps a side, a 40 bps round trip) and now at the perpetual's (5 and 5.5 bps:
///   21 bps), so MORE carries open on such a name than did.
/// - It is the venue's TABLE either way: the run's own `commission` is not read here (the one grammar that reads
///   it, `vike_fills::costs::costs_of`, lives in no crate a strategy file may name), so a run that states a
///   commission, or charges none, is charged other than this estimate.
fn commission_taker_perpetual(venue: &str) -> f64 {
    let Some(venue) = vike_model::Venue::from_word(venue) else { return 0.0 };
    let perpetual = vike_model::Contract::Perp(vike_model::ContractPerp {
        margining: vike_model::Margining::Linear,
        settle: vike_model::Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    let row = vike_model::Instrument::new(venue, "", "", "", perpetual);
    commission_schedule_for_row(&row).maker_taker_rates().1
}

// Copied from `crates/vike-strategy/src/strategies/funding_carry_tests.rs`. Run by `crates/vike-strategy-lab`
// (`cargo test -p vike-strategy-lab`); a build of this file compiles no test.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{OrderBrokerRecording, untagged_limits, untagged_markets};
    use vike_marketdata::{Bar, PerpMetric};
    use vike_model::Strategy;
    use vike_model::strategy::OrderBrokerMock;
    use vike_strategy::PositionExecutorEntryKind;

    /// A broker trading `BTCUSDT` as its own symbol ([`SymbolId::OWN`]) at 30,000.
    fn btc() -> OrderBrokerMock {
        OrderBrokerMock { price: 30_000.0, symbols: vec!["BTCUSDT".into()], ..Default::default() }
    }

    // ---- pure helpers ----

    fn q(venue: &str, funding_rate: f64, taker_fee: f64) -> FundingQuote {
        FundingQuote::new(venue, funding_rate, taker_fee)
    }

    fn bar(ts: i64, symbol: &str, close: f64) -> Bar {
        Bar {
            timestamp: ts,
            open: close,
            high: close,
            low: close,
            close,
            volume: 0.0,
            symbol: Some(symbol.into()),
        }
    }

    // ============================================================================================
    // Pure decision core — round-trip cost, net edge, ranking, direction, exit
    // ============================================================================================

    #[test]
    fn roundtrip_cost_sums_both_legs_twice() {
        // each leg crosses twice (entry + exit) → 2 × (long_taker + short_taker)
        assert_eq!(roundtrip_taker_cost(0.001, 0.0005), 2.0 * (0.001 + 0.0005));
        assert_eq!(roundtrip_taker_cost(0.0, 0.0), 0.0);
    }

    #[test]
    fn net_edge_amortizes_cost_over_periods() {
        // hold_periods scales the funding collected; the cost is one-time.
        assert_eq!(net_carry_edge(0.001, 0.002, 1.0), 1.0 * 0.001 - 0.002);
        assert_eq!(net_carry_edge(0.001, 0.002, 8.0), 8.0 * 0.001 - 0.002);
        // a single-period differential below the round-trip cost is NEGATIVE (conservative default).
        assert!(net_carry_edge(0.0008, 0.0031, 1.0) < 0.0);
        // holding longer flips the same pair positive.
        assert!(net_carry_edge(0.0008, 0.0031, 10.0) > 0.0);
    }

    #[test]
    fn rank_none_below_two_venues() {
        assert_eq!(rank_best_carry(&[], 1.0), None);
        assert_eq!(rank_best_carry(&[q("binance", 0.001, 0.0005)], 1.0), None);
    }

    #[test]
    fn rank_longs_the_low_shorts_the_high() {
        // binance funding +0.0001, bybit +0.0006 → long binance (low), short bybit (high).
        let quotes = [q("binance", 0.0001, 0.0), q("bybit", 0.0006, 0.0)];
        let c = rank_best_carry(&quotes, 1.0).unwrap();
        assert_eq!(c.long_venue, "binance");
        assert_eq!(c.short_venue, "bybit");
        assert_eq!(c.gross_differential, 0.0006 - 0.0001);
        assert_eq!(c.roundtrip_cost, 0.0);
        assert_eq!(c.net_edge, 0.0006 - 0.0001);
    }

    #[test]
    fn rank_orients_regardless_of_observation_order() {
        // the HIGH-funding venue observed FIRST must still become the short leg.
        let quotes = [q("bybit", 0.0006, 0.0), q("binance", 0.0001, 0.0)];
        let c = rank_best_carry(&quotes, 1.0).unwrap();
        assert_eq!(c.long_venue, "binance", "lower funding is always the long leg");
        assert_eq!(c.short_venue, "bybit", "higher funding is always the short leg");
        assert_eq!(c.gross_differential, 0.0006 - 0.0001);
    }

    #[test]
    fn rank_handles_negative_funding_long_leg() {
        // negative-funding leg (shorts pay longs) is the natural long leg; differential widens.
        let quotes = [q("binance", -0.0002, 0.0), q("bybit", 0.0006, 0.0)];
        let c = rank_best_carry(&quotes, 1.0).unwrap();
        assert_eq!(c.long_venue, "binance");
        assert_eq!(c.short_venue, "bybit");
        assert_eq!(c.gross_differential, 0.0006 - (-0.0002));
    }

    #[test]
    fn rank_picks_max_net_edge_not_max_gross() {
        // A (0.0), B (0.010), C (0.011) funding; C is a HIGH-fee venue.
        //   A-B: gross 0.010, cost 0                 → net 0.010   (best NET)
        //   A-C: gross 0.011, cost 2*0.010 = 0.020   → net -0.009  (best GROSS, worst net)
        //   B-C: gross 0.001, cost 0.020             → net -0.019
        // So the ranking must prefer A-B (max net) over A-C (max gross) — fees change the winner.
        let quotes = [q("A", 0.0, 0.0), q("B", 0.010, 0.0), q("C", 0.011, 0.010)];
        let c = rank_best_carry(&quotes, 1.0).unwrap();
        assert_eq!((c.long_venue.as_str(), c.short_venue.as_str()), ("A", "B"));
        assert!((c.net_edge - 0.010).abs() < 1e-12, "net edge {}", c.net_edge);
    }

    #[test]
    fn rank_tie_breaks_on_first_pair() {
        // funding [0.0, 0.005, 0.0, 0.005], zero fees: SEVERAL pairs share the maximal net edge
        // 0.005 (A-B, A-D, C-B, C-D). The FIRST-scanned (A-B, i=0/j=1) must win — strictly-greater
        // replacement means a later equal-edge pair never displaces it.
        let quotes = [q("A", 0.0, 0.0), q("B", 0.005, 0.0), q("C", 0.0, 0.0), q("D", 0.005, 0.0)];
        let c = rank_best_carry(&quotes, 1.0).unwrap();
        assert_eq!((c.long_venue.as_str(), c.short_venue.as_str()), ("A", "B"));
    }

    #[test]
    fn best_carry_to_open_gates_on_threshold() {
        // funding 0.0 vs 0.01, zero taker fees → net edge is EXACTLY 0.01 (1.0*(0.01-0.0) - 0.0),
        // so the boundary compare is bit-exact (no subtraction rounding at the threshold).
        let quotes = [q("binance", 0.0, 0.0), q("bybit", 0.01, 0.0)];
        // below threshold → declined
        assert_eq!(best_carry_to_open(&quotes, 1.0, 0.02), None);
        // exactly at threshold → opened
        assert!(best_carry_to_open(&quotes, 1.0, 0.01).is_some());
        // default zero threshold → opened
        assert!(best_carry_to_open(&quotes, 1.0, 0.0).is_some());
    }

    #[test]
    fn carry_leg_side_maps_venue_to_direction() {
        let c = RankedCarry {
            long_venue: "binance".into(),
            short_venue: "bybit".into(),
            gross_differential: 0.0005,
            roundtrip_cost: 0.0,
            net_edge: 0.0005,
        };
        assert_eq!(carry_leg_side(&c, "binance"), Some(1), "long leg is +1");
        assert_eq!(carry_leg_side(&c, "bybit"), Some(-1), "short leg is -1");
        assert_eq!(carry_leg_side(&c, "okx"), None, "a non-leg venue declines");
    }

    #[test]
    fn close_holds_while_edge_intact() {
        // differential still wide, no target hit → hold.
        assert_eq!(should_close_carry(0.0006, 0.0001, 0.0, Some(100.0)), None);
    }

    #[test]
    fn close_on_compression() {
        // differential compressed to/below the exit threshold (still non-negative) → Compressed.
        assert_eq!(
            should_close_carry(0.0001, 0.0001, 0.0, None),
            Some(CarryCloseReason::Compressed)
        );
        assert_eq!(
            should_close_carry(0.00005, 0.0001, 0.0, None),
            Some(CarryCloseReason::Compressed)
        );
    }

    #[test]
    fn close_on_flip_takes_precedence_over_compression_and_target() {
        // negative differential = the pair now PAYS → Flipped, even though a compression check and
        // an already-hit profit target would ALSO fire (Flipped is checked first).
        assert_eq!(
            should_close_carry(-0.0001, 0.0005, 999.0, Some(1.0)),
            Some(CarryCloseReason::Flipped)
        );
    }

    #[test]
    fn close_on_profit_target_before_compression() {
        // edge still intact (above exit threshold) but the accrued PnL reached the target → close.
        assert_eq!(
            should_close_carry(0.0006, 0.0001, 100.0, Some(100.0)),
            Some(CarryCloseReason::ProfitTarget)
        );
        // below target with the edge intact → hold.
        assert_eq!(should_close_carry(0.0006, 0.0001, 99.0, Some(100.0)), None);
    }

    // ============================================================================================
    // Controller over the funding book (taker fees pulled from the fee registry)
    // ============================================================================================

    /// A large-differential carry that clears real binance/bybit taker fees in ONE period:
    /// binance funding −0.001 (long leg), bybit +0.005 (short leg).
    ///   gross = 0.005 − (−0.001) = 0.006
    ///   cost  = 2 × (binance taker 0.0005 + bybit taker 0.00055) = 0.0021
    ///   net(1 period) = 0.006 − 0.0021 = 0.0039 > 0  → opens at the default zero threshold.
    /// A carry's legs are perpetuals whatever the symbol is named, so each leg pays its venue's perpetual taker.
    fn loaded_controller() -> FundingCarryController {
        let mut c = FundingCarryController::new(
            "BTCUSDT",
            1.0,
            TripleBarrier::new(None, Some(50.0), Some(28_800_000), None),
        );
        c.observe_funding("binance", -0.001);
        c.observe_funding("bybit", 0.005);
        c
    }

    #[test]
    fn controller_builds_quotes_with_registry_taker_fees() {
        let c = loaded_controller();
        let best = c.best_carry().expect("a profitable carry");
        assert_eq!(best.long_venue, "binance", "negative-funding binance is the long leg");
        assert_eq!(best.short_venue, "bybit", "positive-funding bybit is the short leg");
        assert_eq!(best.gross_differential, 0.005 - (-0.001));
        // real registry taker fees of each venue's PERPETUAL row (a carry's legs are perpetuals, whatever the
        // symbol is named): binance 5 bps, bybit 5.5 bps → 2*(0.0005 + 0.00055). The rates come from
        // `bps/10_000.0` divisions, so compare within an ulp-tolerant epsilon.
        assert!((best.roundtrip_cost - 2.0 * (0.0005 + 0.00055)).abs() < 1e-15);
        assert!(best.net_edge > 0.0);
    }

    /// The taker fee is each venue's PERPETUAL row of the commission table ([`commission_taker_perpetual`]): a
    /// perp carry (`BTCUSDT.P`) pays binance's USDⓈ-M taker, 5 bps, where the bare venue it keyed before
    /// priced the leg at binance SPOT's 10, and bybit's 5.5 bps perp taker. No name is read for it.
    #[test]
    fn a_perp_carry_prices_each_venue_at_its_lane() {
        let mut c = FundingCarryController::new(
            "BTCUSDT.P",
            1.0,
            TripleBarrier::new(None, Some(50.0), Some(28_800_000), None),
        );
        c.observe_funding("binance", -0.001);
        c.observe_funding("bybit", 0.005);
        let best = c.best_carry().expect("a profitable carry");
        assert!(
            (best.roundtrip_cost - 2.0 * (0.0005 + 0.00055)).abs() < 1e-15,
            "binance perp 5 bps + bybit 5.5 bps, both legs twice: {}",
            best.roundtrip_cost
        );
    }

    #[test]
    fn controller_opens_the_long_leg_on_the_low_funding_venue() {
        let mut c = loaded_controller().with_venues("binance", Vec::new());
        let b = btc(); // book-less → observe_funding only
        // asked about a binance symbol (the low-funding leg) → LONG intent at the configured size.
        let intent = Controller::evaluate(&mut c, &b, SymbolId::OWN).expect("opens the leg");
        assert_eq!(intent.symbol, SymbolId::OWN);
        assert_eq!(intent.side, 1, "long the low-funding leg");
        assert_eq!(intent.qty, 1.0);
        assert_eq!(intent.entry, PositionExecutorEntryKind::Market);
        assert_eq!(intent.barriers.stop_loss, Some(50.0));
    }

    #[test]
    fn controller_opens_the_short_leg_on_the_high_funding_venue() {
        let mut c = loaded_controller().with_venues("bybit", Vec::new());
        // asked about a bybit symbol (the high-funding leg) → SHORT intent.
        let intent = Controller::evaluate(&mut c, &btc(), SymbolId::OWN).expect("opens the leg");
        assert_eq!(intent.side, -1, "short the high-funding leg");
    }

    /// The `venues` table routes a symbol by its name, read once per id: the second symbol of the
    /// universe trades on bybit while the first stays on the default venue.
    #[test]
    fn controller_routes_each_symbol_to_its_venue() {
        let routes = vec![("BTCBYB".to_string(), "bybit".to_string())];
        let mut c = FundingCarryController::new("", 1.0, TripleBarrier::none())
            .with_venues("binance", routes);
        c.observe_funding("binance", -0.05); // a differential far past any taker fee
        c.observe_funding("bybit", 0.05);
        let b = OrderBrokerMock { symbols: vec!["BTCBIN".into(), "BTCBYB".into()], ..btc() };
        let bybit = b.symbol("BTCBYB").unwrap();
        assert_eq!(Controller::evaluate(&mut c, &b, SymbolId::OWN).map(|i| i.side), Some(1));
        assert_eq!(
            Controller::evaluate(&mut c, &b, bybit).map(|i| (i.symbol, i.side)),
            Some((bybit, -1))
        );
    }

    #[test]
    fn controller_declines_a_venue_outside_the_winning_pair() {
        let mut c = loaded_controller();
        c.observe_funding("okx", 0.002); // a third venue, not a leg of the best (binance/bybit) pair
        let b = btc();
        let on = |venue: &str| c.clone().with_venues(venue, Vec::new());
        // okx sits between the extremes → not in the winning pair → declines.
        assert_eq!(Controller::evaluate(&mut on("okx"), &b, SymbolId::OWN), None);
        // and the winning legs still open.
        assert!(Controller::evaluate(&mut on("binance"), &b, SymbolId::OWN).is_some());
        assert!(Controller::evaluate(&mut on("bybit"), &b, SymbolId::OWN).is_some());
    }

    #[test]
    fn controller_declines_a_foreign_symbol() {
        let mut c = loaded_controller().with_venues("binance", Vec::new());
        let b = OrderBrokerMock { symbols: vec!["BTCUSDT".into(), "ETHUSDT".into()], ..btc() };
        let eth = b.symbol("ETHUSDT").unwrap();
        assert_eq!(Controller::evaluate(&mut c, &b, eth), None);
    }

    #[test]
    fn controller_declines_when_differential_below_fees() {
        // a thin differential that does NOT clear the round-trip taker cost in one period.
        let mut c = FundingCarryController::new("BTCUSDT", 1.0, TripleBarrier::none())
            .with_venues("binance", Vec::new());
        c.observe_funding("binance", 0.0001);
        c.observe_funding("bybit", 0.0003); // gross 0.0002 ≪ cost 0.0031 → net < 0
        let b = btc();
        assert_eq!(c.best_carry(), None, "net edge below zero threshold → no carry");
        assert_eq!(Controller::evaluate(&mut c, &b, SymbolId::OWN), None);
    }

    #[test]
    fn controller_auto_observes_the_asked_venue_from_its_perp_metrics() {
        // A broker whose perp-metrics input holds a settlement auto-populates the asked venue's book slot,
        // so a single explicit observe of the OTHER venue is enough to form a pair.
        let mut c = FundingCarryController::new("BTCUSDT", 1.0, TripleBarrier::none())
            .with_venues("binance", Vec::new());
        assert_eq!(Controller::inputs(&c), vec!["perp_metrics:binance:BTCUSDT".to_string()]);
        c.observe_funding("bybit", 0.005); // the other leg, explicit
        // binance's settlement, then a newer row carrying open interest alone (no settlement)
        let rows = vec![
            PerpMetric { ts: 1, funding_rate: Some(-0.001), ..PerpMetric::default() },
            PerpMetric { ts: 2, open_interest: Some(9.0), ..PerpMetric::default() },
        ];
        let symbols = vec!["BTCUSDT".to_string()];
        let b = OrderBrokerRecording {
            price: 30_000.0,
            perp_metrics: vec![rows],
            symbols,
            ..Default::default()
        };
        // evaluate for binance auto-observes -0.001 from its input, forming the binance/bybit pair.
        let intent = Controller::evaluate(&mut c, &b, SymbolId::OWN).expect("pair formed");
        assert_eq!(intent.side, 1, "binance long via its perp-metrics funding");
    }

    #[test]
    fn each_leg_reads_its_own_perp_metrics() {
        // a `venues` row per leg, then the `symbol` key under the `venue` key when no row routes it
        let venues = vec![("F1".to_string(), "binance".to_string())];
        let c = FundingCarryController::new("F2", 1.0, TripleBarrier::none())
            .with_venues("okx", venues);
        assert_eq!(
            Controller::inputs(&c),
            vec!["perp_metrics:binance:F1".to_string(), "perp_metrics:okx:F2".to_string()]
        );
        let routed = vec![("F2".to_string(), "okx".to_string())];
        let named = FundingCarryController::new("F2", 1.0, TripleBarrier::none())
            .with_venues("bybit", routed);
        assert_eq!(
            Controller::inputs(&named),
            vec!["perp_metrics:okx:F2".to_string()],
            "a routed symbol once"
        );
        assert!(
            Controller::inputs(&FundingCarryController::from_params(&Params::new())).is_empty()
        );
    }

    #[test]
    fn apply_params_hot_swaps_quantity_barriers_threshold_and_preserves_state() {
        let mut c = loaded_controller();
        assert_eq!(c.qty(), 1.0);
        assert_eq!(c.entry_threshold(), 0.0);
        assert_eq!(c.hold_periods(), 1.0, "starts at the default hold horizon");

        let p = PositionControllerParams::new(
            5_000,                                            // cooldown — the HARNESS's, ignored here
            3.0,                                              // qty 1 → 3
            TripleBarrier::new(Some(20.0), None, None, None), // barriers re-armed
            0.01,                                             // threshold → entry_threshold
        );
        Controller::apply_params(&mut c, &p);

        assert_eq!(c.qty(), 3.0, "size hot-swapped");
        assert_eq!(
            c.entry_threshold(),
            0.01,
            "entry threshold hot-swapped from PositionControllerParams"
        );
        assert_eq!(c.barriers().take_profit, Some(20.0), "barriers hot-swapped");
        assert_eq!(c.hold_periods(), 1.0, "hold_periods (not in the bag) preserved");
        // the funding book (evolving STATE) is preserved, so the pair still ranks.
        assert!(c.best_carry().is_none(), "0.006 gross now below the new 0.01 threshold");
        // widen the differential enough to clear the new threshold → still ranks binance/bybit.
        c.observe_funding("bybit", 0.02);
        let best = c.best_carry().expect("clears the new threshold");
        assert_eq!(best.long_venue, "binance");
    }

    // ============================================================================================
    // Harness integration + OFF/default (byte-identical when off) proofs
    // ============================================================================================

    #[test]
    fn harness_opens_one_sided_leg_for_its_venue() {
        // Mount the controller in the EXISTING single-venue harness under "binance": it opens ONLY
        // the binance (long) leg — the documented single-venue-harness behavior.
        let mut c = FundingCarryController::new("BTCUSDT", 2.0, TripleBarrier::none())
            .with_venues("binance", Vec::new());
        c.observe_funding("binance", -0.001);
        c.observe_funding("bybit", 0.005);
        let mut h = ControllerHarness::new(c, 0);
        let mut b = OrderBrokerMock { now: 1, ..btc() };
        Strategy::on_bar(&mut h, &mut b, &bar(1, "BTCUSDT", 30_000.0));
        assert_eq!(h.active_count(), 1, "one leg opened");
        assert_eq!(
            untagged_markets(&b),
            vec![("BTCUSDT".to_string(), 1, 2.0)],
            "a single long market entry at the configured size"
        );
    }

    #[test]
    fn off_default_unfed_controller_places_no_orders() {
        // OFF / byte-identical-when-off proof: a freshly-constructed controller (no funding observed)
        // mounted in a harness and fed bars places ZERO orders — inert, exactly like a mount with no
        // strategy. Nothing opens until a profitable cross-venue carry is fed in.
        let c = FundingCarryController::new("BTCUSDT", 1.0, TripleBarrier::none())
            .with_venues("binance", Vec::new());
        let mut h = ControllerHarness::new(c, 0);
        let mut b = OrderBrokerMock { now: 1, ..btc() };
        for ts in 1..=5 {
            Strategy::on_bar(&mut h, &mut b, &bar(ts, "BTCUSDT", 30_000.0));
        }
        assert_eq!(h.active_count(), 0, "no executor without a fed carry");
        assert!(untagged_markets(&b).is_empty(), "no market orders");
        assert!(untagged_limits(&b).is_empty(), "no limit orders");
    }

    #[test]
    fn off_single_venue_never_opens() {
        // A carry needs a PAIR: with only ONE venue observed the controller stays inert (no second
        // leg to rank against), regardless of how attractive that one venue's funding is.
        let mut c = FundingCarryController::new("BTCUSDT", 1.0, TripleBarrier::none())
            .with_venues("binance", Vec::new());
        c.observe_funding("binance", -0.05); // a huge negative funding, but still a single venue
        let b = btc();
        assert_eq!(c.best_carry(), None, "one venue can never form a delta-neutral pair");
        assert_eq!(Controller::evaluate(&mut c, &b, SymbolId::OWN), None, "no leg opened");
    }
}
