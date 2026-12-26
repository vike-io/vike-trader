//! ⚠ **A user script's `print`/`debug` must never reach the HOST PROCESS'S STDOUT** — for both of
//! this crate's two engines.
//!
//! `rhai::Engine::new()` wires both hooks to `println!` (rhai-1.25.1 `src/engine.rs`'s `new`:
//! `engine.print = Some(Box::new(|s| println!("{s}")))`). This crate is embedded in binaries whose
//! stdout is a PROTOCOL: the backtesthub compiles a caller-supplied script in-process (its `CheckRhai`,
//! MCP's `validate_strategy`: `crates/vike-mcp/src/backtest_tools.rs`'s `tool_validate_strategy` →
//! [`vike_rhai::discover_params`]), and `vike-tradehub` — the daemon that signs real orders —
//! mounts a `RhaiStrategy` while keeping its own stdout for a newline-JSON control channel. So a
//! stray `print` is a malformed frame, not console noise.
//! `crates/vike-rhai/src/engine/host.rs`'s `redirect_script_output` is the fix and carries the full
//! argument; the study tier decided the same question first
//! (`crates/vike-study-runner/src/rhai_study/bind.rs`'s `build_engine`).
//!
//! ⚠ **The obvious version of this test is VACUOUS, twice over, and every assertion below is
//! paired against one of the two.**
//!
//! 1. *The harness never captures anything.* A subscriber that is not actually installed, a
//!    callsite whose interest was cached before it, a field name that does not match — all of them
//!    produce an empty capture, and "assert the capture is non-empty" would then be the only thing
//!    that ever fails. [`the_capture_harness_sees_an_event_emitted_directly`] plants a plain
//!    `tracing::info!` and proves the harness sees it.
//! 2. *The harness captures everything.* An assertion that "some event was recorded" would pass on
//!    a crate that logs anything at all for its own reasons.
//!    [`a_script_that_prints_nothing_records_nothing`] runs the same shape with the `print` removed
//!    and proves the capture is EMPTY, so a hit in the tests above is attributable to the `print`.
//!
//! Deliberately NOT asserted: that stdout stayed silent. Nothing in-process can observe the
//! `println!` a broken build would emit (libtest's capture is not readable from inside the test),
//! so the property is proven from the other side — the string arrived where it was routed — and
//! MUTATION is what closes the gap: delete the `redirect_script_output` call in `sandboxed_engine`
//! and these tests go red.
//!
//! The capture is `vike_log::capture::captured`, the workspace's one scoped `tracing` capture
//! (`vike-log`'s `test-support`, a dev edge). This file used to hand-roll a ~40-line collector to
//! spare the workspace a `tracing-subscriber` dev-dependency; the shared one is the same shape over
//! the same facade, plus the process-lifetime anchor that keeps a callsite another thread reached
//! first from emptying a capture — the second cause in point 1 above, which no collector can close
//! for itself.

use tracing::Level;
use vike_indicators::test_support::NextVec;

use vike_model::Strategy;
use vike_rhai::test_support::{OrderBrokerMock, bar};
use vike_rhai::{RhaiStrategy, ScriptOutput, compile_indicator};

/// The target `redirect_script_output` routes both hooks to. Spelled here rather than imported —
/// the constant is `pub(crate)`, and a test that read the value out of the code it is checking
/// would agree with any typo.
const TARGET: &str = "vike_rhai";

// -------------------------------------------------------------------------------------------
// the capture harness
// -------------------------------------------------------------------------------------------

/// One captured `tracing` event, flattened to what these tests assert on.
#[derive(Clone, Debug)]
struct RecordedEvent {
    target: String,
    level: Level,
    message: String,
    tier: String,
}

/// Runs `f` under `vike_log::capture::captured` — the workspace's one scoped capture, installed as
/// the THREAD's default — and flattens everything it recorded. `tier` is empty when an event
/// carries none, as it was when this file hand-rolled its own collector.
fn capture(f: impl FnOnce()) -> Vec<RecordedEvent> {
    let ((), events) = vike_log::capture::captured(f);
    events
        .into_iter()
        .map(|e| RecordedEvent {
            tier: e.field("tier").unwrap_or_default().to_string(),
            target: e.target,
            level: e.level,
            message: e.message,
        })
        .collect()
}

/// The one event a test expects, or a panic naming everything that WAS recorded — an empty capture
/// and a capture full of the wrong thing are different bugs and must not print the same way.
fn only(events: &[RecordedEvent]) -> &RecordedEvent {
    assert_eq!(
        events.len(),
        1,
        "expected exactly one recorded event, got {}: {events:?}",
        events.len()
    );
    &events[0]
}

// -------------------------------------------------------------------------------------------
// the two anti-vacuity controls
// -------------------------------------------------------------------------------------------

/// Control 1: the harness can see an event at all. Without this, every assertion below could be
/// satisfied only by the harness being broken in the same direction as the bug.
#[test]
fn the_capture_harness_sees_an_event_emitted_directly() {
    let events = capture(|| {
        tracing::info!(target: TARGET, tier = "control", "planted");
    });
    let e = only(&events);
    assert_eq!(e.target, TARGET);
    assert_eq!(e.level, Level::INFO);
    assert_eq!(e.message, "planted");
    assert_eq!(e.tier, "control");
}

/// Control 2: the harness is not simply recording whatever the crate does. The same compile with
/// no `print` in it records NOTHING, so a hit in the tests below is attributable to the `print`.
#[test]
fn a_script_that_prints_nothing_records_nothing() {
    let events = capture(|| {
        RhaiStrategy::compile(r#"fn on_bar(strategy) { strategy.order(Long).label("o"); }"#)
            .expect("compiles");
        compile_indicator("quiet", "fn on_bar(bar) { bar.close }").expect("compiles");
    });
    assert!(events.is_empty(), "nothing printed, so nothing should have been logged: {events:?}");
}

// -------------------------------------------------------------------------------------------
// the strategy engine (`engine/host.rs`'s `build_engine`)
// -------------------------------------------------------------------------------------------

/// A strategy's TOP LEVEL is where an author writes a diagnostic, and `compile` runs it exactly
/// once (`run_ast_with_scope`) — which is also the path `vike-mcp`'s `validate_strategy` tool
/// takes with its stdout mid-JSON-RPC-frame.
#[test]
fn a_strategy_top_level_print_goes_to_tracing() {
    let events = capture(|| {
        RhaiStrategy::compile(r#"print("top-level-hello"); fn on_bar() {}"#).expect("compiles");
    });
    let e = only(&events);
    assert_eq!(e.target, TARGET, "the whole surface lands on one target: {e:?}");
    assert_eq!(e.level, Level::INFO, "`print` is INFO; `debug` is DEBUG: {e:?}");
    assert_eq!(e.message, "top-level-hello");
    assert_eq!(e.tier, "strategy", "the tier field names which engine produced it: {e:?}");
}

/// ...and from inside a HOOK, which is the path that runs on a live venue: `vike-tradehub` mounts a
/// `RhaiStrategy` on the production core, and `on_bar` is called for every bar it trades.
///
/// The order is asserted too. Without it, a strategy that failed to run at all would produce the
/// same empty-stdout evidence this test is really about.
#[test]
fn a_strategy_hook_print_goes_to_tracing() {
    let src = r#"fn on_bar(strategy) { print("bar-hello"); strategy.order(Long).label("o"); }"#;
    let mut strat =
        RhaiStrategy::compile(src).expect("compiles").trade_size(vike_model::order_units(1.0));
    let mut b = OrderBrokerMock::default();
    let events = capture(|| strat.on_bar(&mut b, &bar(100.0)));

    let e = only(&events);
    assert_eq!(e.target, TARGET);
    assert_eq!(e.message, "bar-hello");
    assert_eq!(e.tier, "strategy");
    assert_eq!(b.orders(), vec![(1, 1.0)], "the hook really ran — the print is not from a failure");
}

/// `debug()` is rhai's SECOND stdout hook and a separate `Box` on the engine — a fix that set only
/// `on_print` would leave this one on `println!`. It lands at DEBUG, so an operator can keep
/// `print` visible without the firehose.
#[test]
fn a_strategy_debug_goes_to_tracing_at_debug_level() {
    let events = capture(|| {
        RhaiStrategy::compile(r#"debug("dbg-hello"); fn on_bar() {}"#).expect("compiles");
    });
    let e = only(&events);
    assert_eq!(e.target, TARGET);
    assert_eq!(e.level, Level::DEBUG, "`debug` must not be logged at INFO: {e:?}");
    assert!(e.message.contains("dbg-hello"), "the debugged value survives: {e:?}");
    assert_eq!(e.tier, "strategy");
}

/// **Inside a run's [`ScriptOutput`] neither hook reaches `tracing`** (the backtesthub's saved run): an engine built
/// inside the capture writes its top level, its hooks' `print` and its `debug` into that output, as lines, and the
/// capture records NOTHING. The same compile outside it is the control: [`a_strategy_top_level_print_goes_to_tracing`].
#[test]
fn inside_a_runs_script_output_a_print_is_its_line_and_never_a_log_event() {
    let output = ScriptOutput::default();
    let src = r#"print("top"); debug("dbg"); fn on_bar(strategy) { print("bar"); }"#;
    let mut b = OrderBrokerMock::default();
    let events = capture(|| {
        let mut strat = output.capture(|| {
            RhaiStrategy::compile(src).expect("compiles").trade_size(vike_model::order_units(1.0))
        });
        // A hook called after the capture ended still writes where its engine was built to.
        strat.on_bar(&mut b, &bar(100.0));
        output.capture(|| {
            compile_indicator("chatty", r#"print("ind"); fn on_bar(bar) { bar.close }"#)
                .expect("compiles")
        });
    });
    assert!(events.is_empty(), "nothing of the run's output is a log event: {events:?}");
    let file = String::from_utf8(output.file_bytes().expect("the run's output")).expect("text");
    let lines: Vec<&str> = file.lines().collect();
    assert_eq!(lines.len(), 4, "{file}");
    assert_eq!((lines[0], lines[2], lines[3]), ("top", "bar", "ind"), "{file}");
    assert!(lines[1].starts_with("[debug ") && lines[1].contains("dbg"), "{file}");
}

// -------------------------------------------------------------------------------------------
// the user-indicator engine (`indicator.rs`'s `indicator_engine`)
// -------------------------------------------------------------------------------------------

/// ⚠ **The engine that is easy to miss.** This crate builds TWO, and #1520 (the module-resolver
/// fix) is the precedent: the same default-engine capability had to be closed in both, separately.
/// A user indicator is also the LEAST reviewed script the crate compiles — it is picked up from
/// `user_data/indicators/`, not named in a profile.
#[test]
fn a_user_indicator_top_level_print_goes_to_tracing() {
    let events = capture(|| {
        compile_indicator("chatty", r#"print("ind-hello"); fn on_bar(bar) { bar.close }"#)
            .expect("compiles");
    });
    let e = only(&events);
    assert_eq!(e.target, TARGET);
    assert_eq!(e.level, Level::INFO);
    assert_eq!(e.message, "ind-hello");
    assert_eq!(e.tier, "indicator", "the tier names the OTHER engine: {e:?}");
}

/// ...and per bar, where a chatty indicator would otherwise write one stdout line for every bar of
/// every backtest. The returned value is asserted so an empty capture cannot be explained by the
/// indicator having faulted before reaching its `print`.
#[test]
fn a_user_indicator_on_bar_print_goes_to_tracing() {
    let mut indicator = compile_indicator("chatty", r#"fn on_bar(bar) { print("ind-bar"); 42.0 }"#)
        .expect("compiles");
    let events = capture(|| {
        assert_eq!(indicator.next_vec(&bar(100.0)), vec![42.0]);
    });
    let e = only(&events);
    assert_eq!(e.target, TARGET);
    assert_eq!(e.message, "ind-bar");
    assert_eq!(e.tier, "indicator");
    assert!(indicator.fault().is_none(), "the bar was clean: {:?}", indicator.fault());
}
