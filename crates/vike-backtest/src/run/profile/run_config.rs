//! The `[run]` section: `ProfileBacktestRun`, how the run itself goes (the timeframes and seed bars it
//! builds, when a step is decided, the feed order, funding, the sizer and the leverage clamp).

use serde::Deserialize;

use super::ProfileRunSizer;

#[cfg(doc)]
use super::{ProfileBacktest, ProfileBacktestRisk, decide_mode};

/// `[run]`: how the backtest run goes. Named `ProfileBacktestRun` because `vike_config::ProfileRun` is the
/// live run profile, another type.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileBacktestRun {
    /// Charge each series the stored market `funding` series (`vike-trader data history fetch
    /// <venue>:<symbol>:funding` writes it) on the VENUE'S OWN schedule, the stored timestamps, never
    /// a fixed interval: each funding instant is charged once on the position held AT it (the one
    /// from before that bar's fills; on the tick lane, before the first tick at or after it), at the
    /// venue's published mark when stored (binance, deribit's index) else the bar's open or the tick's
    /// price, an inverse contract in its settle coin; deribit's continuous accrual is charged per
    /// minute of its hour (`crate::run::FundingAccrual`). A funding-reading strategy reads the rates
    /// as a `perp_metrics` input, never off its bars (decision 0328).
    ///
    /// ⚠ **ABSENT means OFF, for every product** ([`Self::attaches_funding`]; the owner's ruling of
    /// 2026-11-21, decision 0063's amendment of that day, as the Studio already sent): the run neither
    /// plans, reads nor charges a funding series, and says nothing. Until then an absent key meant ON for a
    /// perpetual. `true` reads it for every series and names one with no history (a report line);
    /// `false` is the absent key written out. Both lanes; the lookup keys off each RESOLVED series'
    /// own venue, so a cross-venue `[[data.series]]` slice works too. A hole in the stored series is a
    /// report line (`data_warnings`), never an error.
    #[serde(default)]
    pub attach_funding: Option<bool>,
    /// Opt-in feed-latency replay (see [`crate::run::tick_replay::TickReplayConfig::feed_latency`]): deliver ticks to
    /// the strategy in recorded ARRIVAL (`local_timestamp`) order instead of venue order, while order
    /// matching stays on venue `ts`. Absent (the default `false`) = today's venue-ordered replay,
    /// byte-identical. TICK MODE ONLY — a bar has no `local_timestamp`, so a profile that sets this with
    /// `data.kind = "bar"` is rejected by [`ProfileBacktest::validate`] rather than silently
    /// ignored.
    #[serde(default)]
    pub feed_latency: bool,
    #[serde(default)]
    pub seed_bar_interval_ms: Option<i64>,
    /// Higher timeframes synthesised from the base bar stream, look-ahead safe: a coarse bar
    /// becomes visible only once its window has fully elapsed. Each entry is an
    /// `vike_marketdata::interval::interval_ms` spelling (`"4h"`, `"1d"`). Absent (the default) registers
    /// nothing, which is byte-identical to before this key existed.
    ///
    /// ⚠ Validated at LOAD by [`ProfileBacktest::validate`] rather than in the engine, because
    /// `StrategyEngine::new` registers each entry with `interval_ms(tf).expect(..)` — a
    /// process abort where every neighbouring key gives a named refusal.
    ///
    /// ⚠ **UNMET SPEC CLAUSE, recorded here rather than dropped silently.**
    /// `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md` §9.1 requires BOTH
    /// timeframe failure modes to become load-time refusals before this key ships: (1) the
    /// unparseable-interval panic, validated in [`ProfileBacktest::validate`] — which the rule
    /// above delivers — and (2) the ask-for-an-undeclared-timeframe panic, "checked against the
    /// strategy's declared timeframe requirement". **(2) was not built.** What shipped instead is
    /// `vike_simulator::OrderBrokerSimulator::bars_for` returning `None` where it used to
    /// `panic!("timeframe {tf:?} not registered")`, so a strategy asking for a timeframe this
    /// profile did not declare now runs SILENTLY on no higher-TF data where it previously aborted
    /// loudly. It is latent: that method has zero callers in this tree and no strategy
    /// declares a timeframe requirement at all. Giving strategies a way to DECLARE one — a
    /// different plan — is what would close it; until then this key ships with §9.1(2) open.
    #[serde(default)]
    pub timeframes: Vec<String>,
    /// WHEN a multi-symbol step is decided — `"sequential"` (absent = the default, byte-identical
    /// to every profile written before this key) or `"simultaneous"`. Resolved by
    /// [`decide_mode`], which owns the unknown-spelling refusal; the ARGUMENT is in
    /// [`vike_model::run_request::decide::DecideMode`], and this doc deliberately does not restate it.
    ///
    /// # What it buys, in one sentence
    ///
    /// `"simultaneous"` makes the run's answer a property of the instrument SET rather than of
    /// the order `data.symbols` was typed in — the cross-sectional folds (`equity_now` and the
    /// three risk folds) and the shared-cash allocator's tie-break both walk the symbols in a
    /// canonical, name-derived order that no permutation of this profile's own symbol list can
    /// change. Today the list order is a strategy parameter nobody chose, no profile records and
    /// no report shows.
    ///
    /// # ⚠ It IMPLIES `cash_gate`, so it inherits both of that key's consequences
    ///
    /// The step routes through `StrategyEngine::fill_step_gated` instead of the per-symbol
    /// `fill_pending` loop, and the granular sub-bar lane is unconditionally DISABLED. That is
    /// not packaging: `fill_step_gated` is the engine's only lane that collects the whole step's
    /// orders before admitting any of them, so it is the only place a cross-section exists to be
    /// ordered. `[data] detail_interval` is refused with it for exactly the reason it is refused
    /// with `cash_gate` — the detail tape would be loaded, paid for and ignored.
    ///
    /// # ⚠ It is REFUSED beside an armed `[risk]` gate (any gate key, `leverage_max` among them), and that is a
    /// declared GAP rather than a preference
    ///
    /// With a pre-trade gate armed, `OrderBrokerSimulator::gate_order` folds the `pending` set — which
    /// ACCUMULATES during the `on_bar` fan-out — so the symbol judged first faces the step's
    /// whole budget and every later one faces the remainder. That term is correct (a pre-trade
    /// cap must model the local view; its own doc argues why), which is why it is not removed
    /// here: the fix is a step-boundary budget snapshot, and that is NOT BUILT. Accepting the
    /// pair would let a run claim a cross-sectional decision whose DECISION half was still taken
    /// in list order — the one outcome worse than not having the mode.
    #[serde(default)]
    pub decide: Option<String>,
    /// WHICH event engine runs the backtest: `"simulator"` (absent = the default, the event simulator every run took
    /// before this key existed), `"core"` (the live core on a history clock) or `"both"` (the two on one set of
    /// data): the words of [`EventsEngine`](crate::run::profile::EventsEngine), whose resolver owns the unknown-word
    /// refusal.
    ///
    /// ⚠ **`"core"` and `"both"` run at the bar door alone, and every other door REFUSES them, in words naming the
    /// door, until its driver is built** (`RefusalBacktestProfile::RunEventsNotBuilt`): no door hands them to the
    /// simulator unasked. `"both"` answers the core's record, one line of its data warnings naming the first
    /// difference from the simulator's run or the agreement. The key is `events`, not `engine`: `[run] engine` is
    /// reserved for the vectorized backtest and this key never touches it.
    #[serde(default)]
    pub events: Option<String>,
    /// Clamp an order down to what `[risk] leverage_max` allows instead of rejecting it
    /// ([`ProfileBacktestRisk::leverage_max`], the one leverage figure: decision 0325).
    ///
    /// ⚠ UNAVAILABLE to a profile whose `[risk]` states any other pre-trade limit, and
    /// [`ProfileBacktest::validate`] refuses the pair outright. `OrderBrokerSimulator::build_risk_gate`
    /// returns `None` on this flag BEFORE it reads `risk_limits`, so the clamp builds no pre-trade gate
    /// at all: a limit beside it would be discarded. The `[risk]` keys no gate reads (the liquidation
    /// and margin-call keys, the open-position ceilings, `mount_leverage_max`) stay available.
    #[serde(default)]
    pub clamp_to_leverage: bool,
    /// How a strategy's requested size became an order size
    /// ([`vike_portfolio::sizing::PositionSizer`], the WealthLab PosSizer port). It sized no order a strategy FILE
    /// places, so a run that states it is REFUSED as it starts (the trade-size spec of 2026-12-17: the size is the
    /// strategy's `[strategy.params] size`); it is still READ, so a saved run that carries it keeps its profile.
    /// `None` (the default) leaves `StrategyEngine::new`'s own
    /// [`vike_portfolio::sizing::PositionSizerPassThrough`].
    #[serde(default)]
    pub sizer: Option<ProfileRunSizer>,
}

impl ProfileBacktestRun {
    /// Does this run read its series' stored funding? Only when [`Self::attach_funding`] is `true`: absent
    /// is OFF. The rule is `crate::run::attaches_funding`'s, which the run's read calls too.
    pub(crate) fn attaches_funding(&self) -> bool {
        crate::run::attaches_funding(self.attach_funding)
    }

    /// The step a tick run keeps its equity curve and samples its returns at (decision 0078's amendment of
    /// 2026-11-20): its seed bars' step (`crate::run::tick_replay::DEFAULT_TICK_BAR_MS` when the profile names
    /// none), so its Sharpe is on the scale of a bar run over the bars its strategy was handed.
    pub(crate) fn equity_interval_ms(&self) -> i64 {
        self.seed_bar_interval_ms
            .filter(|ms| *ms > 0)
            .unwrap_or(crate::run::tick_replay::DEFAULT_TICK_BAR_MS)
    }
}
