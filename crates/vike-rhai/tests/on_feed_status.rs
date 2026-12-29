//! The feed's health reaches a script as it reaches a Rust strategy (`vike_model::Strategy::on_feed_status`):
//! `fn on_feed_status(status)` hears every change in order on the global reads, `status` a typed
//! `FeedStatus`; `fn on_feed_status(strategy, status)` beside `fn on_bar(strategy)` places orders through the
//! broker, the same seam bytes as the same rule written in Rust; a script defining neither is untouched; any
//! other shape of the hook is refused at compile and by the check (`discover_params`) alike; `feed_status()`
//! reads the last status heard; an erroring status hook issues nothing and counts toward the fail-safe.
//!
//! The mock never fills, so the order form cancels its order and places it anew: each status is one placement.

use crate::strategy_reads::printed;
use vike_marketdata::Bar;
use vike_model::{FeedStatus, OrderBroker, OrderSide, Strategy, StrategyFailures};
use vike_rhai::RhaiStrategy;
use vike_rhai::test_support::{OrderBrokerMock, bar, drive};
use vike_tactics::{Rule, RuleDefaults, RuleRun, Tactics};

const SEQUENCE: [FeedStatus; 5] = [
    FeedStatus::Disconnected,
    FeedStatus::Stale,
    FeedStatus::Live,
    FeedStatus::Stale,
    FeedStatus::Live,
];

fn compile(src: &str) -> RhaiStrategy {
    RhaiStrategy::compile(src).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_status_hook_hears_every_change_in_order_on_the_global_reads() {
    let src = r#"fn on_bar() {}
fn on_feed_status(status) { print(`${status} ${status == FeedStatus::Live} ${price()}`); }"#;
    let mut strat = compile(src);
    let mut b = OrderBrokerMock::default();
    let ((), lines) = printed(|| {
        strat.on_feed_status(&mut b, FeedStatus::Disconnected);
        drive(&mut strat, &mut b, &[100.0]);
        for status in SEQUENCE {
            strat.on_feed_status(&mut b, status);
        }
    });
    assert_eq!(
        lines,
        [
            "Disconnected false 0.0",
            "Disconnected false 100.0",
            "Stale false 100.0",
            "Live true 100.0",
            "Stale false 100.0",
            "Live true 100.0",
        ],
        "every change, in order, before the first bar too"
    );
    assert!(b.seam.is_empty(), "the one-form hook places no order");
    assert_eq!(Strategy::<OrderBrokerMock>::failures(&strat), StrategyFailures::default());
}

/// The rule [`ORDERS`] spells, with nothing to do on a bar.
struct Quiet;

impl Rule for Quiet {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }
    fn on_bar(&mut self, _: &mut Tactics<'_>, _: &Bar) {}
}

/// [`ORDERS`] written in Rust: the same verbs, in a pass of the same wrapper, from the first bar on.
#[derive(Default)]
struct Twin {
    run: Option<RuleRun<Quiet>>,
    heard: Vec<FeedStatus>,
}

impl Strategy<OrderBrokerMock> for Twin {
    fn on_bar(&mut self, broker: &mut OrderBrokerMock, bar: &Bar) {
        let run = self.run.get_or_insert_with(|| {
            RuleRun::new(Quiet, vike_marketdata::Symbol::new("X"))
                .trade_size(vike_model::order_units(1.0))
        });
        Strategy::on_bar(run, broker, bar);
    }
    fn on_feed_status(&mut self, broker: &mut OrderBrokerMock, status: FeedStatus) {
        let Some(run) = self.run.as_mut() else { return };
        self.heard.push(status);
        let at = broker.now();
        run.pass(broker, at, |_, strategy| {
            // "f" was one name for either side: each side is its own name now
            strategy.cancel(OrderSide::Long);
            strategy.cancel(OrderSide::Short);
            let (side, qty) = match status {
                FeedStatus::Disconnected => (OrderSide::Short, 1.0),
                FeedStatus::Stale => (OrderSide::Short, 2.0),
                FeedStatus::Live => (OrderSide::Long, 3.0),
            };
            strategy.order(side).label("f").size(qty);
        });
    }
}

const ORDERS: &str = r#"fn on_bar(strategy) {}
fn on_feed_status(strategy, status) {
    print(status);
    strategy.cancel(Long);
    strategy.cancel(Short);
    if status == FeedStatus::Live {
        strategy.order(Long).label("f").size(3.0);
    } else if status == FeedStatus::Stale {
        strategy.order(Short).label("f").size(2.0);
    } else {
        strategy.order(Short).label("f").size(1.0);
    }
}"#;

/// A status before the first bar, the bar, then [`SEQUENCE`]: what reached the broker.
fn feed(s: &mut impl Strategy<OrderBrokerMock>) -> Vec<(String, i32, f64)> {
    let mut b = OrderBrokerMock::default();
    s.on_feed_status(&mut b, FeedStatus::Disconnected);
    b.bars.push(bar(100.0));
    s.on_bar(&mut b, &bar(100.0));
    for status in SEQUENCE {
        s.on_feed_status(&mut b, status);
    }
    b.seam
}

/// Before the first bar the order form runs nothing (the run trades no symbol yet), as its Rust twin; from
/// it on, every status is heard in order and its order reaches the broker, the seam the Rust rule writes.
#[test]
fn the_order_form_places_through_the_broker_as_its_rust_twin_does() {
    let mut twin = Twin::default();
    let rust = feed(&mut twin);
    let mut script = compile(ORDERS);
    let (rhai, lines) = printed(|| feed(&mut script));

    assert_eq!(rhai, rust, "the same seam, label for label");
    let heard: Vec<String> = twin.heard.iter().map(|s| format!("{s:?}")).collect();
    assert_eq!(lines, heard, "the same statuses heard, in order");
    assert_eq!(heard, ["Disconnected", "Stale", "Live", "Stale", "Live"]);
    let orders: Vec<_> = rhai.iter().map(|(_, side, qty)| (*side, *qty)).collect();
    assert_eq!(orders, [(-1, 1.0), (-1, 2.0), (1, 3.0), (-1, 2.0), (1, 3.0)]);
}

/// A script that defines neither form runs exactly as without the statuses: the same seam, the same lines.
#[test]
fn a_script_without_the_hook_is_unchanged() {
    for src in [
        r#"fn on_bar(strategy) { print("b"); strategy.order(Long.part(index())).label("b" + index()); }"#,
        r#"fn on_start() { print("s"); } fn on_bar() { print(`b ${price()}`); }"#,
    ] {
        let run = |statuses: &[FeedStatus]| {
            let mut strat = compile(src);
            let mut b = OrderBrokerMock::default();
            let ((), lines) = printed(|| {
                strat.on_start(&mut b);
                for &c in &[100.0, 101.0] {
                    statuses.iter().for_each(|&s| strat.on_feed_status(&mut b, s));
                    drive(&mut strat, &mut b, &[c]);
                }
                statuses.iter().for_each(|&s| strat.on_feed_status(&mut b, s));
            });
            (b.seam, lines, Strategy::<OrderBrokerMock>::failures(&strat))
        };
        let quiet = run(&[]);
        assert!(!quiet.1.is_empty(), "the script ran: {src}");
        assert_eq!(run(&SEQUENCE), quiet, "{src}");
    }
}

/// The hook's two shapes are the only ones: any other would never be called, so it is refused at compile
/// with both; the order form needs `fn on_bar(strategy)`, and a hook is defined one way. **The check
/// refuses what the mount refuses**: `discover_params` (the editor's dot, MCP's `validate_strategy`, the
/// authoring loop) answers each with the mount's own words, the other hooks' shapes included.
#[test]
fn a_hook_of_another_shape_is_refused_at_compile_and_by_the_check() {
    let shape = "on_feed_status hears the feed's status";
    for (src, words) in [
        ("fn on_bar(strategy) {} fn on_feed_status() {}", shape),
        ("fn on_bar(strategy) {} fn on_feed_status(strategy) {}", shape),
        ("fn on_bar(strategy) {} fn on_feed_status(s, status) {}", shape),
        (
            "fn on_bar(strategy) {} fn on_feed_status(s) {} fn on_feed_status(strategy, s) {}",
            "a script defines on_feed_status once",
        ),
        (
            "fn on_bar() {} fn on_feed_status(strategy, status) {}",
            "`fn on_feed_status(strategy, status)` needs `fn on_bar(strategy)`",
        ),
        ("fn on_bar() {} fn on_bar(strategy) {}", "a script defines on_bar once"),
        ("fn on_tick(strategy) {}", "`fn on_tick(strategy)` needs `fn on_bar(strategy)`"),
        ("fn on_bar() {} fn inputs() { [] }", "`fn inputs()` needs `fn on_bar(strategy)`"),
        ("fn on_start(strategy) {}", "on_start takes no `strategy`"),
    ] {
        let mounted = RhaiStrategy::compile(src).err().expect(src);
        assert!(mounted.summary().contains(words), "{src}: {mounted}");
        let checked = vike_rhai::discover_params(src).expect_err(src);
        assert_eq!(checked, mounted, "the check and the mount refuse {src} alike");
    }
    compile("fn on_feed_status(s) {}");
    assert!(vike_rhai::discover_params("fn on_feed_status(s) {}").is_ok());
}

/// `feed_status()` reads the last status heard, `FeedStatus::Live` before any (an engine tells a
/// change, never a start), so the bar hook can stay out of the market while the feed is down, a
/// status before the first bar included.
#[test]
fn feed_status_keeps_the_bar_hook_out_of_the_market_while_the_feed_is_down() {
    let src = r#"fn on_bar(strategy) {
    if feed_status() != FeedStatus::Live { return; }
    strategy.order(Long.part(index())).label("b" + index());
}"#;
    let mut strat = compile(src);
    let mut b = OrderBrokerMock::default();
    drive(&mut strat, &mut b, &[100.0]);
    assert_eq!(b.seam.len(), 1, "Live before any status: the first bar trades");
    strat.on_feed_status(&mut b, FeedStatus::Stale);
    drive(&mut strat, &mut b, &[101.0, 102.0]);
    assert_eq!(b.seam.len(), 1, "stale: no bar trades");
    strat.on_feed_status(&mut b, FeedStatus::Live);
    drive(&mut strat, &mut b, &[103.0]);
    assert_eq!(b.seam.len(), 2, "live again: the next bar trades");

    let mut early = compile(src);
    let mut b = OrderBrokerMock::default();
    early.on_feed_status(&mut b, FeedStatus::Disconnected);
    drive(&mut early, &mut b, &[100.0]);
    assert!(b.seam.is_empty(), "a status before the first bar is read at it");
}

/// The one-form hook beside `fn on_bar(strategy)` (the script then held inside the order language's
/// run) hears every status, before the first bar and after, and its reads are the global ones.
#[test]
fn the_status_hook_beside_the_order_form_hears_every_change() {
    let src = r#"fn on_bar(strategy) { strategy.order(Long.part(index())).label("b" + index()); }
fn on_feed_status(status) { print(`${status} ${price()}`); }"#;
    let mut strat = compile(src);
    let mut b = OrderBrokerMock::default();
    let ((), lines) = printed(|| {
        strat.on_feed_status(&mut b, FeedStatus::Stale);
        drive(&mut strat, &mut b, &[100.0]);
        strat.on_feed_status(&mut b, FeedStatus::Disconnected);
        strat.on_feed_status(&mut b, FeedStatus::Live);
    });
    assert_eq!(lines, ["Stale 0.0", "Disconnected 100.0", "Live 100.0"]);
    assert_eq!(b.seam.len(), 1, "the bar's order, and nothing from the status hook");
}

/// A status hook that errors issues nothing (what the order form recorded before the error is
/// dropped) and counts toward the fail-safe: ten in a row disable the script, whose later hooks run
/// nothing. The one-form hook's error counts the same.
#[test]
fn a_status_hook_that_errors_issues_nothing_and_counts_toward_the_fail_safe() {
    let src = r#"fn on_bar(strategy) {}
fn on_feed_status(strategy, status) { strategy.order(Long).label("f"); throw "down"; }"#;
    let mut strat = compile(src);
    let mut b = OrderBrokerMock::default();
    drive(&mut strat, &mut b, &[100.0]);
    for _ in 0..9 {
        strat.on_feed_status(&mut b, FeedStatus::Disconnected);
    }
    let failures = Strategy::<OrderBrokerMock>::failures(&strat);
    assert_eq!((failures.count, failures.disabled), (9, false));
    strat.on_feed_status(&mut b, FeedStatus::Disconnected);
    let failures = Strategy::<OrderBrokerMock>::failures(&strat);
    assert_eq!((failures.count, failures.disabled), (10, true), "ten in a row disable it");
    assert!(failures.messages[0].contains("on_feed_status"), "{:?}", failures.messages);
    strat.on_feed_status(&mut b, FeedStatus::Live);
    assert_eq!(Strategy::<OrderBrokerMock>::failures(&strat).count, 10, "disabled: it ran no more");
    assert!(b.seam.is_empty(), "an erroring hook issued nothing");

    let mut plain = compile(r#"fn on_feed_status(status) { throw "down"; }"#);
    plain.on_feed_status(&mut b, FeedStatus::Stale);
    assert_eq!(Strategy::<OrderBrokerMock>::failures(&plain).count, 1);
}
