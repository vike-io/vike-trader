//! `RhaiStrategy`: runs a compiled Rhai script as a `vike_model::Strategy<B>` for every broker `B`. This is the
//! binding that plugs the `ScriptContext`/`SharedContext` state (`context.rs`) and the registered host
//! functions (`engine/`'s `register_reads`/`register_indicators` and `crate::tactics`'s `register`,
//! wired together by `build_engine`) into the real strategy seam every engine (backtest and live)
//! drives strategies through.
//!
//! Design note (SP1, revised — order-safety fix): a script's top-level statements (anything
//! outside a `fn`) run EXACTLY ONCE, in `compile`, via `Engine::run_ast_with_scope` — never again
//! per hook call. This matters because `Engine::call_fn`/`call_fn_with_options`'s default
//! `eval_ast: true` RE-EVALUATES the AST's top-level statements into the passed scope on every
//! single call before invoking the target function ("this allows a script to load necessary
//! modules", per its own doc) — harmless for a `const`, but a top level with a side effect repeats
//! it on every hook call, not just once (a bare top-level order verb resubmitted an order every
//! bar: the bug this revision fixed). `run_hook` and `run_rule` therefore call with
//! `CallFnOptions::default().eval_ast(false)`, so the top level is never touched again after
//! `compile`'s one-time run; anything that one-time run itself recorded belongs to no bar and is
//! discarded immediately (see `compile`).
//!
//! Constants use Rhai `const`, which still needs to be visible inside a script's `fn` bodies even
//! though the top level now runs only once. `compile`'s one-time `run_ast_with_scope` populates a
//! persisted `Scope` (`RhaiStrategy::scope`) with whatever the top level declared; `run_hook`
//! clones it fresh for every call rather than passing `&mut self.scope` straight through, so a
//! hook body's own `let`-declared locals live only for that one call (dropped with the clone) and
//! never pile up in `self.scope` across bars — while the top-level `const` is still visible
//! because it was already present in the scope BEFORE the clone was taken, not something the call
//! itself has to (re-)declare. This keeps the original invariant intact: scripts hold **no
//! cross-bar mutable state** — all state is host-side (the broker's `position()` + the indicator
//! caches in `ScriptContext`). Script-managed persistent state is a follow-up.
//!
//! Historical pitfall (kept for anyone tempted to "simplify" back to plain `call_fn` with a
//! brand-new `Scope` per call): `rewind_scope`'s default `true` POPS a THIS-CALL top-level
//! declaration (e.g. `const K = 7.0;`) back off the scope before the target function is ever
//! invoked, so a bare reference to it inside the function body fails with
//! `ErrorVariableNotFound` (verified empirically against `rhai` 1.25.1 — this is not documented
//! behavior worth assuming). That pitfall cannot recur now: the top level runs only once (in
//! `compile`) and is never re-run inside a hook call's own `eval_ast` phase, so there is nothing
//! left for that call's own rewind to pop.
//!
//! Runtime errors FAIL SAFE: a hook that errors emits zero orders that bar (anything it recorded
//! before the error is discarded) and the strategy keeps running; after 10 CONSECUTIVE errors it
//! self-disables (every later hook call becomes a no-op) rather than risk a wedged script hammering
//! the engine forever. A successful hook call resets the consecutive-error counter. Every error, and
//! the trip, also reach the run's report (`Strategy::failures`): what the fail-safe does is unchanged.
//!
//! **Two kinds of hook, told apart by their parameter.** The zero-argument hooks (`fn on_start()`,
//! `fn on_bar()`, `fn on_tick()`, `fn on_stop()`) run as they always did (`run_hook`): the global
//! reads, the indicators, `print`, the fail-safe. They place no order: the order functions they
//! used (`buy`, `sell`, `market`, `limit`) were REMOVED on 2026-11-10, with no fallback, and a
//! script that still calls one is refused at compile, by name, with the spelling that replaced it
//! ([`REMOVED_FUNCTIONS`]): rhai resolves a call only when its line runs, so a removed function
//! left to the run would fail every bar and self-disable the strategy, silently.
//! `fn on_bar(strategy)` writes orders in the order language (`crate::tactics`), a script's one
//! door for an order: from its first bar the script is a `vike_tactics::Rule` inside
//! `vike_tactics::RuleRun`, the one wrapper the lab's rules run in, which hears the fills and order
//! ends this type hands it.
//!
//! **The feed's health** (`vike_model::Strategy::on_feed_status`) reaches a script as it reaches a
//! Rust strategy: `fn on_feed_status(status)` hears every change, `status` TYPED
//! (`FeedStatus::Disconnected`, `FeedStatus::Stale`, `FeedStatus::Live`, compared with `==`, never a
//! word to parse: decision 0301), and like every hook without `strategy` reads and places no order;
//! `fn on_feed_status(strategy, status)` beside `fn on_bar(strategy)` is the same hook in the order
//! language, from the run's first bar on (a status before it runs nothing). A script defining
//! neither is untouched by a status.
//!
//! **The account's right to trade** (`vike_model::Strategy::on_trading_status`, decision 0305) reaches it the
//! same way: `fn on_trading_status(status)` and `fn on_trading_status(strategy, status)`, `status` a TYPED
//! `TradingStatus` (`status.state == TradingState::Halted`, `status.cause == TradingStatusCause::Operator`;
//! `status.cause` is `()` while `Active`), and the read `trading_status()` answers the MOUNT-WIDE one
//! (every route folded, what the mount's orders are judged against) at any hook, as
//! `vike_model::OrderBroker::trading_status(None)` does; `strategy.trading_status()` reads the current symbol's route.

use crate::context::{ScriptContext, SharedContext};
use crate::engine::host::build_engine;
use vike_marketdata::{Bar, TickQuote};
use vike_model::{FeedStatus, Fill, OrderBroker, OrderEvent, Strategy, StrategyFailures};
use vike_tactics::{Rule, RuleDefaults, RuleRun, Tactics};

// A script parsed once and mounted many times, and the one mount every build makes.
mod parsed;
pub use parsed::RhaiStrategyAst;

/// The shortest event-time gap between two runs of a script's `on_tick` hook, in milliseconds
/// (decision 0245): the hook is SAMPLED, not run per market message. A venue's top of book moves hundreds of
/// times a second and the hook runs on the core's fold thread, so an unbounded script would be a stall the
/// operator cannot see; a strategy that must act on every tick is a native `Strategy` (`on_tick_quote`), not
/// a script. The first quote after a gap longer than this always runs it.
pub const TICK_HOOK_MIN_MS: i64 = 100;

/// The order functions the order language replaced, each refused at compile with its new spelling
/// (the module doc). A function the script defines itself under one of these names is its own.
pub(crate) const REMOVED_FUNCTIONS: [(&str, &str); 4] = [
    (
        "buy",
        "buy(qty) was removed: write strategy.order(Long).size(qty) inside fn on_bar(strategy)",
    ),
    (
        "sell",
        "sell(qty) was removed: write strategy.order(Short).size(qty) inside fn on_bar(strategy)",
    ),
    (
        "market",
        "market(side, qty) was removed: write strategy.order(Long).size(qty) (Short for a side of -1) \
         inside fn on_bar(strategy); strategy.entry(Long) also closes an opposite position",
    ),
    (
        "limit",
        "limit(side, qty, price) was removed: write strategy.order(Long).size(qty).limit(price) (Short \
         for a side of -1) inside fn on_bar(strategy)",
    ),
];

/// The zero-argument hooks the order language renamed, `(old, new)`: a script still defining the old
/// one is refused at compile with the new name. No fallback read and no conversion (owner
/// 2026-11-13): an old hook read silently, or not at all, would trade at a size the script never
/// stated. The defaults hook is `vike_tactics::Rule::defaults`'s twin, its one name in both languages.
pub(crate) const RENAMED_HOOKS: [(&str, &str); 1] = [("header", "defaults")];

/// Refuses a script that defines a renamed hook ([`RENAMED_HOOKS`]) with the new name: at compile and
/// in the editor's compile dot ([`discover_params`]) alike.
fn refuse_renamed_hooks(ast: &rhai::AST) -> Result<(), ScriptError> {
    let defines = |name: &str| ast.iter_functions().any(|f| f.name == name && f.params.is_empty());
    match RENAMED_HOOKS.iter().find(|(old, _)| defines(old)) {
        Some((old, new)) => Err(ScriptError::plain(format!(
            "`fn {old}()` is now `fn {new}()`: the same map (entries_max, commission, slippage) under its new name"
        ))),
        None => Ok(()),
    }
}

/// The Rhai modules the order language renamed, `(old, new)`, each refused at compile with the new
/// name, so an old script fails with its fix instead of at its first bar with "module not found".
/// The Rust spelling of the same rename is a `vike_model::host_build::moved_name::RENAMED_NAMES` row.
pub(crate) const RENAMED_MODULES: [(&str, &str); 1] = [("Side", "OrderSide")];

/// Refuses a script that names a renamed module ([`RENAMED_MODULES`]), with the new name and the line.
fn refuse_renamed_modules(ast: &rhai::AST) -> Result<(), ScriptError> {
    let mut found = None;
    ast.walk(&mut |path: &[rhai::ASTNode]| {
        if let Some(rhai::ASTNode::Expr(rhai::Expr::Variable(v, _, pos))) = path.last()
            && !v.2.is_empty()
            && let Some((old, new)) = RENAMED_MODULES.iter().find(|(old, _)| v.2.root() == *old)
        {
            let why = format!(
                "`{old}` is now `{new}`: write {new}::{} (the order side's module was renamed)",
                v.1
            );
            found = Some(ScriptError::at(&why, *pos));
            return false;
        }
        true
    });
    found.map_or(Ok(()), Err)
}

/// The `strategy` object's methods the trading-names step 2 renamed (the owner's word of 2026-12-17), `(old,
/// new)`, the same words as a Rust rule's: a script still calling an old one is refused at compile with the new
/// name and the call's line, so it fails with its fix instead of with "function not found" every bar. The Rust
/// spelling of the same rename is `vike_model::host_build::moved_name`'s `RENAMED_LANGUAGE_MEMBERS`.
pub(crate) const RENAMED_METHODS: [(&str, &str); 4] = [
    ("stop_pct", "percent_stop"),
    ("take_pct", "percent_take"),
    ("lots", "open_trades"),
    ("avg_cost", "avg_entry_price"),
];

/// Refuses a script that calls a renamed method ([`RENAMED_METHODS`]) with the new name, at the call's line. A
/// script that defines a `fn` of the old name has its own, and is not looked at for that name.
fn refuse_renamed_methods(ast: &rhai::AST) -> Result<(), ScriptError> {
    let mut found = None;
    ast.walk(&mut |path: &[rhai::ASTNode]| {
        if let Some(rhai::ASTNode::Expr(rhai::Expr::MethodCall(call, pos))) = path.last()
            && let Some((old, new)) = RENAMED_METHODS.iter().find(|(old, _)| call.name == *old)
            && !ast.iter_functions().any(|f| f.name == *old)
        {
            let why = format!("`.{old}(…)` is now `.{new}(…)`: the same call under its new name");
            found = Some(ScriptError::at(&why, *pos));
            return false;
        }
        true
    });
    found.map_or(Ok(()), Err)
}

/// Refuses a script that calls a removed order function, by name, with the new spelling
/// ([`REMOVED_FUNCTIONS`]) and the call's line. A method call (`.limit(price)` on an order) and a
/// qualified one are not the global function, and are not looked at; nor is a call of the script's
/// own `fn` of that name and arity.
fn refuse_removed(ast: &rhai::AST) -> Result<(), ScriptError> {
    let defines = |name: &str, arity: usize| {
        ast.iter_functions().any(|f| f.name == name && f.params.len() == arity)
    };
    let mut found = None;
    ast.walk(&mut |path: &[rhai::ASTNode]| {
        // a call that is its own statement (`buy(1.0);`) is a statement node, not an expression
        let call = match path.last() {
            Some(rhai::ASTNode::Stmt(rhai::Stmt::FnCall(call, pos)))
            | Some(rhai::ASTNode::Expr(rhai::Expr::FnCall(call, pos))) => Some((call, *pos)),
            _ => None,
        };
        if let Some((call, pos)) = call
            && !call.is_qualified()
            && !defines(&call.name, call.args.len())
            && let Some((_, why)) = REMOVED_FUNCTIONS.iter().find(|(name, _)| call.name == *name)
        {
            found = Some(ScriptError::at(why, pos));
            return false;
        }
        true
    });
    found.map_or(Ok(()), Err)
}

/// Refuses, at the call's line, a name written as text (`strategy.entry("L1", ..)`), the two-argument
/// `entry(name, side)` / `order(name, side)` of before 2026-12-02 (the side IS the name now:
/// `strategy.entry(Long)`), and a capitalised identifier nothing declares (`Long`, `Short`, a
/// `names Guard;` of the script, a `const`, a `let` or a parameter): a typo of a name is a compile
/// error, never a run's "variable not found" every bar.
fn refuse_text_names(ast: &rhai::AST) -> Result<(), ScriptError> {
    let mut known: Vec<String> = crate::tactics::declared_names(ast);
    known.extend(["Long", "Short"].map(String::from));
    for f in ast.iter_functions() {
        known.extend(f.params.iter().map(|p| p.to_string()));
    }
    ast.walk(&mut |path: &[rhai::ASTNode]| {
        if let Some(rhai::ASTNode::Stmt(rhai::Stmt::Var(var, ..))) = path.last() {
            known.push(var.0.name.to_string());
        }
        true
    });
    let mut found = None;
    ast.walk(&mut |path: &[rhai::ASTNode]| {
        match path.last() {
            Some(rhai::ASTNode::Expr(rhai::Expr::MethodCall(call, pos)))
                if crate::tactics::NAME_VERBS.contains(&call.name.as_str()) =>
            {
                let verb = call.name.as_str();
                if matches!(verb, "entry" | "order") && call.args.len() == 2 {
                    found = Some(ScriptError::at(
                        &format!(
                            "strategy.{verb}(name, side) became strategy.{verb}(name): the side IS the \
                             name, strategy.{verb}(Long) or strategy.{verb}(Short), and more of a side \
                             Long.part(2)"
                        ),
                        *pos,
                    ));
                } else if let Some(rhai::Expr::StringConstant(text, _)) = call.args.first() {
                    found = Some(ScriptError::at(
                        &format!(
                            "strategy.{verb}(\"{text}\"): a name is not text: Long, Short, Long.part(2), \
                             or one `names Guard;` declares at the top of the script"
                        ),
                        *pos,
                    ));
                }
            }
            Some(rhai::ASTNode::Expr(rhai::Expr::Variable(var, _, pos)))
                if var.2.is_empty()
                    && var.1.starts_with(|c: char| c.is_ascii_uppercase())
                    && !known.iter().any(|k| *k == var.1.as_str()) =>
            {
                found = Some(ScriptError::at(
                    &format!(
                        "`{}` is not declared: a name is Long, Short, or one `names {};` declares at \
                         the top of the script",
                        var.1, var.1
                    ),
                    *pos,
                ));
            }
            _ => {}
        }
        found.is_none()
    });
    found.map_or(Ok(()), Err)
}

/// Every hook form the host calls, `(name, parameters)`, the status hooks' last parameter under the
/// name the listing shows (the script may name it anything): one entry per [`Hooks`] flag. The language
/// reference describes them from this roster (`crate::reference`'s `RHAI_HOST`, held to it both ways by
/// `the_hook_rows_are_exactly_the_hooks_the_host_calls`); `hook_forms_are_exactly_what_hooks_hears` holds it to
/// [`hooks`] both ways, so a new hook form is added here too.
pub const HOOK_FORMS: &[(&str, &[&str])] = &[
    ("on_start", &[]),
    ("on_bar", &[]),
    ("on_tick", &[]),
    ("on_feed_status", &["status"]),
    ("on_trading_status", &["status"]),
    ("on_order_resized", &["order", "asked", "sent"]),
    ("on_stop", &[]),
    ("on_bar", &["strategy"]),
    ("inputs", &[]),
    ("trades", &[]),
    ("after_fill", &["strategy"]),
    ("defaults", &[]),
    ("on_tick", &["strategy"]),
    ("on_feed_status", &["strategy", "status"]),
    ("on_trading_status", &["strategy", "status"]),
    ("on_stop", &["strategy"]),
];

/// Which hooks a script defines, and in which form: [`hooks`]' answer.
struct Hooks {
    has_on_start: bool,
    has_on_bar: bool,
    has_on_stop: bool,
    has_on_tick: bool,
    takes_strategy: bool,
    tick_takes_strategy: bool,
    stop_takes_strategy: bool,
    has_after_fill: bool,
    has_on_feed_status: bool,
    feed_takes_strategy: bool,
    has_on_trading_status: bool,
    trading_takes_strategy: bool,
    has_on_order_resized: bool,
    declares_defaults: bool,
    declares_inputs: bool,
    declares_trades: bool,
}

/// **The ONE judge of a script's shape**, read off its syntax tree, running nothing: the removed order
/// functions, the renamed modules, methods and hooks, and every hook form refused (a hook defined two ways, a
/// `strategy` form without `fn on_bar(strategy)`, an `on_feed_status` or `on_trading_status` of another shape). Mounting
/// ([`RhaiStrategy::compile`]) and checking ([`discover_params`]: the editor's dot, MCP's
/// `validate_strategy`, the authoring loop) both call it, so a check refuses what a mount refuses.
fn hooks(ast: &rhai::AST) -> Result<Hooks, ScriptError> {
    refuse_renamed_modules(ast)?;
    refuse_removed(ast)?;
    refuse_renamed_methods(ast)?;
    refuse_text_names(ast)?;
    refuse_renamed_hooks(ast)?;
    let defines = |name: &str, params: &[&str]| {
        ast.iter_functions().any(|f| f.name == name && f.params == params)
    };
    let has_on_start = defines("on_start", &[]);
    let has_on_bar = defines("on_bar", &[]);
    let has_on_stop = defines("on_stop", &[]);
    let has_on_tick = defines("on_tick", &[]);
    let takes_strategy = defines("on_bar", &["strategy"]);
    let has_after_fill = takes_strategy && defines("after_fill", &["strategy"]);
    let tick_takes_strategy = defines("on_tick", &["strategy"]);
    let stop_takes_strategy = defines("on_stop", &["strategy"]);
    let declares_inputs = defines("inputs", &[]);
    if declares_inputs && !takes_strategy {
        return Err(ScriptError::plain(
            "`fn inputs()` needs `fn on_bar(strategy)`: a script reads its inputs through the \
             strategy object, strategy.input(name)"
                .to_string(),
        ));
    }
    let declares_trades = defines("trades", &[]);
    if declares_trades && !takes_strategy {
        return Err(ScriptError::plain(
            "`fn trades()` needs `fn on_bar(strategy)`: a script trades another symbol through \
             the strategy object, strategy.on(symbol)"
                .to_string(),
        ));
    }
    if defines("on_start", &["strategy"]) {
        return Err(ScriptError::plain(
            "on_start takes no `strategy`: the strategy object starts at the run's first bar, \
             which names the symbol it trades and its price. Place the first orders from \
             on_bar(strategy)"
                .to_string(),
        ));
    }
    // The status is the hook's own argument, whatever the script names it; any other shape would
    // never be called, so it is refused with the two that are.
    let (has_on_feed_status, feed_takes_strategy) =
        status_hook_forms(ast, "on_feed_status", "the feed's status")?;
    let (has_on_trading_status, trading_takes_strategy) =
        status_hook_forms(ast, "on_trading_status", "the account's trading status")?;
    // an account rule's cut: the order's id, the size asked and the size sent, whatever the script names them
    let has_on_order_resized =
        ast.iter_functions().any(|f| f.name == "on_order_resized" && f.params.len() == 3);
    for (hook, plain, takes, args) in [
        ("on_bar", has_on_bar, takes_strategy, ""),
        ("on_tick", has_on_tick, tick_takes_strategy, ""),
        ("on_stop", has_on_stop, stop_takes_strategy, ""),
        ("on_feed_status", has_on_feed_status, feed_takes_strategy, "status"),
        ("on_trading_status", has_on_trading_status, trading_takes_strategy, "status"),
    ] {
        let with =
            if args.is_empty() { "strategy".to_string() } else { format!("strategy, {args}") };
        if plain && takes {
            return Err(ScriptError::plain(format!(
                "a script defines {hook} once: `fn {hook}({args})` or `fn {hook}({with})`"
            )));
        }
        if takes && !takes_strategy {
            return Err(ScriptError::plain(format!(
                "`fn {hook}({with})` needs `fn on_bar(strategy)`: the strategy object is the \
                 order language's, which a script enters through its bar hook"
            )));
        }
    }
    Ok(Hooks {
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
        declares_defaults: defines("defaults", &[]),
        declares_inputs,
        declares_trades,
    })
}

/// A Rhai compile or setup error, surfaced from [`RhaiStrategy::compile`]. `Display` is the
/// underlying `rhai` error's rendered message; the failing LINE and COLUMN are carried TYPED ([`Self::line`],
/// [`Self::diagnostic`]), read off rhai's own `Position`, so a caller that points an author at the line never parses
/// the rendered text — and no `rhai` type leaks through this crate's public API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    /// rhai's full rendering, position suffix included.
    message: String,
    /// The 1-based line of the innermost failing position, when rhai knows one.
    line: Option<u32>,
    /// The 1-based column of that position, when rhai knows one.
    column: Option<u32>,
    /// The innermost error's own words WITHOUT its `(line N, position M)` suffix.
    summary: String,
}

impl ScriptError {
    /// An error with no source position (a setup failure this crate words itself).
    pub(crate) fn plain(message: String) -> Self {
        Self { summary: message.clone(), message, line: None, column: None }
    }

    /// An error this crate words itself, at a place in the script, rendered as rhai renders its own.
    fn at(summary: &str, pos: rhai::Position) -> Self {
        Self::positioned(format!("{summary} ({pos})"), pos, summary.into())
    }

    /// rhai's `message`, at `pos`, its words `summary`.
    fn positioned(message: String, pos: rhai::Position, summary: String) -> Self {
        let place = |at: Option<usize>| at.and_then(|n| u32::try_from(n).ok());
        Self { message, line: place(pos.line()), column: place(pos.position()), summary }
    }

    /// The 1-based line the script failed on, when rhai reported one.
    pub fn line(&self) -> Option<u32> {
        self.line
    }

    /// The failure in the script's own words, without the position suffix [`Self::line`] carries.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// **The failure as the one row a check of authored text answers** (u29), the shape a Rust build's rows have
    /// too: its line and column, its words ([`Self::summary`]) and no file, since a script is checked as one text.
    /// No path of the machine that checked is in it: rhai names none.
    #[must_use]
    pub fn diagnostic(&self) -> vike_utility::errors::SourceDiagnostic {
        vike_utility::errors::SourceDiagnostic {
            file: None,
            line: self.line,
            column: self.column,
            severity: vike_utility::errors::DiagnosticSeverity::Error,
            message: self.summary.clone(),
            code: None,
        }
    }
}

impl From<rhai::ParseError> for ScriptError {
    fn from(e: rhai::ParseError) -> Self {
        Self::positioned(e.to_string(), e.position(), e.err_type().to_string())
    }
}

impl From<Box<rhai::EvalAltResult>> for ScriptError {
    /// The INNERMOST error is the one the author must fix (a failure inside a function the script
    /// called renders first, then the call site), so its position and words are the ones carried.
    fn from(e: Box<rhai::EvalAltResult>) -> Self {
        let inner = e.unwrap_inner();
        let pos = if inner.position().is_none() { e.position() } else { inner.position() };
        let text = inner.to_string();
        let summary = match text.strip_suffix(&format!(" ({})", inner.position())) {
            Some(bare) if !inner.position().is_none() => bare.to_string(),
            _ => text,
        };
        Self::positioned(e.to_string(), pos, summary)
    }
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ScriptError {}

/// The forms a script defines the status hook `hook` in (`on_feed_status`, `on_trading_status`):
/// `(fn hook(status), fn hook(strategy, status))`. The status is the hook's own argument, whatever the
/// script names it; any other shape would never be called, so it is refused, `what` naming what it hears.
fn status_hook_forms(ast: &rhai::AST, hook: &str, what: &str) -> Result<(bool, bool), ScriptError> {
    let (mut plain, mut takes) = (false, false);
    for f in ast.iter_functions().filter(|f| f.name == hook) {
        match f.params.as_slice() {
            [status] if *status != "strategy" => plain = true,
            ["strategy", _] => takes = true,
            _ => {
                return Err(ScriptError::plain(format!(
                    "{hook} hears {what}: `fn {hook}(status)`, or `fn {hook}(strategy, status)` \
                     beside `fn on_bar(strategy)`"
                )));
            }
        }
    }
    Ok((plain, takes))
}

/// A compiled Rhai script mounted as a `Strategy<B>`. Holds its own resource-limited `rhai::Engine`
/// alongside the compiled `AST` and `SharedContext` (never a borrowed `&mut B` — see `context.rs`'s module
/// doc), plus which of `on_start`/`on_bar`/`on_tick`/`on_feed_status`/`on_stop` the script actually defines (an undefined
/// hook is a no-op, never a call attempt) and the fail-safe consecutive-error counter.
///
/// It names no broker: it is a `Strategy<B>` for EVERY `B: OrderBroker` (the order seam, for both kinds of hook: a
/// script whose `on_bar` takes `strategy` (the module doc) is a `Strategy<B>` through `vike_tactics::RuleRun`, and
/// the zero-argument hooks only read), so one value mounts where the strategy object must serve every lifetime of a
/// broker that borrows (the live core's `Box<dyn for<'a> Strategy<LiveBroker<'a>>>`). Nothing here stores a broker.
/// A read that names no broker (`inputs`, `failures`, ...) is asked as `Strategy::<B>::inputs(&s)` by a caller holding
/// the type, with the broker it mounts on.
pub struct RhaiStrategy {
    /// The script, until one whose `on_bar` takes `strategy` meets its first bar (the bar names the
    /// symbol `RuleRun` trades): from then on `run` holds it.
    script: Option<Script>,
    run: Option<RuleRun<Script>>,
    /// `fn inputs()`'s names (`crate::tactics::inputs_of`), read once at compile: `Strategy::inputs`.
    inputs: Vec<String>,
    /// `fn trades()`'s symbols (`crate::tactics::trades_of`), read once at compile: `RuleRun::trades`.
    trades: Vec<String>,
    /// The mount's own symbol ([`Self::mounted_on`]), the one `RuleRun` trades as its own; `None` takes
    /// the first bar's.
    own: Option<String>,
    /// The size an entry stating none takes ([`Self::trade_size`]): `vike_tactics::RuleRun::trade_size`.
    trade_size: vike_model::TradeSize,
}

/// The compiled script, which of its hooks it defines, and the fail-safe.
struct Script {
    engine: rhai::Engine,
    /// Shared by every strategy built from one parse (`parsed::RhaiStrategyAst`).
    ast: std::sync::Arc<rhai::AST>,
    /// The AST's top level (anything outside a `fn`), evaluated EXACTLY ONCE by `compile` via
    /// `Engine::run_ast_with_scope` — holds whatever that one-time run declared (a top-level
    /// `const`, typically). `run_hook` clones this on every call rather than mutating it in
    /// place, so a hook body's own local variables never accumulate here across bars.
    scope: rhai::Scope<'static>,
    ctx: SharedContext,
    has_on_start: bool,
    has_on_bar: bool,
    has_on_stop: bool,
    /// The script defines `fn on_tick()`: the quote lane reaches it ([`TICK_HOOK_MIN_MS`]); a script without it
    /// pays one bool on the quote the mount already hears.
    has_on_tick: bool,
    /// The event time of the quote the last `on_tick` ran on ([`TICK_HOOK_MIN_MS`]).
    last_tick_at: Option<i64>,
    /// A bar has been entered ([`Script::enter_bar`]): every hook that takes `strategy` runs from then on, also in a
    /// run built before it to load a restart's book ([`RhaiStrategy::start_run`]).
    entered: bool,
    /// The hook errors IN A ROW, reset by a hook that returns: the fail-safe's count.
    errors: u32,
    /// Every hook error of the script's life (`Strategy::failures`), and `disabled`: the fail-safe
    /// tripped and every later hook is a no-op.
    failures: StrategyFailures,
    /// `fn on_bar(strategy)`: the order language's bar hook (`vike_tactics::Rule::on_bar`).
    takes_strategy: bool,
    /// `fn on_tick(strategy)` (only beside `takes_strategy`): a sampled quote's pass of the language.
    tick_takes_strategy: bool,
    /// `fn on_stop(strategy)` (only beside `takes_strategy`): a pass of the language as the strategy stops.
    stop_takes_strategy: bool,
    /// `fn after_fill(strategy)` (`vike_tactics::Rule::after_fill`), only beside `takes_strategy`.
    has_after_fill: bool,
    /// `fn on_feed_status(status)`: every feed-health change, on the global reads.
    has_on_feed_status: bool,
    /// `fn on_feed_status(strategy, status)` (only beside `takes_strategy`): a pass of the language.
    feed_takes_strategy: bool,
    /// `fn on_trading_status(status)`: every change of the account's right to trade, on the global reads.
    has_on_trading_status: bool,
    /// `fn on_trading_status(strategy, status)` (only beside `takes_strategy`): a pass of the language.
    trading_takes_strategy: bool,
    /// `fn on_order_resized(order, asked, sent)`: an account rule's cut of an order, on the global reads.
    has_on_order_resized: bool,
    /// `fn defaults()`'s map (`vike_tactics::Rule::defaults`), `RuleDefaults::PLAIN` without one.
    header: RuleDefaults,
}

impl RhaiStrategy {
    /// Compiles `src` into a mounted strategy, with no `param()` overrides (every `param(name,
    /// default)` call resolves to its own `default`). Delegates to [`Self::compile_with_params`]
    /// with an empty override map.
    pub fn compile(src: &str) -> Result<Self, ScriptError> {
        Self::compile_with_params(src, indexmap::IndexMap::new())
    }

    /// Like [`Self::compile`], but injects `overrides` for `param(name, default)` calls BEFORE the
    /// one-time top-level run — so a swept value is baked into the persisted `scope` (and thus
    /// visible for the strategy's whole lifetime), not merely applied per hook call. Fails on a
    /// Rhai parse/compile error and on a removed order function (the module doc); which hooks the
    /// script defines is detected via
    /// `AST::iter_functions` (a 0-arg `fn on_bar()` etc.) so a hook the script never wrote is
    /// skipped entirely at run time rather than attempted and failing.
    pub fn compile_with_params(
        src: &str,
        overrides: indexmap::IndexMap<String, f64>,
    ) -> Result<Self, ScriptError> {
        Self::compile_with_indicators(src, overrides, &[])
    }

    /// Like [`Self::compile_with_params`], but also binds `indicators` — USER-written indicators
    /// loaded from `user_data/indicators/` — as zero-argument host functions, so a script can call
    /// `my_thing()` beside the built-in `sma()`.
    ///
    /// Each is fed the current bar exactly once per bar through the same cache the built-ins use.
    /// A name that would shadow a built-in indicator or a host verb is SKIPPED here (see
    /// `engine::user::user_indicator_conflict`, which the loader is expected to have already surfaced to
    /// the author) — so a conflicting file yields a function-not-found at the call site rather than
    /// silently redefining `sma`.
    pub fn compile_with_indicators(
        src: &str,
        overrides: indexmap::IndexMap<String, f64>,
        indicators: &[crate::RhaiIndicator],
    ) -> Result<Self, ScriptError> {
        let (ctx, engine) = parsed::engine_of(overrides, indicators);
        let ast = engine.compile(src).map_err(ScriptError::from)?;
        Self::mounted(ctx, engine, std::sync::Arc::new(ast))
    }

    /// The symbol the MOUNT trades, which a script whose `on_bar` takes `strategy` trades as its own
    /// from its first bar on, whichever symbol that bar is: on a mount that declares legs
    /// (`fn trades()`) the first bar may be a leg's. A live mount states it; without it (a backtest)
    /// the run's own symbol is its first bar's.
    #[must_use]
    pub fn mounted_on(mut self, symbol: &str) -> Self {
        self.own = Some(symbol.to_string());
        self
    }

    /// The size an entry or a free order stating none takes: the strategy's `size` setting as its host resolved
    /// it from the run and the file's header (`vike_model::TradeSize::resolve`); without it,
    /// `vike_model::TRADE_SIZE_DEFAULT`, 10% of equity. The script reads it nowhere: its entries take it.
    #[must_use]
    pub fn trade_size(mut self, size: vike_model::TradeSize) -> Self {
        self.trade_size = size;
        self
    }

    /// Whether the script places its orders through `fn on_bar(strategy)`: then every hook that takes
    /// `strategy` runs from its first bar on, so an engine that calls no `on_bar` (a tick replay) runs
    /// none of them, and places nothing. A run on such a lane refuses the script by this.
    pub fn places_orders_from_bars(&self) -> bool {
        self.run.is_some() || self.script.as_ref().is_some_and(|s| s.takes_strategy)
    }

    /// The script, wherever it is held.
    fn script(&mut self) -> &mut Script {
        match (&mut self.run, &mut self.script) {
            (Some(run), _) => run.rule_mut(),
            (None, Some(script)) => script,
            (None, None) => unreachable!("a RhaiStrategy holds its script, or the run holding it"),
        }
    }

    /// Moves the script into its `RuleRun`, trading `own` as its own symbol: at its first bar, or, on a mount that
    /// names its symbol, when a restart's book is loaded ([`Strategy::load_state`]), so the fills and ends the core
    /// delivers before that bar reach the book. Its `strategy` hooks still run from the first bar on
    /// ([`Script::entered`]).
    fn start_run(&mut self, own: &str) {
        if let Some(script) = self.script.take() {
            script.ctx.write().unwrap().reads.name_own(own);
            let run = RuleRun::new(script, vike_marketdata::Symbol::new(own));
            self.run = Some(run.trades(&self.trades).trade_size(self.trade_size));
        }
    }
}

impl Script {
    /// The global reads a hook sees (`position()`, `price()` and the rest), taken from the broker
    /// before it runs.
    fn snapshot<B: OrderBroker>(&self, broker: &B) {
        let mut g = self.ctx.write().unwrap();
        // Only ask the broker for a per-symbol read when the bar names a symbol. Before the first bar
        // arrives (e.g. inside `on_start`) none does: leave `position`/`price` at their prior value (the
        // `ScriptContext::new()` default of `0.0` on the very first call), as a pre-trade `on_start`
        // legitimately has no position or price yet. The bar's symbol is asked its id by its handle
        // (`OrderBroker::symbol_id`); one outside the broker's universe reads as not traded.
        if let Some(symbol) = g.current_bar.symbol.filter(|s| !s.is_empty()) {
            let id = broker.symbol_id(symbol).unwrap_or(vike_model::SymbolId::UNTRADED);
            g.position = broker.position(id);
            g.price = broker.price(id);
        }
        g.equity = broker.equity();
        g.index = broker.index() as i64;
        g.now = broker.now();
        // the MOUNT-WIDE status, what its orders are judged against (`OrderBroker::trading_status(None)`)
        g.trading_status = broker.trading_status(None);
    }

    /// The bar a hook reads (`close()` and the rest), and a fresh indicator feed for it.
    fn enter_bar(&mut self, bar: &Bar) {
        self.entered = true;
        let mut g = self.ctx.write().unwrap();
        g.current_bar = bar.clone();
        g.fed_this_bar.clear();
    }

    /// A hook's error: counted, logged, its orders dropped, and the script disabled after 10 in a row.
    /// The strategy clock is the last snapshot's: every hook takes one from its broker before it runs.
    fn fail(&mut self, name: &str, e: &rhai::EvalAltResult) {
        self.errors += 1;
        tracing::warn!(
            script_error = %e,
            hook = name,
            "rhai hook errored; emitting no orders this bar"
        );
        if self.errors >= 10 {
            self.failures.disabled = true;
            tracing::error!("rhai strategy disabled after 10 consecutive errors");
        }
        let at = {
            let mut g = self.ctx.write().unwrap();
            g.calls.clear();
            g.now
        };
        self.failures.record(Some(at), &format!("{name}: {e}"));
    }

    /// Runs the hook `name(strategy, args..)` of a script on the order language: the reads from
    /// `strategy`, the call, then what it recorded replayed onto `strategy` (`crate::tactics`).
    /// Fail-safe as [`Script::run_hook`]: an error issues nothing.
    fn run_rule(&mut self, name: &str, strategy: &mut Tactics<'_>, args: impl rhai::FuncArgs) {
        if self.failures.disabled {
            return;
        }
        {
            let mut g = self.ctx.write().unwrap();
            crate::tactics::snapshot(&mut g.reads, strategy);
            g.calls.clear();
        }
        let mut call_scope = self.scope.clone();
        let options = rhai::CallFnOptions::default().eval_ast(false).rewind_scope(false);
        let mut call = vec![rhai::Dynamic::from(crate::tactics::Handle(self.ctx.clone()))];
        args.parse(&mut call);
        // `Dynamic`, not `()`: a hook may end on a builder chain, whose value is that builder
        let res = self.engine.call_fn_with_options::<rhai::Dynamic>(
            options,
            &mut call_scope,
            &self.ast,
            name,
            call,
        );
        if let Err(e) = res {
            self.fail(name, &e);
            return;
        }
        self.errors = 0;
        let calls = std::mem::take(&mut self.ctx.write().unwrap().calls);
        crate::tactics::replay(strategy, calls);
    }

    /// Snapshot reads -> call the named fn with `args` (`()` for a zero-argument hook, `(status,)` for
    /// `on_feed_status`). It places no order (the order functions were
    /// removed: the module doc). Fail-safe: a script error is logged and swallowed (no panic);
    /// 10 consecutive errors self-disable the strategy for the rest of its life.
    ///
    /// Calls with `eval_ast(false)` so the AST's top level (already run exactly once in
    /// `compile`) never re-executes here (see the module doc). The scope passed in is a fresh
    /// CLONE of the persisted `self.scope` (which holds whatever the one-time top-level run
    /// declared, e.g. a `const`), not `self.scope` itself: cloning means a hook body's own
    /// `let`-declared locals live only for this one call and are dropped with the clone, never
    /// accumulating in `self.scope` across bars, while the top-level `const` is still visible
    /// because it was already in the scope BEFORE this call's clone was taken. `rewind_scope`
    /// is left at `false` to mirror the reviewed guidance but is moot here either way:
    /// `call_scope` is discarded when this function returns regardless of that flag.
    fn run_hook<B: OrderBroker>(&mut self, name: &str, broker: &mut B, args: impl rhai::FuncArgs) {
        if self.failures.disabled {
            return;
        }
        self.snapshot(broker);
        let mut call_scope = self.scope.clone();
        let options = rhai::CallFnOptions::default().eval_ast(false).rewind_scope(false);
        let res =
            self.engine.call_fn_with_options::<()>(options, &mut call_scope, &self.ast, name, args);
        if let Err(e) = res {
            self.fail(name, &e);
            return;
        }
        self.errors = 0;
    }
}

/// The order language's view of a script whose `on_bar` takes `strategy`.
impl Rule for Script {
    fn defaults(&self) -> RuleDefaults {
        self.header
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, _bar: &Bar) {
        self.run_rule("on_bar", strategy, ());
    }

    /// `_bar` is what `close()` and the rest already read: the run hands `RuleRun::on_fill`'s last
    /// closed bar, the one `RhaiStrategy::on_bar` last entered.
    fn after_fill(&mut self, strategy: &mut Tactics<'_>, _bar: &Bar) {
        if self.has_after_fill && self.entered {
            self.run_rule("after_fill", strategy, ());
        }
    }
}

impl<B: OrderBroker> Strategy<B> for RhaiStrategy {
    /// The names the script's `fn inputs()` declares (decision 0271); none without one.
    fn inputs(&self) -> Vec<String> {
        self.inputs.clone()
    }

    /// What its hooks hear, off the hooks the script defines ([`hooks`]): quotes only with an `fn on_tick` (either
    /// form, `Strategy::on_tick_quote`), its fills and its orders' ends only in the order language
    /// (`fn on_bar(strategy)`: its `RuleRun` holds the book; a modify our gate refused comes with the ends,
    /// `vike_model::StrategyHears::ORDER_ENDS`), and no trade, book, mark, reference quote, flow or order update (no
    /// hook of a script reaches one).
    fn hears(&self) -> vike_model::StrategyHears {
        use vike_model::StrategyHears as H;
        let script = match (&self.run, &self.script) {
            (Some(run), _) => run.rule(),
            (None, Some(script)) => script,
            (None, None) => return H::ALL,
        };
        let mut hears = H::ALL.without(
            H::TICKS.with(H::MARKS).with(H::REFERENCE_QUOTES).with(H::FLOW).with(H::ORDER_UPDATES),
        );
        if script.has_on_tick || script.tick_takes_strategy {
            hears = hears.with(H::QUOTES);
        }
        if !script.takes_strategy {
            hears = hears.without(H::FILLS.with(H::ORDER_ENDS));
        }
        hears
    }

    /// The symbols the script's `fn trades()` declares (`vike_tactics::RuleRun::trades`); none without one.
    fn symbols(&self) -> Vec<String> {
        self.trades.clone()
    }

    /// The commission `fn defaults()` states (`crate::tactics::defaults_of`'s `commission` map), before
    /// and after the first bar moves the script into its `RuleRun`; none without one.
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        match (&self.run, &self.script) {
            (Some(run), _) => Strategy::<B>::commission_stated(run),
            (None, Some(script)) => script.header.commission.schedule(),
            (None, None) => None,
        }
    }

    /// The slippage `fn defaults()` states (`crate::tactics::defaults_of`'s `slippage` map), before
    /// and after the first bar moves the script into its `RuleRun`; none without one.
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        match (&self.run, &self.script) {
            (Some(run), _) => Strategy::<B>::stated_slippage(run),
            (None, Some(script)) => script.header.slippage.table(),
            (None, None) => None,
        }
    }

    fn on_start(&mut self, broker: &mut B) {
        let script = self.script();
        if script.has_on_start {
            script.run_hook("on_start", broker, ());
        }
    }

    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        let script = self.script();
        if !script.has_on_bar && !script.takes_strategy {
            return;
        }
        script.enter_bar(bar);
        if script.has_on_bar {
            script.run_hook("on_bar", broker, ());
            return;
        }
        // `fn on_bar(strategy)`: inside the language's one wrapper from the first bar, trading the
        // mount's symbol, else the one that bar names
        if self.run.is_none() {
            let own = self.own.as_deref().or(bar.symbol.as_deref()).unwrap_or_default().to_string();
            self.start_run(&own);
        }
        let Some(run) = self.run.as_mut() else { return };
        run.rule_mut().snapshot(broker);
        Strategy::<B>::on_bar(run, broker, bar);
    }

    /// **A script works by candles AND by ticks** (decision 0245): a script that defines `fn on_tick()` is run on
    /// the mount's quote lane, sampled at most once per [`TICK_HOOK_MIN_MS`] of event time, with `price()` the
    /// mark the engine prices against at that quote (the board already holds it), and the same reads as
    /// `on_bar()`; like it, it places no order. A one-sided or crossed quote runs nothing. ⚠ Indicators stream once per BAR: call
    /// them from `on_bar`, and read nothing but `price()`, `position()`, `equity()` and `now()` here (an
    /// indicator first called from `on_tick` is fed the last bar `on_bar` saw, or an empty one before any).
    /// A script that does not define the hook returns here on one bool.
    ///
    /// `fn on_tick(strategy)` (beside `fn on_bar(strategy)`) is the same hook in the order language:
    /// sampled the same way, from the run's first bar on (before it a quote runs nothing and spends
    /// no sample), its verbs lowered in a pass of `vike_tactics::RuleRun::pass` at the quote's time.
    fn on_tick_quote(&mut self, broker: &mut B, q: &TickQuote) {
        let script = self.script();
        if script.tick_takes_strategy && !script.entered {
            return;
        }
        if !(script.has_on_tick || script.tick_takes_strategy) || script.failures.disabled {
            return;
        }
        if !(q.bid.is_finite() && q.ask.is_finite() && q.bid > 0.0 && q.ask >= q.bid) {
            return;
        }
        let at = if q.timestamp > 0 { q.timestamp } else { broker.now() };
        if script
            .last_tick_at
            .is_some_and(|last| (0..TICK_HOOK_MIN_MS).contains(&at.saturating_sub(last)))
        {
            return;
        }
        script.last_tick_at = Some(at);
        if !script.tick_takes_strategy {
            if !q.symbol.is_empty() {
                // Before the first bar the script knows no symbol, and an order or a read needs one.
                let mut g = script.ctx.write().unwrap();
                if g.current_bar.symbol.is_none() {
                    g.current_bar.symbol = Some(q.symbol);
                }
            }
            script.run_hook("on_tick", broker, ());
            return;
        }
        let Some(run) = self.run.as_mut() else { return };
        run.rule_mut().snapshot(broker);
        run.pass(broker, at, |script, strategy| script.run_rule("on_tick", strategy, ()));
    }

    /// `fn on_stop(strategy)` is a pass of the language like any hook: its verbs reach the broker and meet the
    /// gate there (a mount the not-active policy stopped may close, never open: decision 0305), and at a
    /// backtest's end they land in a book no bar comes to. A run that never met a bar runs nothing.
    fn on_stop(&mut self, broker: &mut B) {
        let script = self.script();
        if script.has_on_stop {
            script.run_hook("on_stop", broker, ());
            return;
        }
        if !script.stop_takes_strategy || !script.entered {
            return;
        }
        let Some(run) = self.run.as_mut() else { return };
        run.rule_mut().snapshot(broker);
        let at = broker.now();
        run.pass(broker, at, |script, strategy| script.run_rule("on_stop", strategy, ()));
    }

    /// The feed's health (the module doc), on every change the engine hands: `fn on_feed_status(status)`
    /// on the global reads, placing no order; `fn on_feed_status(strategy, status)` in a pass of
    /// `vike_tactics::RuleRun::pass` at `broker.now()`, its orders lowered through the broker as every
    /// hook's are, from the run's first bar on (before it the run trades no symbol: nothing runs). A
    /// script that defines neither runs nothing. Every status, from before the first bar on and whether
    /// or not a hook runs, is what `feed_status()` reads from then on.
    fn on_feed_status(&mut self, broker: &mut B, status: FeedStatus) {
        let script = self.script();
        // one `Copy` value no panicking writer can tear: the poison is dropped (decision 0302)
        script.ctx.write().unwrap_or_else(std::sync::PoisonError::into_inner).feed_status = status;
        if script.has_on_feed_status {
            script.run_hook("on_feed_status", broker, (status,));
            return;
        }
        if !script.feed_takes_strategy || !script.entered {
            return;
        }
        let Some(run) = self.run.as_mut() else { return };
        run.rule_mut().snapshot(broker);
        let at = broker.now();
        run.pass(broker, at, |script, strategy| {
            script.run_rule("on_feed_status", strategy, (status,))
        });
    }

    /// The account's right to trade (the module doc), at the start and on every change, as
    /// `on_feed_status` runs: `fn on_trading_status(status)` on the global reads, placing no order;
    /// `fn on_trading_status(strategy, status)` in a pass of the language, from the run's first bar on. A
    /// script that defines neither returns here on two bools.
    fn on_trading_status(&mut self, broker: &mut B, status: &vike_model::TradingStatus) {
        let script = self.script();
        if script.has_on_trading_status {
            script.run_hook("on_trading_status", broker, (*status,));
            return;
        }
        if !script.trading_takes_strategy || !script.entered {
            return;
        }
        let Some(run) = self.run.as_mut() else { return };
        run.rule_mut().snapshot(broker);
        let at = broker.now();
        let status = *status;
        run.pass(broker, at, |script, strategy| {
            script.run_rule("on_trading_status", strategy, (status,))
        });
    }

    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        // A zero-argument hook observes fills through `position()`, with no fill callback (SP1). A
        // script whose `on_bar` takes `strategy` hands each to the language's book, and to its
        // `after_fill`, whose `position()` and the rest read after the fill.
        let Some(run) = self.run.as_mut() else { return };
        if run.rule().has_after_fill {
            run.rule_mut().snapshot(broker);
        }
        Strategy::<B>::on_fill(run, broker, fill);
    }

    /// The end of an order the language placed (only a script whose `on_bar` takes `strategy`
    /// places one) takes it off the language's book.
    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        if let Some(run) = self.run.as_mut() {
            Strategy::<B>::on_order_event(run, broker, event);
        }
    }

    /// An account rule of `[risk]` cut an order before it left (`Strategy::on_order_resized`):
    /// `fn on_order_resized(order, asked, sent)` on the global reads, placing no order, the order's id as an
    /// integer and both sizes; the language's own book hears it too.
    fn on_order_resized(
        &mut self,
        broker: &mut B,
        order: vike_model::OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        let script = self.script();
        if script.has_on_order_resized {
            let id = i64::try_from(order.get()).unwrap_or(i64::MAX);
            script.run_hook("on_order_resized", broker, (id, asked, sent));
        }
        if let Some(run) = self.run.as_mut() {
            Strategy::<B>::on_order_resized(run, broker, order, asked, sent);
        }
    }

    /// The language's book a restart keeps (`vike_tactics::RuleRun`'s), once the script runs in it; `None` before,
    /// which keeps the state the mount holds.
    fn save_state(&self) -> Option<vike_model::StrategyState> {
        self.run.as_ref().and_then(<RuleRun<Script> as Strategy<B>>::save_state)
    }

    /// A restart's book, loaded into the script's `RuleRun`, which a mount that names its symbol builds now
    /// (`RhaiStrategy::start_run`) so the fills and ends delivered before the first bar reach it. A script on the global
    /// reads keeps no book, nor does one whose mount names no symbol (a backtest's): each takes it as nothing.
    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        if let Some(own) = self.own.clone()
            && self.script.as_ref().is_some_and(|s| s.takes_strategy)
        {
            self.start_run(&own);
        }
        match self.run.as_mut() {
            Some(run) => Strategy::<B>::load_state(run, state),
            None => Ok(()),
        }
    }

    /// The fail-safe's account of the script's life: every hook error, the first ones' words, and
    /// whether it tripped (10 in a row: every later hook a no-op).
    fn failures(&self) -> StrategyFailures {
        match (&self.run, &self.script) {
            (Some(run), _) => run.rule().failures.clone(),
            (None, Some(script)) => script.failures.clone(),
            (None, None) => StrategyFailures::default(),
        }
    }
}

/// Compile `src` with no overrides and return the params it requested, in declaration order,
/// as `(name, default)` — for the sweep UI. Broker-agnostic: runs the top level (where `param()`
/// is called) without mounting a `Strategy<B>`. Every shape [`RhaiStrategy::compile`] refuses is
/// refused here, by the same judge ([`hooks`]), so the editor's compile dot says so.
pub fn discover_params(src: &str) -> Result<Vec<(String, f64)>, ScriptError> {
    let ctx = ScriptContext::new();
    let engine = build_engine(&ctx);
    let ast = engine.compile(src).map_err(ScriptError::from)?;
    hooks(&ast)?;
    let mut scope = rhai::Scope::new();
    engine.run_ast_with_scope(&mut scope, &ast).map_err(ScriptError::from)?;
    let g = ctx.read().unwrap();
    Ok(g.params_seen.iter().map(|(k, v)| (k.clone(), *v)).collect())
}

/// **Whether a Rhai strategy reads `value` under its param `key`**, the ONE law every door that hands a script its
/// params judges them by: a number, which `param(name, default)` takes as its override (an `f64`,
/// [`RhaiStrategy::compile_with_params`]); the trade size TABLE (`size`) and a cost param
/// (`vike_model::is_cost_key`), which the host reads for the script, never a `param()`. Anything else the script
/// never reads, so a door refuses it in its own words rather than run the script's default while its profile states
/// otherwise: the backtest's `[strategy.params]` and `[paramscan]` (`vike_backtest::run::profile::ProfileStrategy`)
/// the trading node's mount (`vike_tradehub::config::ProfileDaemon`) and the CLI's mount param write
/// (`vike-trader config profile mount set-param`).
pub fn param_read_by_script(key: &str, value: &vike_model::params::ParamValue) -> bool {
    value.as_f64().is_some() || vike_model::is_cost_key(key) || (key == "size" && value.is_table())
}

#[path = "strategy_tests.rs"]
#[cfg(test)]
mod strategy_tests;
