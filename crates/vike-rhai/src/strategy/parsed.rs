//! A strategy script PARSED once and mounted many times: [`RhaiStrategyAst`], what a parameter search shares across
//! its points (`vike_backtest`'s `StrategySource` holds one per file it read and thread), and the one mount every
//! [`RhaiStrategy`] is built by, from a text ([`RhaiStrategy::compile_with_indicators`]) or from a parse
//! ([`RhaiStrategy::from_ast_with_params`]).
//!
//! ⚠ **The AST is shared, the ENGINE is not**: an engine's host functions are bound to ONE strategy's
//! `SharedContext` (its `param()` overrides, its indicators, the bar its hooks read: `build_engine`), so every
//! strategy builds its own engine and runs the shared AST on it. The AST holds no override (`param()` reads the
//! context when the top level runs), so every strategy built from one parse is the one its text compiles to.
//! ⚠ Running an AST bumps refcounts inside it (each string literal evaluated, its functions on each hook call), so
//! strategies on several threads at once each want a parse of their own: one shared across threads contends.

use std::sync::Arc;

use vike_model::StrategyFailures;
use vike_tactics::RuleDefaults;

use super::{Hooks, RhaiStrategy, Script, ScriptError, hooks};
use crate::context::{ScriptContext, SharedContext};
use crate::engine::host::build_engine;

/// A strategy script parsed by the engine every strategy runs on ([`RhaiStrategyAst::parse`]), shared: a strategy
/// built from it ([`RhaiStrategy::from_ast_with_params`]) parses nothing.
#[derive(Clone)]
pub struct RhaiStrategyAst(Arc<rhai::AST>);

impl RhaiStrategyAst {
    /// `src` parsed as [`RhaiStrategy::compile_with_params`] parses it, by an engine built the same way, so a parse
    /// error reads as that compile's.
    pub fn parse(src: &str) -> Result<Self, ScriptError> {
        let (_, engine) = engine_of(indexmap::IndexMap::new(), &[]);
        engine.compile(src).map(|ast| Self(Arc::new(ast))).map_err(ScriptError::from)
    }
}

impl std::fmt::Debug for RhaiStrategyAst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RhaiStrategyAst(..)")
    }
}

/// A fresh context holding `overrides` and the engine bound to it, `indicators` registered beside the built-ins.
pub(super) fn engine_of(
    overrides: indexmap::IndexMap<String, f64>,
    indicators: &[crate::RhaiIndicator],
) -> (SharedContext, rhai::Engine) {
    let ctx = ScriptContext::new();
    ctx.write().unwrap().overrides = overrides;
    let mut engine = build_engine(&ctx);
    crate::engine::user::register_user_indicators(&mut engine, &ctx, indicators);
    (ctx, engine)
}

impl RhaiStrategy {
    /// [`Self::compile_with_params`] over a script parsed once ([`RhaiStrategyAst::parse`]): the same strategy, the
    /// same refusals, `overrides` read by its own top-level run.
    pub fn from_ast_with_params(
        ast: &RhaiStrategyAst,
        overrides: indexmap::IndexMap<String, f64>,
    ) -> Result<Self, ScriptError> {
        let (ctx, engine) = engine_of(overrides, &[]);
        Self::mounted(ctx, engine, Arc::clone(&ast.0))
    }

    /// The one mount every build makes over `ast` on `engine` (bound to `ctx`): the shape judged ([`hooks`]), the
    /// top level run ONCE, the header's defaults, inputs and trades read, and what that run recorded discarded.
    pub(super) fn mounted(
        ctx: SharedContext,
        mut engine: rhai::Engine,
        ast: Arc<rhai::AST>,
    ) -> Result<Self, ScriptError> {
        // the script's own names (`names Guard;`), constants every function sees, made once here
        let declared = crate::tactics::declared_names(&ast);
        engine.register_global_module(crate::tactics::names_module(&declared).into());
        let Hooks {
            has_on_start,
            has_on_bar,
            has_on_stop,
            has_on_tick,
            takes_strategy,
            tick_takes_strategy,
            stop_takes_strategy,
            has_after_fill,
            has_on_feed_status,
            feed_takes_strategy,
            has_on_trading_status,
            trading_takes_strategy,
            has_on_order_resized,
            declares_defaults,
            declares_inputs,
            declares_trades,
        } = hooks(&ast)?;

        // Run the AST's top-level statements (anything outside a `fn`) EXACTLY ONCE, here at
        // compile time — never again per hook call (see the module doc: this is the fix for the
        // "a top-level order verb resubmits every bar" bug). `run_ast_with_scope` populates
        // `scope` with whatever the top level declared (typically a `const`), which is what
        // keeps a top-level `const` visible from inside a script `fn` despite `run_hook` never
        // re-running the top level again.
        let mut scope = rhai::Scope::new();
        engine.run_ast_with_scope(&mut scope, &ast).map_err(ScriptError::from)?;
        // A script on the order language declares its defaults ONCE (`vike_tactics::Rule::defaults`),
        // read here so a malformed one is a compile error, not a run's surprise.
        let options = || rhai::CallFnOptions::default().eval_ast(false).rewind_scope(false);
        let header = if takes_strategy && declares_defaults {
            let map = engine
                .call_fn_with_options::<rhai::Map>(
                    options(),
                    &mut scope.clone(),
                    &ast,
                    "defaults",
                    (),
                )
                .map_err(ScriptError::from)?;
            crate::tactics::defaults_of(&map).map_err(ScriptError::plain)?
        } else {
            RuleDefaults::PLAIN
        };
        // And the inputs it reads (`vike_model::Strategy::inputs`), which the run loads before it starts.
        let inputs = if declares_inputs {
            let names = engine
                .call_fn_with_options::<rhai::Array>(
                    options(),
                    &mut scope.clone(),
                    &ast,
                    "inputs",
                    (),
                )
                .map_err(ScriptError::from)?;
            crate::tactics::inputs_of(names).map_err(ScriptError::plain)?
        } else {
            Vec::new()
        };
        ctx.write().unwrap().reads.inputs =
            inputs.iter().map(|n| (n.clone(), Vec::new())).collect();
        // And the symbols it trades beside its own (`vike_tactics::RuleRun::trades`), each read per hook.
        let trades = if declares_trades {
            let names = engine
                .call_fn_with_options::<rhai::Array>(
                    options(),
                    &mut scope.clone(),
                    &ast,
                    "trades",
                    (),
                )
                .map_err(ScriptError::from)?;
            crate::tactics::trades_of(names).map_err(ScriptError::plain)?
        } else {
            Vec::new()
        };
        ctx.write().unwrap().reads.trading(&trades);
        // Whatever that one-time run recorded belongs to no bar — discard ALL of it so
        // `compile()` itself can never leave behind a bogus warm-up sample:
        // - `indicators`/`fed_this_bar`: a top-level reference to an indicator (e.g. `sma(3);`
        //   outside a hook) would otherwise lazily construct it here and feed it once with the
        //   all-zero bar `ctx` starts from (no real bar has arrived yet at compile time) via
        //   `engine::builtin::indicator_value` — a phantom sample the first REAL `on_bar` call would
        //   silently build on. Clearing both here ensures a script's first real bar is the
        //   first bar any indicator ever sees.
        {
            let mut g = ctx.write().unwrap();
            g.indicators.clear();
            // Each call resolved to one of those instances: resolved again at its first real bar.
            g.indicator_calls.clear();
            // Same reasoning for the user-written ones, and it bites harder: a `RhaiIndicator`
            // keeps state the AUTHOR wrote, so a phantom zero-bar sample would corrupt their own
            // recurrence (a running sum would carry a spurious 0.0 forever), not merely shift a
            // warm-up by one.
            g.user_indicators.clear();
            g.fed_this_bar.clear();
        }

        let script = Script {
            has_on_start,
            has_on_bar,
            has_on_stop,
            has_on_tick,
            last_tick_at: None,
            engine,
            ast,
            scope,
            ctx,
            entered: false,
            errors: 0,
            failures: StrategyFailures::default(),
            takes_strategy,
            tick_takes_strategy,
            stop_takes_strategy,
            has_after_fill,
            has_on_feed_status,
            feed_takes_strategy,
            has_on_trading_status,
            trading_takes_strategy,
            has_on_order_resized,
            header,
        };
        let trade_size = vike_model::TRADE_SIZE_DEFAULT;
        Ok(RhaiStrategy { script: Some(script), run: None, inputs, trades, own: None, trade_size })
    }
}
