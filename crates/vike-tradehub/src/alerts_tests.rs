use super::*;
use vike_alerting::{AlertRule, Compare, RuleTrigger};

/// The tradehub's alert line, exactly as it was before the sink became `vike_alerting::LogSink`
/// (B34): `warn`, `"ALERT: {body}"`, the fields `rule`, `title` and `ts_ms`, and this module's
/// target (the record is written at this daemon's callsite).
#[test]
fn the_alert_line_is_a_warn_with_the_title() {
    let alert = FiredAlert {
        rule_id: "r1".into(),
        title: "BTC breakout".into(),
        body: "binance BTCUSDT crossed above 100000".into(),
        ts_ms: 42,
        targets: vike_alerting::AlertTargets::default(),
        error: None,
    };
    let ((), events) = vike_log::capture::captured(|| LOG_SINK.deliver(&alert));
    let [line] = events.as_slice() else { panic!("one line per alert: {events:?}") };
    assert_eq!(line.level, tracing::Level::WARN);
    assert_eq!(line.message, "ALERT: binance BTCUSDT crossed above 100000");
    let fields: Vec<(&str, &str)> =
        line.fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(fields, [("rule", "r1"), ("title", "BTC breakout"), ("ts_ms", "42")]);
    assert_eq!(line.target, "vike_tradehub::alerts");
}

/// **A rule aimed at a webhook target this node does not configure is OFF at mount, said at `error`**; a rule
/// naming a configured target and one naming none mount as written.
#[test]
fn a_rule_for_a_webhook_target_that_is_not_configured_is_refused_at_mount() {
    let rule = |id: &str, targets: &[&str]| {
        let mut rule = AlertRule::new(id, RuleTrigger::OrderRejected);
        rule.targets.webhooks = targets.iter().map(|t| (*t).to_string()).collect();
        rule
    };
    let set = AlertRuleSet {
        rules: vec![rule("told", &["telegram"]), rule("nowhere", &["webhook"]), rule("log", &[])],
        ..Default::default()
    };
    let telegram = || {
        vec![WebhookConfig {
            name: "telegram".into(),
            kind: vike_alerting::WebhookKind::Telegram {
                token: "not-a-token".into(),
                chat_id: "1".into(),
            },
        }]
    };
    let (mount, events) = vike_log::capture::captured(|| maybe_mount(Some(set), telegram));
    let mount = mount.expect("enabled rules mount");
    let enabled: Vec<(&str, bool)> =
        mount.rules().iter().map(|r| (r.id.as_str(), r.enabled)).collect();
    assert_eq!(enabled, [("told", true), ("nowhere", false), ("log", true)]);
    let [line] = events.as_slice() else { panic!("one line for the one refusal: {events:?}") };
    assert_eq!(line.level, tracing::Level::ERROR);
    assert_eq!(line.field("rule"), Some("nowhere"));
    assert_eq!(line.field("targets"), Some("webhook"));
}

#[test]
fn the_gate_is_closed_for_every_unconfigured_shape() {
    // no file at all
    assert!(maybe_mount(None, Vec::new).is_none());
    // a file with zero rules
    assert!(maybe_mount(Some(AlertRuleSet::default()), Vec::new).is_none());
    // a file whose only rule is disabled
    let mut disabled = AlertRule::new("p", RuleTrigger::Drawdown { fraction: 0.1 });
    disabled.enabled = false;
    let set = AlertRuleSet { rules: vec![disabled], ..Default::default() };
    assert!(maybe_mount(Some(set), Vec::new).is_none());
}

/// **A held-alert rule naming no real divergence kind is OFF at load, said at `error`** (B1.03: the kind
/// is the model's word, the variant name); a real kind and a rule naming none load as written, and the
/// file is not rewritten. Through `load_rules`, the daemon's one door.
#[test]
fn a_reconcile_rule_naming_an_unknown_divergence_kind_is_refused_at_load() {
    let held = |id: &str, kind: Option<&str>| {
        AlertRule::new(
            id,
            RuleTrigger::ReconciliationAlert { divergence_kind: kind.map(str::to_string) },
        )
    };
    let set = AlertRuleSet {
        rules: vec![
            held("real", Some("PositionDrift")),
            held("typo", Some("PostionDrift")),
            held("any", None),
        ],
        ..Default::default()
    };
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("rules.json");
    vike_alerting::persist::save_path(&set, &path).expect("the rules file is written");
    let written = std::fs::read(&path).expect("the file reads");
    let (loaded, events) = vike_log::capture::captured(|| load_rules(&path));
    let loaded = loaded.expect("the file loads");
    let enabled: Vec<(&str, bool)> =
        loaded.rules.iter().map(|r| (r.id.as_str(), r.enabled)).collect();
    assert_eq!(enabled, [("real", true), ("typo", false), ("any", true)]);
    let [line] = events.as_slice() else { panic!("one line for the one refusal: {events:?}") };
    assert_eq!(line.level, tracing::Level::ERROR);
    assert_eq!(line.field("rule"), Some("typo"));
    assert!(
        line.message.contains("`PostionDrift`") && line.message.contains("PositionDrift,"),
        "{}",
        line.message
    );
    assert_eq!(std::fs::read(&path).expect("the file reads"), written, "the file is not rewritten");
}

#[test]
fn one_enabled_rule_mounts_and_counts_both_ways() {
    let mut disabled = AlertRule::new("d", RuleTrigger::OrderRejected);
    disabled.enabled = false;
    let set = AlertRuleSet {
        rules: vec![
            AlertRule::new(
                "p",
                RuleTrigger::Price {
                    venue: "binance".into(),
                    symbol: "BTCUSDT".into(),
                    comparison: Compare::Above,
                    level: 100.0,
                },
            ),
            disabled,
        ],
        ..Default::default()
    };
    let mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule mounts");
    assert_eq!(mount.rule_count(), 2, "both rules loaded");
    assert_eq!(mount.enabled_count(), 1, "only one can fire");
}

/// ⚠ **A THIRD PARTY moving money in a shared venue account must not fire a drawdown rule.**
/// The the CI box shape (2026-08-17): a bybit block that `VIKE_RECONCILE=1` flipped to
/// `Authoritative` by adopting the SHARED UNIFIED account's 53647.10600813 USDT
/// `walletBalance`, next to paper mounts. `equity_total` carries that wallet, so a withdrawal
/// collapses it with no trading behind it at all.
///
/// ⚠ **MOVED here from `crates/vike-alerting/src/evaluation.rs` on 2026-09-23**, with the conversion
/// it guards. That crate no longer sees a `CoreSnapshot`, so the distinction this test turns on
/// — `Portfolio::drawdown_curve` against `equity_total`, two numbers its own aggregation law
/// computes — cannot be expressed there at all: an evaluator handed a plain `f64` can only be
/// shown to read back what it was given. Here it is a property of `SnapshotView`.
///
/// This test FAILS if the conversion reads the wrong field: 31000 is 43% off a 54647 peak.
#[test]
fn a_venue_wallet_movement_with_no_trading_behind_it_never_fires() {
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("d", RuleTrigger::Drawdown { fraction: 0.10 })],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");

    // The daemon's own book is FLAT and stays flat: no position, no fill, no commission, no funding.
    let flat = |wallet: f64| {
        let mut s =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        s.portfolio.capital_base = 1_000.0;
        s.portfolio.venues = vec![
            vike_execution::VenueBlock { venue: vike_model::Venue::Binance, ..Default::default() },
            vike_execution::VenueBlock {
                venue: vike_model::Venue::Bybit,
                // `balance_mode` deliberately unset (`Delta`, the `Default`): `pnl_total` is
                // MODE-BLIND — that is exactly the property under test, and it means the guard
                // does not depend on correctly classifying the block.
                balance: wallet,
                equity: wallet,
                ..Default::default()
            },
        ];
        s.portfolio.equity_total = wallet + 1_000.0;
        s
    };

    assert!(mount.on_snapshot(&flat(53_647.10600813), 1).is_empty(), "peak established, flat");
    assert!(
        mount.on_snapshot(&flat(30_000.0), 2).is_empty(),
        "a 23647 wallet withdrawal is 43% off the equity TOTAL and must fire nothing: the \
         daemon traded nothing, so its own curve never moved"
    );
}

/// The other half, and the one that must NOT be lost in the process: a real loss on the
/// daemon's OWN book still fires, at the configured fraction of its own capital — even while a
/// large adopted wallet sits beside it making the loss look like noise in `equity_total`.
///
/// Also MOVED from `vike-alerting` with the conversion. It FAILS if the conversion reads the
/// total: a 250 loss is 25% of the daemon's 1000 of book but 0.46% of a 54647 total.
#[test]
fn a_real_loss_on_the_daemons_own_book_still_fires_beside_a_large_wallet() {
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("d", RuleTrigger::Drawdown { fraction: 0.20 })],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");

    let book = |own_pnl: f64| {
        let mut s =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        s.portfolio.capital_base = 1_000.0;
        s.portfolio.venues = vec![vike_execution::VenueBlock {
            venue: vike_model::Venue::Bybit,
            balance: 53_647.10600813,
            unrealized: own_pnl,
            equity: 53_647.10600813 + own_pnl,
            ..Default::default()
        }];
        s.portfolio.equity_total = 53_647.10600813 + own_pnl;
        s
    };

    assert!(mount.on_snapshot(&book(0.0), 1).is_empty(), "flat: peak = 1000");
    let fired = mount.on_snapshot(&book(-250.0), 2);
    assert_eq!(fired.len(), 1, "a 25% loss of the daemon's own capital must fire a 20% rule");
    assert!(fired[0].body.contains("own-PnL drawdown 25.00%"), "body: {}", fired[0].body);
    assert!(fired[0].body.contains("capital_base 1000"), "body names the base: {}", fired[0].body);
}

/// ⚠ **The alert watches a currency group the primary curve cannot see** (decision 0183, item 13): the
/// core's latch trips the whole node when ANY group breaches, and the snapshot carries the other groups'
/// curve and peak (`Portfolio::group_curves`). The primary (dollar) group is flat; the EUR group is 30%
/// under its own peak. FAILS if the conversion does not hand the rule the group curves.
#[test]
fn a_breach_of_another_currency_group_fires_the_alert() {
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("d", RuleTrigger::Drawdown { fraction: 0.20 })],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    let snap = |eur_curve: f64| {
        let mut s =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        s.portfolio.capital_base = 1_000.0;
        s.portfolio.venues = vec![vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            ..Default::default()
        }];
        s.portfolio.group_curves = vec![vike_execution::GroupCurve {
            currency: "EUR".into(),
            base: 1_000.0,
            curve: eur_curve,
            peak: 1_000.0,
        }];
        s
    };
    assert!(mount.on_snapshot(&snap(1_000.0), 1).is_empty(), "both groups flat");
    let fired = mount.on_snapshot(&snap(700.0), 2);
    assert_eq!(fired.len(), 1, "the EUR group is 30% under its own peak");
    assert!(fired[0].body.contains("EUR group 30.00%"), "body: {}", fired[0].body);
}

/// **A restart under water: the alert measures from the latch's peak.** Capital base 1000, curve 800 at the
/// first reading. The latch seeds its peak at `max(base, curve)` = 1000 and reads 20%; the rule took the first
/// curve it saw as its peak and read 0%, so the node sat liquidate-only under a silent 10% rule. Its row of
/// `Portfolio::group_curves` is the peak; with no row (no `max_drawdown`, or before the first sweep) the rule
/// keeps its session peak, and a curve above the row (a new high since the last sweep) is no drawdown.
#[test]
fn a_restart_under_water_measures_the_drawdown_from_the_latchs_peak() {
    let rule = || AlertRuleSet {
        rules: vec![AlertRule::new("d", RuleTrigger::Drawdown { fraction: 0.10 })],
        ..Default::default()
    };
    let snap = |realized: f64, latch_peak: Option<f64>| {
        let mut s =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        s.portfolio.capital_base = 1_000.0;
        s.portfolio.venues = vec![vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            realized_pnl: realized,
            ..Default::default()
        }];
        s.portfolio.group_curves = latch_peak
            .map(|peak| vike_execution::GroupCurve {
                currency: vike_execution::Interned::default(),
                base: 1_000.0,
                curve: 1_000.0 + realized,
                peak,
            })
            .into_iter()
            .collect();
        s
    };

    let mut mount = maybe_mount_with_sinks(Some(rule()), Vec::new()).expect("one rule");
    let fired = mount.on_snapshot(&snap(-200.0, Some(1_000.0)), 1);
    assert_eq!(fired.len(), 1, "the latch reads 20% here, so a 10% rule fires");
    assert!(fired[0].body.contains("own-PnL drawdown 20.00%"), "body: {}", fired[0].body);
    assert!(mount.on_snapshot(&snap(-200.0, Some(1_000.0)), 2).is_empty(), "one per episode");

    // No row: the latch is unarmed, and the first curve the rule sees is its peak, as before.
    let mut unarmed = maybe_mount_with_sinks(Some(rule()), Vec::new()).expect("one rule");
    assert!(unarmed.on_snapshot(&snap(-200.0, None), 1).is_empty());
    assert_eq!(unarmed.on_snapshot(&snap(-400.0, None), 2).len(), 1, "25% under the 800");

    // A new high since the latch's last sweep is not a drawdown from the older peak.
    let mut high = maybe_mount_with_sinks(Some(rule()), Vec::new()).expect("one rule");
    assert!(high.on_snapshot(&snap(500.0, Some(1_000.0)), 1).is_empty());
}

/// ⚠ **Four paper accounts at 100,000 do not dilute the alert either** (REVIEW-1D finding 1): the published
/// `capital_base` adds their seeds (401,000), the latch's row holds the demo's own 1,000; a 260 loss is 26% of the
/// latch's curve and fires a 25% rule, naming the latch's base. FAILS if the curve is read from the totals.
#[test]
fn a_demo_loss_beside_four_paper_accounts_fires_on_the_latchs_curve() {
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("d", RuleTrigger::Drawdown { fraction: 0.25 })],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    let snap = |loss: f64| {
        let mut s =
            CoreSnapshot::empty("bybit", "ETHUSDT", vike_order_sessions::test_support::table());
        s.portfolio.capital_base = 401_000.0;
        s.portfolio.venues = vec![vike_execution::VenueBlock {
            venue: vike_model::Venue::Bybit,
            realized_pnl: -loss,
            ..Default::default()
        }];
        s.portfolio.group_curves = vec![vike_execution::GroupCurve {
            currency: vike_execution::Interned::default(),
            base: 1_000.0,
            curve: 1_000.0 - loss,
            peak: 1_000.0,
        }];
        s
    };
    assert!(mount.on_snapshot(&snap(0.0), 1).is_empty(), "flat");
    let fired = mount.on_snapshot(&snap(260.0), 2);
    assert_eq!(fired.len(), 1, "26% of the demo's own 1,000");
    assert!(fired[0].body.contains("capital_base 1000"), "body: {}", fired[0].body);
}

/// A conversion rate that is stale while a position is open in its currency (`QuoteRateView::held`, which the
/// engine sets only on a stale row) fires ONE alert; a stale rate nobody holds anything in fires nothing, and a
/// STOPPED account's retained block (its rate table frozen at the last publish) is not read as a live rate.
#[test]
fn a_stale_rate_under_a_held_position_fires_once_and_a_stopped_accounts_block_is_skipped() {
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("s", RuleTrigger::StaleRate)],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    let snap = |stale: bool, held: bool| {
        let mut s =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        s.portfolio.venues = vec![
            vike_execution::VenueBlock {
                venue: vike_model::Venue::Binance,
                route_key: vike_execution::testing::account_key("binance"),
                ..Default::default()
            },
            vike_execution::VenueBlock {
                venue: vike_model::Venue::Fxcm,
                route_key: vike_execution::testing::account_key("fxcm"),
                quote_rates_in: "EUR".into(),
                quote_rates: vec![vike_execution::QuoteRateView {
                    currency: "USD".into(),
                    rate: 0.862_069,
                    as_of_ms: 1,
                    stale,
                    held,
                }],
                ..Default::default()
            },
        ];
        s
    };
    assert!(mount.on_snapshot(&snap(false, false), 1).is_empty(), "fresh");
    assert!(mount.on_snapshot(&snap(true, false), 2).is_empty(), "stale, nothing held in it");
    let fired = mount.on_snapshot(&snap(true, true), 3);
    assert_eq!(fired.len(), 1);
    assert!(fired[0].body.contains("fxcm: 1 USD in EUR"), "body: {}", fired[0].body);
    assert!(mount.on_snapshot(&snap(true, true), 4).is_empty(), "one alert per episode");

    // a stopped account keeps its last block: its frozen stale row is history, not a live rate
    let stopped = [ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "fxcm",
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: "no credentials".into(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let mut quiet = maybe_mount_with_sinks(
        Some(AlertRuleSet {
            rules: vec![AlertRule::new("s", RuleTrigger::StaleRate)],
            ..Default::default()
        }),
        Vec::new(),
    )
    .expect("one enabled rule");
    assert!(quiet.on_snapshot_stopped(&snap(true, true), &stopped, 5).is_empty());
    assert_eq!(quiet.on_snapshot(&snap(true, true), 6).len(), 1, "running again: it counts");
}

/// **The journal fence's halt is ONE alert, at the first tick that sees it, routed to its rule's target**, its body
/// the core's own words; a fault that is not the fence's (a panic) raises none, decided on the typed fact.
#[test]
fn the_journal_fence_halt_fires_one_alert_with_the_cores_words() {
    let mut rule = AlertRule::new("halt", RuleTrigger::JournalFenceHalt);
    rule.targets.webhooks = vec!["webhook".into()];
    let set = AlertRuleSet { rules: vec![rule], ..Default::default() };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    let snap = |fence: bool, fault: Option<&str>| {
        let mut s =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        s.portfolio.venues = vec![vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            ..Default::default()
        }];
        s.journal_fence_halt = fence;
        s.fault = fault.map(str::to_string);
        s
    };
    assert!(mount.on_snapshot(&snap(false, None), 1).is_empty(), "healthy");
    assert!(mount.on_snapshot(&snap(false, Some("a panic")), 2).is_empty(), "not the fence's");
    let fired = mount.on_snapshot(&snap(true, Some("the journal wrote nothing")), 3);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].body, "trading HALTED: the journal wrote nothing");
    assert_eq!(fired[0].targets.webhooks, ["webhook"]);
    assert!(mount.on_snapshot(&snap(true, Some("the journal wrote nothing")), 4).is_empty());

    // A stall's halt that lifted itself (decision 0279's amendment of 2026-11-25): one alert per lift (the core
    // publishes a new value per lift), by the same rule, and the next halt is told again.
    let words: Arc<str> = Arc::from("halted at T, lifted at T2");
    let lifted = |halt: bool, fault: Option<&str>| {
        let mut s = snap(halt, fault);
        s.journal_fence_lifted = Some(Arc::clone(&words));
        s
    };
    let fired = mount.on_snapshot(&lifted(false, None), 5);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].body, "trading RESUMED: halted at T, lifted at T2");
    assert!(mount.on_snapshot(&lifted(false, None), 6).is_empty(), "once per lift");
    let fired = mount.on_snapshot(&lifted(true, Some("the journal stalled again")), 7);
    assert_eq!(fired.len(), 1, "the next halt is told again");
    assert_eq!(fired[0].body, "trading HALTED: the journal stalled again");
}

/// **Strategy mounts halted on accounts that do not run are ONE alert, at the first tick that sees them** (the
/// step-2b review's S5: such a node used to exit 78 and page once, and now starts): it names each account a mount
/// waits on (its placeholder block) and why, never the core's own `no-account` placeholder or a NOT RUNNING account
/// no mount waits on, and nothing for an account that started.
#[test]
fn the_mounts_halted_on_accounts_that_do_not_run_fire_one_alert_naming_them() {
    let mut rule = AlertRule::new("halted", RuleTrigger::MountsHalted);
    rule.targets.webhooks = vec!["telegram".into()];
    let set = AlertRuleSet { rules: vec![rule], ..Default::default() };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    // A placeholder is a STAND-IN under the key of the account it stands beside.
    let block = |key, stand_in| vike_execution::VenueBlock {
        venue: vike_model::Venue::Bybit,
        route_key: key,
        stand_in,
        ..Default::default()
    };
    let key = vike_execution::testing::account_key;
    let mut snap =
        CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        block(vike_core::NO_ACCOUNT_ROUTE_KEY, true),
        block(key("bybit"), true),
        block(key("okx"), false),
    ];
    let down = |venue: &str| {
        vike_tradehub_core::ArmingNotRunning {
            venue: venue.into(),
            account: vike_model::accounts::account_keys::AccountLabel::Default,
            tier: Some(vike_model::AccountTier::Demo),
            block: vike_model::ArmingBlock::NoCredentials,
        }
        .view()
    };
    assert!(mount.on_snapshot_stopped(&snap, &[], 1).is_empty(), "bybit started: no alert");
    let fired = mount.on_snapshot_stopped(&snap, &[down("bybit"), down("fxcm")], 2);
    assert_eq!(fired.len(), 1, "{fired:?}");
    assert!(
        fired[0].body.starts_with("strategy mounts HALTED: 1 account(s)")
            && fired[0].body.contains(&format!("bybit ({})", down("bybit").reason)),
        "{}",
        fired[0].body
    );
    assert_eq!(fired[0].targets.webhooks, ["telegram"]);
    assert!(mount.on_snapshot_stopped(&snap, &[down("bybit")], 3).is_empty(), "once");
}

/// **A sandboxed mount's crashes over the rule's `restarts`, and its stop, each fire once** (decision 0281): a
/// crash is one event whether the tick reads it `restarting` or `running` after it, a running mount that never
/// crashed is no alert, and the body names the mount and its one wording.
#[test]
fn a_sandboxed_mounts_restarts_over_the_limit_and_its_stop_each_fire_once() {
    use vike_tradehub_client::wire::MountSandboxWire;
    let rule = AlertRule::new("sandbox", RuleTrigger::MountSandbox { restarts: Some(1) });
    let set = AlertRuleSet { rules: vec![rule], ..Default::default() };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    let read = |state: &str, crashes: u32| {
        // The supervisor's note for a death the catalog names no closer, its words a `Text` param.
        let said =
            vike_errors_table::entry_of_word("tradehub_core.sandbox.said").expect("known").id;
        let says = (crashes > 0).then(|| {
            vike_errors::ErrorCode::of(said, [vike_errors::ParamValue::text("exit 101")]).into()
        });
        vec![("m1".to_string(), MountSandboxWire { state: state.into(), crashes, says })]
    };
    assert!(mount.on_sandboxes(&read("running", 0), 1).is_empty(), "running: no alert");
    assert!(mount.on_sandboxes(&read("restarting", 1), 2).is_empty(), "one crash: at the limit");
    let fired = mount.on_sandboxes(&read("running", 2), 3);
    assert_eq!(fired.len(), 1, "two crashes: over it, though the restart is over");
    assert_eq!(
        fired[0].body,
        "strategy mount m1: sandbox running, restarted after 2 crash(es): exit 101"
    );
    assert!(mount.on_sandboxes(&read("running", 2), 4).is_empty(), "the same crashes: once");
    let stopped = mount.on_sandboxes(&read("stopped", 5), 5);
    assert_eq!(stopped.len(), 1, "{stopped:?}");
    assert_eq!(stopped[0].body, "strategy mount m1: sandbox stopped: exit 101");
}

/// The drawdown rule keeps its session peak in the PRIMARY group's currency: the conversion hands the rule
/// that currency, so a primary that moves from the dollar group to a EUR one starts the peak over instead of
/// reading the dollar peak as a EUR drawdown (decision 0183, item 13).
#[test]
fn the_drawdown_peak_starts_over_when_the_primary_group_changes_currency() {
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("d", RuleTrigger::Drawdown { fraction: 0.20 })],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    let snap = |currency: &str, base: f64| {
        let mut s =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        s.portfolio.capital_base = base;
        s.portfolio.primary_currency_stated = Some(currency.into());
        s.portfolio.venues = vec![vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            ledger_currency: currency.into(),
            ..Default::default()
        }];
        s
    };
    assert!(mount.on_snapshot(&snap("", 50_000.0), 1).is_empty(), "a dollar peak of 50,000");
    assert!(
        mount.on_snapshot(&snap("EUR", 1_000.0), 2).is_empty(),
        "the EUR curve of 1,000 is not a 98% drawdown from a dollar peak"
    );
}

/// `Portfolio::group_curves` lists the PRIMARY group too (the summary line prints every group's base, curve
/// and peak), and the alert must not watch it a second time: the rule already reads that group through
/// `drawdown_curve`, which IS that row's curve once the latch has swept (the latch's own measure, paper engines
/// out of a real group's curve). A primary row 30% under its peak fires ONE alert, through the primary curve, and
/// none again in the episode. FAILS (two alerts) if the conversion hands the rule every row of `group_curves`.
#[test]
fn the_primary_groups_row_is_not_watched_a_second_time() {
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("d", RuleTrigger::Drawdown { fraction: 0.20 })],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), Vec::new()).expect("one enabled rule");
    let mut s =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    s.portfolio.capital_base = 1_000.0;
    s.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        ..Default::default()
    }];
    s.portfolio.group_curves = vec![vike_execution::GroupCurve {
        currency: vike_execution::Interned::default(),
        base: 1_000.0,
        curve: 700.0,
        peak: 1_000.0,
    }];
    let fired = mount.on_snapshot(&s, 1);
    assert_eq!(fired.len(), 1, "the primary is read once, through its own curve");
    assert!(fired[0].body.contains("own-PnL drawdown 30.00%"), "body: {}", fired[0].body);
    assert!(mount.on_snapshot(&s, 2).is_empty());
}

// ── a `Price` rule's price where the core holds no bar series of its pair (owner, 2026-11-15) ──────────────

/// A price source the tests script: the venues it runs a feed for, the last print and top it holds, and the
/// bar series it was asked to open.
#[derive(Default)]
struct Prices {
    feeds: Vec<&'static str>,
    trade: std::sync::Mutex<Option<f64>>,
    top: std::sync::Mutex<Option<(f64, f64)>>,
    asked: std::sync::Mutex<Vec<SeriesKey>>,
}
impl crate::server::symbol_admission::AccountReadiness for Prices {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}
impl SymbolAdmitter for Prices {
    fn price_source(&self, venue: vike_model::Venue) -> Result<(), String> {
        let venue = venue.word();
        if self.feeds.contains(&venue) {
            Ok(())
        } else {
            Err(format!("this node runs no price feed for {venue}"))
        }
    }
    fn admission(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Result<
        vike_execution::SymbolAdmission,
        vike_gatewayhub_client::trade::SymbolPropertiesRequestError,
    > {
        unreachable!("an alert asks no facts")
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(None)
    }
    fn last_trade(&self, _: vike_model::Venue, _: &str) -> Option<f64> {
        *self.trade.lock().unwrap()
    }
    fn top_of_book(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Option<(f64, f64)> {
        *self.top.lock().unwrap()
    }
    fn keep_bars(&self, wanted: &[SeriesKey]) {
        self.asked.lock().unwrap().extend_from_slice(wanted);
    }
}

/// A snapshot the core published (one venue block), with no bar series at all.
fn published() -> CoreSnapshot {
    let mut s =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    s.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        ..Default::default()
    }];
    s
}

fn price_rule(id: &str, venue: &str, symbol: &str, op: Compare) -> AlertRule {
    AlertRule::new(
        id,
        RuleTrigger::Price {
            venue: venue.into(),
            symbol: symbol.into(),
            comparison: op,
            level: 100.0,
        },
    )
}

fn mounted(rules: Vec<AlertRule>, prices: Option<Arc<Prices>>) -> AlertMount {
    let set = AlertRuleSet { rules, ..Default::default() };
    maybe_mount_with_sinks(Some(set), Vec::new())
        .expect("enabled rules")
        .with_prices(prices.map(|p| p as Arc<dyn SymbolAdmitter>))
}

/// **A pair the core holds no bar series of is never silent**: its `1m` bars are asked for at once (its venue
/// serves candles), and until they come the rule reads the last trade PRINT the lane delivered, then the
/// quote's SIDE for the crossing: the ask for `Above`, the bid for `Below`. With a quote of 99 / 101 both rules
/// at 100 fire, where its mid (100) crosses neither.
#[test]
fn a_pair_with_no_bar_series_reads_the_last_print_then_the_quotes_side_and_asks_for_its_bars() {
    let prices = Arc::new(Prices { feeds: vec!["binance"], ..Prices::default() });
    let mut mount = mounted(
        vec![price_rule("up", "binance", "ETHUSDT", Compare::Above)],
        Some(Arc::clone(&prices)),
    );
    *prices.trade.lock().unwrap() = Some(99.0);
    assert!(mount.on_snapshot(&published(), 1).is_empty(), "seeds at the print 99");
    assert_eq!(
        *prices.asked.lock().unwrap(),
        [vike_model::SeriesKey::from_words(vike_model::Venue::Binance.word(), "ETHUSDT", "1m")
            .expect("a series key")],
        "the pair's bars were asked for"
    );
    *prices.trade.lock().unwrap() = Some(101.0);
    let fired = mount.on_snapshot(&published(), 2);
    assert_eq!(fired.len(), 1, "the print crossed 100");
    assert!(fired[0].body.contains("(last 101)"), "{}", fired[0].body);

    let prices = Arc::new(Prices { feeds: vec!["binance"], ..Prices::default() });
    let mut mount = mounted(
        vec![
            price_rule("up", "binance", "SOLUSDT", Compare::Above),
            price_rule("down", "binance", "SOLUSDT", Compare::Below),
        ],
        Some(Arc::clone(&prices)),
    );
    *prices.top.lock().unwrap() = Some((100.0, 100.0));
    assert!(mount.on_snapshot(&published(), 1).is_empty(), "both seed at 100");
    *prices.top.lock().unwrap() = Some((99.0, 101.0));
    let fired: Vec<String> =
        mount.on_snapshot(&published(), 2).into_iter().map(|f| f.rule_id).collect();
    assert_eq!(fired, ["up", "down"], "the ask 101 crossed up, the bid 99 crossed down");
}

/// **A `Price` rule on a pair this node has NO price for is refused at creation, with the reason, and never
/// sits there dead**: a venue the node runs no feed for, a venue with no candles whose pair no lane delivers,
/// and (a node with no price source but its mounts) a pair no mount trades. A pair whose bars the core holds
/// stands. A refused rule stays off even once a price appears.
#[test]
fn a_price_rule_on_a_pair_with_no_price_is_refused_at_creation() {
    let prices = Arc::new(Prices { feeds: vec!["binance", "polymarket"], ..Prices::default() });
    let mut mount = mounted(
        vec![
            price_rule("kraken", "kraken", "XBTUSD", Compare::Above),
            price_rule("poly", "polymarket", "123456789012345678901", Compare::Above),
            price_rule("btc", "binance", "BTCUSDT", Compare::Above),
        ],
        Some(Arc::clone(&prices)),
    );
    let mut snap = published();
    snap.bars.insert(
        vike_model::SeriesKey::from_words("binance", "BTCUSDT", "1m").unwrap(),
        vike_execution::BarSeries {
            closed: Arc::new(vec![vike_marketdata::test_support::flat_bar_unit_volume(0, 99.0)]),
            forming: None,
        },
    );
    assert!(mount.on_snapshot(&snap, 1).is_empty());
    let refused: Vec<&str> = mount.refused().iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(refused, ["kraken", "poly"]);
    assert!(mount.refused()[0].1.contains("no price feed for kraken"), "{:?}", mount.refused());
    assert!(mount.refused()[1].1.contains("serves no trade candles"), "{:?}", mount.refused());
    assert_eq!(mount.enabled_count(), 1, "the refused rules are off");
    assert!(mount.on_snapshot(&snap, 2).is_empty());
    assert_eq!(mount.refused().len(), 2, "still no source: still off");

    let mut paper = mounted(vec![price_rule("eth", "binance", "ETHUSDT", Compare::Above)], None);
    assert!(paper.on_snapshot(&snap, 1).is_empty());
    assert_eq!(paper.refused().len(), 1, "no mount trades it and the node takes no other price");
}

/// **A `Price` rule on a symbol its venue does not list is refused at creation, naming the listed user names**
/// (REVIEW-FIX finding 8a; decision 0290): `okx BTCUSD`, where okx's kept list carries the user names `BTCUSDT` and
/// `BTCUSDT.P`, would sit on a lane that never delivers. A listed symbol stands, and a venue whose list this node
/// does not hold is not judged by it.
#[test]
fn a_price_rule_on_a_symbol_its_venue_does_not_list_is_refused_naming_the_spelling() {
    use vike_model::{Asset, Contract, ContractPerp, Instrument, Margining, Venue};
    let spot = |raw: &str, base: &str| {
        Instrument::new(Venue::Okx, raw, base, "USDT", Contract::CryptoSpot)
    };
    let swap = Contract::Perp(ContractPerp {
        margining: Margining::Linear,
        settle: Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    vike_catalog::hold_kept_list(
        "okx",
        vec![
            spot("BTC-USDT", "BTC"),
            Instrument::new(Venue::Okx, "BTC-USDT-SWAP", "BTC", "USDT", swap),
            spot("ETH-USDT", "ETH"),
        ],
    );
    let prices = Arc::new(Prices { feeds: vec!["okx", "binance"], ..Prices::default() });
    let mut mount = mounted(
        vec![
            price_rule("misspelled", "okx", "BTCUSD", Compare::Above),
            price_rule("listed", "okx", "ETHUSDT", Compare::Above),
            price_rule("no-list", "binance", "ETHUSDT", Compare::Above),
        ],
        Some(Arc::clone(&prices)),
    );
    assert!(mount.on_snapshot(&published(), 1).is_empty());
    let refused: Vec<&str> = mount.refused().iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(refused, ["misspelled"]);
    let why = &mount.refused()[0].1;
    assert!(
        why.starts_with(
            "okx's kept instrument list has no `BTCUSD` (it lists `BTCUSDT`, `BTCUSDT.P`)"
        ),
        "{why}"
    );
    assert!(mount.on_snapshot(&published(), 2).is_empty());
    assert_eq!(mount.refused().len(), 1, "still unlisted: still off");
}

/// **A refused rule switches back ON by itself once its pair has a price source, and the switch leaves every
/// other rule's state as it was.** The Polymarket token's lane starts delivering (its symbol was admitted): at
/// the next tick the rule is on again (said once), seeds on the print and fires on its next crossing; the BTC
/// rule, which seeded at 99 before the switch, still fires on its crossing to 101 in that same tick (a switch
/// that re-armed every rule would have re-seeded it at 101).
#[test]
fn a_refused_rule_switches_back_on_once_its_pair_has_a_price_source() {
    let prices = Arc::new(Prices { feeds: vec!["binance", "polymarket"], ..Prices::default() });
    let mut mount = mounted(
        vec![
            price_rule("poly", "polymarket", "123456789012345678901", Compare::Above),
            price_rule("btc", "binance", "BTCUSDT", Compare::Above),
        ],
        Some(Arc::clone(&prices)),
    );
    let at = |close: f64| {
        let mut snap = published();
        snap.bars.insert(
            vike_model::SeriesKey::from_words("binance", "BTCUSDT", "1m").unwrap(),
            vike_execution::BarSeries {
                closed: Arc::new(vec![vike_marketdata::test_support::flat_bar_unit_volume(
                    0, close,
                )]),
                forming: None,
            },
        );
        snap
    };
    let fired = |mount: &mut AlertMount, snap: &CoreSnapshot, now: i64| -> Vec<String> {
        mount.on_snapshot(snap, now).into_iter().map(|f| f.rule_id).collect()
    };
    assert!(fired(&mut mount, &at(99.0), 1).is_empty(), "btc seeds at 99");
    assert_eq!(mount.refused().len(), 1, "the token has no price source: refused");

    *prices.trade.lock().unwrap() = Some(99.0);
    assert_eq!(fired(&mut mount, &at(101.0), 2), ["btc"], "btc's state survived the switch");
    assert!(mount.refused().is_empty(), "the token's rule is back on");
    assert_eq!(mount.enabled_count(), 2);

    *prices.trade.lock().unwrap() = Some(101.0);
    assert_eq!(fired(&mut mount, &at(101.0), 3), ["poly"], "it seeded at 99, then crossed");
}

/// **An alert's price follows the owner's order and is NEVER a mid** (REVIEW-FIX finding 8b): the last trade price
/// (a forming bar that traded), then the bar close (a closed bar that traded), then the trade print, then the
/// quote's side; a bar folded from quote mids (no volume) and a forex venue's candles are never read. The
/// review's example: a cTrader EURUSD mid bar closing at 1.08500 beside a quote of 1.08495 / 1.08505 — the rule
/// `Above 1.08500` reads the ask 1.08505, not the bar's mid.
#[test]
fn an_alert_reads_the_last_trade_then_the_bar_close_then_the_print_then_the_quote_side_never_a_mid()
{
    use vike_marketdata::test_support::{flat_bar_unit_volume, flat_bar_zero_volume};
    let prices = Prices { feeds: vec!["binance", "ctrader"], ..Prices::default() };
    *prices.trade.lock().unwrap() = Some(102.0);
    *prices.top.lock().unwrap() = Some((103.0, 104.0));
    let series = |closed: vike_marketdata::Bar, forming: Option<vike_marketdata::Bar>| {
        vike_execution::BarSeries { closed: Arc::new(vec![closed]), forming }
    };
    let price = |snap: &CoreSnapshot, venue: &str, symbol: &str, op: Compare| {
        SnapshotView(snap, &[], Some(&prices as &dyn SymbolAdmitter)).last_price(venue, symbol, op)
    };

    let mut snap = published();
    let key = vike_model::SeriesKey::from_words("binance", "ETHUSDT", "1m").unwrap();
    snap.bars.insert(
        key,
        series(flat_bar_unit_volume(0, 100.0), Some(flat_bar_unit_volume(60_000, 101.0))),
    );
    assert_eq!(
        price(&snap, "binance", "ETHUSDT", Compare::Above),
        Some(101.0),
        "the forming trade"
    );
    snap.bars.insert(
        key,
        series(flat_bar_unit_volume(0, 100.0), Some(flat_bar_zero_volume(60_000, 99.0))),
    );
    assert_eq!(
        price(&snap, "binance", "ETHUSDT", Compare::Above),
        Some(100.0),
        "a forming bar that did not trade is passed over: the closed bar's close, before the print"
    );
    snap.bars.insert(key, series(flat_bar_zero_volume(0, 100.0), None));
    assert_eq!(
        price(&snap, "binance", "ETHUSDT", Compare::Above),
        Some(102.0),
        "a bar folded from mids is never read: the print"
    );
    *prices.trade.lock().unwrap() = None;
    assert_eq!(price(&snap, "binance", "ETHUSDT", Compare::Above), Some(104.0), "the ask");
    assert_eq!(price(&snap, "binance", "ETHUSDT", Compare::Below), Some(103.0), "the bid");

    // The review's example: a forex venue's mid bar (here even one with volume) is never the price.
    *prices.top.lock().unwrap() = Some((1.08495, 1.08505));
    let mut fx = published();
    fx.bars.insert(
        vike_model::SeriesKey::from_words("ctrader", "EURUSD", "1m").unwrap(),
        series(flat_bar_unit_volume(0, 1.08500), None),
    );
    assert_eq!(
        price(&fx, "ctrader", "EURUSD", Compare::Above),
        Some(1.08505),
        "the ask, not the mid"
    );
}
