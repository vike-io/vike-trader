//! A strategy built where this process does not build the file itself, and the one door every
//! harness run builds its strategy through.

use std::sync::Arc;

use vike_core::LiveBroker;
use vike_model::params::{ParamValue, Params};
use vike_model::run_request::replay::ReplayKind;
use vike_model::{RESERVED_SOURCE_KEY, Strategy, StrategyHears};
use vike_rhai::RhaiStrategy;
use vike_simulator::OrderBrokerSimulator;

use crate::HarnessError;
use crate::run::profile::EventsEngine;
use crate::run::refusals::RefusalBacktestProfile;
use vike_strategy::file::scan::StrategyFileLanguage;

/// What a [`StrategyBuilder`] is: the strategy of a params table (a search point's, overrides
/// included). Named for clippy's `type_complexity`.
type BuildFn =
    dyn Fn(&Params) -> Result<Box<dyn Strategy<OrderBrokerSimulator>>, HarnessError> + Send + Sync;

/// [`BuildFn`] for a run on the live core (`run.events = "core"`): the strategy of a params table as a core mount
/// holds it, one object for every broker lifetime.
pub type BuildFnCore = dyn Fn(&Params) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, HarnessError>
    + Send
    + Sync;

/// [`StandIn`] for a run on the live core: the same file and params built as a core mount holds it.
pub type StandInCore =
    fn(&str, &Params) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String>;

/// **A test's stand-in for the sandboxed child a `.rs` file runs in**: the strategy of a file path
/// and a params table, built in the test's own process, or the stand-in's own words when it builds
/// no such file (forwarded as they are: a test support's refusal, not one of the harness's). The one
/// such builder is `vike_strategy_lab::stand_in`, the shipped files compiled in the dev-only
/// strategy-lab crate, which no binary links: this library builds no strategy of its own. Named for
/// clippy's `type_complexity`.
pub type StandIn =
    fn(&str, &Params) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String>;

/// How a strategy is built where this process does not build the file itself
/// ([`crate::run::profile::ProfileStrategy::builder`]): a door that owns one (the sandboxed child running a
/// `.rs` file) hands the harness this, so a single run, every search point and every walk-forward
/// window build it from their own params. It holds the simulator's build, the core's, or both: a run builds through
/// the one its engine takes, and a table whose builder lacks it builds as it would with none.
#[derive(Clone)]
pub struct StrategyBuilder {
    sim: Option<Arc<BuildFn>>,
    core: Option<Arc<BuildFnCore>>,
}

impl StrategyBuilder {
    /// The builder that calls `build` with the run's (or the point's) params table.
    pub fn new(
        build: impl Fn(&Params) -> Result<Box<dyn Strategy<OrderBrokerSimulator>>, HarnessError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        StrategyBuilder { sim: Some(Arc::new(build)), core: None }
    }

    /// This builder with `build` as its core build: what a run on the live core (`run.events = "core"`) builds
    /// the table's strategy through ([`crate::run::profile::ProfileStrategy::build_core`]).
    pub fn with_core(self, build: Arc<BuildFnCore>) -> Self {
        StrategyBuilder { core: Some(build), ..self }
    }

    /// **Test support, never a door**: `file` built in this process by a test's [`StandIn`], for
    /// the tests that drive the harness with a shipped strategy file. Nothing a profile names
    /// reaches it.
    pub fn stand_in(file: &str, build: StandIn) -> Self {
        let file = file.to_string();
        StrategyBuilder::new(move |params| {
            build(&file, params).map(|s| -> Box<dyn Strategy<OrderBrokerSimulator>> { s }).map_err(
                |refusal| {
                    HarnessError::from(RefusalBacktestProfile::StrategyStandInRefused { refusal })
                },
            )
        })
    }
}

impl crate::run::profile::ProfileBacktest {
    /// **Test support, as [`StrategyBuilder::stand_in`] is**: this profile with each `.rs` file
    /// (`[strategy]`'s, or every mount's) built in this process by `build`. A `.rhai` file, or a
    /// table a door already handed a builder, is left as it is.
    pub fn with_stand_in(mut self, build: StandIn) -> Self {
        for strategy in self.strategies_mut() {
            let rust = matches!(strategy.language(), Ok(StrategyFileLanguage::Rust));
            if rust && strategy.builder.as_ref().is_none_or(|b| b.sim.is_none()) {
                let core = strategy.builder.take().and_then(|b| b.core);
                let sim = StrategyBuilder::stand_in(&strategy.file, build);
                strategy.builder = Some(StrategyBuilder { core, ..sim });
            }
        }
        self
    }

    /// **Test support, as [`Self::with_stand_in`] is**: each `.rs` file built for a run on the live core by `build`
    /// ([`StrategyBuilder::with_core`]), beside whatever simulator build the table has.
    pub fn with_stand_in_core(mut self, build: StandInCore) -> Self {
        for strategy in self.strategies_mut() {
            let rust = matches!(strategy.language(), Ok(StrategyFileLanguage::Rust));
            if rust && strategy.builder.as_ref().is_none_or(|b| b.core.is_none()) {
                let file = strategy.file.clone();
                let core: Arc<BuildFnCore> = Arc::new(move |params| {
                    build(&file, params).map_err(|refusal| {
                        HarnessError::from(RefusalBacktestProfile::StrategyStandInRefused {
                            refusal,
                        })
                    })
                });
                let builder = strategy.builder.take();
                strategy.builder = Some(match builder {
                    Some(b) => b.with_core(core),
                    None => StrategyBuilder { sim: None, core: Some(core) },
                });
            }
        }
        self
    }
}

impl std::fmt::Debug for StrategyBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StrategyBuilder(..)")
    }
}

impl crate::run::profile::ProfileStrategy {
    /// **The ONE door a harness run builds its strategy through**: the [`StrategyBuilder`] a door
    /// set; else a `.rhai` file's source compiled here, with every number in the params table a
    /// `param()` override; a `.rs` file is never built in this process (it runs in a sandboxed
    /// child, whose door sets the builder).
    pub fn build(&self) -> Result<Box<dyn Strategy<OrderBrokerSimulator>>, HarnessError> {
        self.build_on(ReplayKind::Bar)
    }

    /// [`Self::build`] for a run on the `kind` lane. A tick replay calls no `on_bar`, so a `.rhai`
    /// file that places its orders through `fn on_bar(strategy)`
    /// ([`RhaiStrategy::places_orders_from_bars`]) is refused there before anything is read, rather
    /// than run placing nothing. A built strategy file that hears no tick
    /// ([`Strategy::hears`]) is refused on the tick lane after the build.
    pub(crate) fn build_on(
        &self,
        kind: ReplayKind,
    ) -> Result<Box<dyn Strategy<OrderBrokerSimulator>>, HarnessError> {
        if let Some(build) = self.builder.as_ref().and_then(|b| b.sim.as_ref()) {
            let strategy = build(&self.params)?;
            if kind == ReplayKind::Tick && !strategy.hears().any(StrategyHears::TICKS) {
                let file = self.file.clone();
                return Err(RefusalBacktestProfile::StrategyFileOrdersNeedBars { file }.into());
            }
            return Ok(strategy);
        }
        match self.language()? {
            StrategyFileLanguage::Rhai => {
                let strategy = self.rhai_strategy()?;
                if kind == ReplayKind::Tick && strategy.places_orders_from_bars() {
                    let file = self.file.clone();
                    return Err(
                        RefusalBacktestProfile::StrategyFileRhaiOrdersNeedBars { file }.into()
                    );
                }
                Ok(Box::new(strategy))
            }
            StrategyFileLanguage::Rust => Err(self.no_sandbox_route()),
        }
    }

    /// [`Self::build`] for a run on the live core (`run.events = "core"` or `"both"`, the word `events`, bars only):
    /// the builder's core build (a `.rs` file's sandboxed child hands one, the file hosted on the core's own broker);
    /// else a `.rhai` file compiled here as [`Self::build`] compiles it (one script, every broker); else the refusal
    /// under `events`: a `.rs` file with no builder, as [`Self::build`] refuses it, or whose builder builds for the
    /// simulator alone (a test's stand-in).
    pub(crate) fn build_core(
        &self,
        events: EventsEngine,
    ) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, HarnessError> {
        if let Some(build) = self.builder.as_ref().and_then(|b| b.core.as_ref()) {
            return build(&self.params);
        }
        match self.language()? {
            StrategyFileLanguage::Rhai => Ok(Box::new(self.rhai_strategy()?)),
            StrategyFileLanguage::Rust if self.builder.is_none() => Err(self.no_sandbox_route()),
            StrategyFileLanguage::Rust => {
                let file = self.file.clone();
                Err(RefusalBacktestProfile::RunEventsStrategyNoCore { word: events, file }.into())
            }
        }
    }

    /// A `.rhai` table's strategy, compiled here with every number in its params a `param()` override and its
    /// trade size: the one body of [`Self::build_on`]'s and [`Self::build_core`]'s Rhai arm.
    fn rhai_strategy(&self) -> Result<RhaiStrategy, HarnessError> {
        let source = self.source.as_ref().ok_or_else(|| self.unread_file())?;
        // Parsed once per file read and thread (`StrategySource::rhai_ast`): a search's points and a walk's windows on
        // one worker share the parse, and each strategy reads its own params.
        let ast = source.rhai_ast().map_err(|e| self.rhai_compile_error(&e))?;
        let size = self.trade_size().map_err(|refused| {
            let (file, refused) = (self.file.clone(), refused.to_string());
            HarnessError::from(RefusalBacktestProfile::StrategyParamsRefused { file, refused })
        })?;
        Ok(RhaiStrategy::from_ast_with_params(&ast, rhai_overrides(&self.params))
            .map_err(|e| self.rhai_compile_error(&e.to_string()))?
            .trade_size(size.size))
    }

    /// This table with each `(key, value)` written over its params, in order: how a search point
    /// specializes the strategy (`crate::search::paramscan::profile_with_overrides`). A `size.<kind>` or
    /// `size.atr` axis writes into the `size` table (`vike_model::TradeSize::write_axis`), over the header's
    /// `[params.size] default` while the params state none. Any other dotted key is an axis of one entry of a
    /// table param (`commission.percent`), written by `vike_model::set_axis` (an axis of a cost param's kind
    /// replaces the kind).
    pub fn with_overrides(&self, overrides: &[(String, ParamValue)]) -> Self {
        let mut config = self.clone();
        let header = self.source.as_ref().and_then(|s| s.size_param.clone()).flatten();
        for (k, v) in overrides {
            match k.strip_prefix(vike_model::TRADE_SIZE_AXIS_PREFIX) {
                Some(axis) => vike_model::TradeSize::write_axis(
                    &mut config.params,
                    axis,
                    v.clone(),
                    header.as_ref(),
                ),
                None => vike_model::set_axis(&mut config.params, k, v.clone()),
            }
        }
        config
    }
}

/// Collect a Rhai strategy's numeric params (every key EXCEPT the reserved `src`) into the
/// `param(name, default)` override map [`RhaiStrategy::from_ast_with_params`] bakes into the script
/// scope at its mount — the same knobs a `[sweep]` grids over. A float or an integer is a number
/// (`len = 20` reads the same as `len = 20.0`, [`Params::numeric`]'s lenient read). Non-numeric
/// params (e.g. a stray string) are ignored, matching the lenient reader convention: the keys
/// [`Params::numeric`] reports as dropped are NOT reported here, because this door has no channel
/// to report them on. A door that read the file refused every such value before
/// ([`vike_rhai::param_read_by_script`]): a `[strategy.params]` value at the read, a `[paramscan]`
/// axis value before any point runs.
fn rhai_overrides(params: &Params) -> indexmap::IndexMap<String, f64> {
    let (mut numbers, _dropped) = params.numeric();
    // `src` is a string whenever a script is inline, so `numeric` has already dropped it; removing
    // it by name keeps the "every key EXCEPT `src`" rule independent of that.
    numbers.shift_remove(RESERVED_SOURCE_KEY);
    numbers
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Rhai override map: every number but `src`, an integer widened to `f64`, in key order —
    /// and a non-numeric knob DROPPED without a word (this door has no channel to report it on).
    #[test]
    fn rhai_overrides_keep_the_numbers_and_drop_the_rest_silently() {
        let params: Params = toml::from_str(
            "src = \"fn on_bar() {}\"\nqty = 2\nband = 1.5\nlabel = \"x\"\nflag = true\nxs = [1, 2]\n",
        )
        .unwrap();
        let overrides = rhai_overrides(&params);
        let got: Vec<(&str, f64)> = overrides.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(got, vec![("band", 1.5), ("qty", 2.0)]);
    }

    /// **A `[strategy.params].src` is never a strategy's source**: a `.rhai` strategy builds from
    /// its FILE's text, and a script under `src` (what the retired MCP `script` argument and
    /// `--script` used to put there) is dropped unread, so a run carrying one ran the file. A
    /// `src` that does not even compile proves it.
    #[test]
    fn a_params_src_is_dropped_and_the_file_is_what_runs() {
        let params: Params = toml::from_str("src = \"fn on_bar( {\"\n").unwrap();
        let strategy = crate::run::profile::ProfileStrategy {
            source: Some(crate::run::StrategySource::of("fn on_bar() {}".to_string())),
            ..crate::run::profile::ProfileStrategy::new("demo.rhai", params)
        };
        assert!(strategy.build().is_ok(), "the broken src was never compiled");
    }

    /// **A `.rs` file with no builder is refused on the core as on the simulator**: no sandboxed child set one, so no
    /// engine builds it here (`no_sandbox_route`), and the core never says the run builds it for the simulator.
    #[test]
    fn a_rust_file_with_no_builder_is_refused_on_the_core_as_on_the_simulator() {
        let strategy = crate::run::profile::ProfileStrategy::new("trend/x.rs", Params::new());
        assert_eq!(
            strategy.build_core(EventsEngine::Core).err(),
            Some(strategy.no_sandbox_route())
        );
        assert_eq!(strategy.build().err(), Some(strategy.no_sandbox_route()));
    }

    /// **A script whose orders start at a bar is refused on the tick lane**, which calls no `on_bar`,
    /// rather than run placing nothing; over bars it builds, and on ticks so does a script whose
    /// hooks take no `strategy` (they run there).
    #[test]
    fn a_script_whose_orders_start_at_a_bar_is_refused_on_the_tick_lane() {
        let of = |src: &str| crate::run::profile::ProfileStrategy {
            source: Some(crate::run::StrategySource::of(src.to_string())),
            ..crate::run::profile::ProfileStrategy::new("maker.rhai", Params::new())
        };
        let orders = of(r#"fn on_bar(strategy) {}
fn on_feed_status(strategy, status) { strategy.cancel_all(); }"#);
        match orders.build_on(ReplayKind::Tick).err() {
            Some(HarnessError::Validation(refusal)) => {
                assert_eq!(
                    refusal.id(),
                    crate::run::refusals::RefusalBacktestProfileId::StrategyFileRhaiOrdersNeedBars
                );
                assert!(refusal.to_string().contains("\"maker.rhai\""), "{refusal}");
            }
            other => panic!("not refused by its id: {other:?}"),
        }
        assert!(orders.build_on(ReplayKind::Bar).is_ok(), "over bars it trades");
        let plain = of("fn on_tick() {} fn on_feed_status(status) { print(status); }");
        assert!(plain.build_on(ReplayKind::Tick).is_ok(), "its hooks run on ticks");
    }

    /// A strategy that hears no tick is refused on the tick lane, which calls no `on_bar`.
    #[test]
    fn a_bars_strategy_is_refused_on_the_tick_lane() {
        struct Bars;
        impl Strategy<OrderBrokerSimulator> for Bars {
            fn hears(&self) -> vike_model::StrategyHears {
                vike_model::StrategyHears::ALL.without(vike_model::StrategyHears::TICKS)
            }
        }
        /// The default `hears` (ALL).
        struct Plain;
        impl Strategy<OrderBrokerSimulator> for Plain {}
        let strategy = crate::run::profile::ProfileStrategy {
            builder: Some(StrategyBuilder::new(|_| Ok(Box::new(Bars)))),
            ..crate::run::profile::ProfileStrategy::new("sma.rs", Params::new())
        };
        match strategy.build_on(ReplayKind::Tick).err() {
            Some(HarnessError::Validation(refusal)) => {
                assert_eq!(
                    refusal.id(),
                    crate::run::refusals::RefusalBacktestProfileId::StrategyFileOrdersNeedBars
                );
                assert!(refusal.to_string().contains("\"sma.rs\""), "{refusal}");
            }
            other => panic!("not refused by its id: {other:?}"),
        }
        assert!(strategy.build_on(ReplayKind::Bar).is_ok(), "over bars it trades");
        let hears_all = crate::run::profile::ProfileStrategy {
            builder: Some(StrategyBuilder::new(|_| Ok(Box::new(Plain)))),
            ..crate::run::profile::ProfileStrategy::new("sma.rs", Params::new())
        };
        assert!(hears_all.build_on(ReplayKind::Tick).is_ok(), "one that hears ticks runs on them");
    }
}
