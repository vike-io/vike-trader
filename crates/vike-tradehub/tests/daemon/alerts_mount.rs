//! The headless alerting mount's contract: DEFAULT-OFF and byte-identical when unconfigured, and a
//! real fire reaching a real sink when it is.
//!
//! This drives the SAME public `vike_tradehub::alerts` seam the daemon's `main.rs` uses — `load_rules`
//! on a caller-resolved path, then `maybe_mount`/`maybe_mount_with_sinks`, then `on_snapshot` once
//! per summary tick — so what passes here is what the daemon does. Nothing here touches the network
//! (the webhook transport is never constructed; delivery is asserted through the in-process sink and
//! a counting double) and nothing reads process env, so it stays on the FAST CI lane.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use vike_alerting::{
    AlertRule, AlertRuleSet, AlertSink, Compare, FiredAlert, InProcessSink, RuleTrigger,
};
use vike_execution::CoreSnapshot;
use vike_order_sessions::test_support::{key, table};
use vike_tradehub::alerts::{load_rules, maybe_mount, maybe_mount_with_sinks};

/// A sink that only counts deliveries — the "was ANY sink touched?" witness for the OFF path.
#[derive(Clone, Default)]
struct CountingSink {
    n: Arc<AtomicUsize>,
}

impl AlertSink for CountingSink {
    fn deliver(&self, _alert: &FiredAlert) {
        self.n.fetch_add(1, Ordering::Relaxed);
    }
}

/// A snapshot whose newest bar of the watched pair closes at `px` (the last trade a `Price` rule reads), beside a
/// published MARK far from it that the rule must not read (owner, 2026-11-15) — the daemon's summary tick reads
/// exactly this shape.
fn snap_mark(px: f64) -> CoreSnapshot {
    let mut s = CoreSnapshot::empty("hyperliquid", "BTC", table());
    s.marks = vec![("hyperliquid".into(), "BTC".into(), 1.0)];
    let bar = |timestamp: i64, close: f64| {
        vike_marketdata::test_support::flat_bar_unit_volume(timestamp, close)
    };
    let series = |interval: &str| {
        vike_model::SeriesKey::from_words("hyperliquid", "BTC", interval).expect("a series")
    };
    s.bars.insert(
        series("1h"),
        vike_execution::BarSeries { closed: Arc::new(vec![bar(0, 5.0)]), forming: None },
    );
    s.bars.insert(
        series("1m"),
        vike_execution::BarSeries {
            closed: Arc::new(vec![bar(60_000, 6.0)]),
            forming: Some(bar(120_000, px)),
        },
    );
    s
}

/// A snapshot carrying an equity level (the drawdown latch's input).
/// A snapshot whose DRAWDOWN CURVE (`Portfolio::drawdown_curve` — the quantity
/// `RuleTrigger::Drawdown` reads) is `curve`: a fixed 1000 capital base plus one venue block
/// carrying the daemon's own realized PnL. `equity_total` is deliberately left at its default and
/// is NOT what feeds the rule — see `crates/vike-alerting/src/evaluation/snapshot.rs`'s `Drawdown` arm for why the cross-venue
/// equity total (which on a live mount includes the venue's whole-account wallet) stopped being the
/// source.
fn snap_equity(curve: f64) -> CoreSnapshot {
    let mut s = CoreSnapshot::empty("hyperliquid", "BTC", table());
    s.portfolio.capital_base = 1_000.0;
    s.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Hyperliquid,
        realized_pnl: curve - 1_000.0,
        ..Default::default()
    }];
    s
}

fn price_rule(id: &str, level: f64) -> AlertRule {
    AlertRule::new(
        id,
        RuleTrigger::Price {
            venue: "hyperliquid".into(),
            symbol: "BTC".into(),
            comparison: Compare::Above,
            level,
        },
    )
}

// ---- the DEFAULT-OFF gate ---------------------------------------------------------------------

/// No rules file ⇒ no rules ⇒ no mount, and NO sink is ever constructed or touched. This is the
/// byte-identical guarantee: the daemon's summary thread skips its `if let Some(..)` entirely.
#[test]
fn an_absent_rules_file_mounts_nothing_and_touches_no_sink() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("alerts.json");
    assert!(load_rules(&missing).is_none(), "a missing file is the OFF state, never an error");

    let counter = CountingSink::default();
    assert!(
        maybe_mount_with_sinks(load_rules(&missing), vec![Box::new(counter.clone())]).is_none(),
        "no rules ⇒ no engine mounted"
    );
    assert_eq!(counter.n.load(Ordering::Relaxed), 0, "nothing delivered on the OFF path");
}

/// A file that EXISTS but declares zero rules is equally OFF — and so is one whose every rule is
/// disabled. Both are shapes an operator lands on while editing, and neither may spawn an engine.
#[test]
fn an_empty_or_all_disabled_rules_file_mounts_nothing() {
    let dir = tempfile::tempdir().unwrap();

    let empty = dir.path().join("empty.json");
    std::fs::write(&empty, serde_json::to_string(&AlertRuleSet::default()).unwrap()).unwrap();
    let loaded = load_rules(&empty).expect("an empty rule set still parses");
    assert!(loaded.is_empty());
    assert!(maybe_mount(Some(loaded), Vec::new).is_none(), "zero rules ⇒ no engine");

    let off = dir.path().join("off.json");
    let mut rule = price_rule("p", 100.0);
    rule.enabled = false;
    let set = AlertRuleSet { rules: vec![rule], ..Default::default() };
    std::fs::write(&off, serde_json::to_string(&set).unwrap()).unwrap();
    let loaded = load_rules(&off).expect("a disabled rule still parses");
    assert_eq!(loaded.rules.len(), 1);
    assert!(maybe_mount(Some(loaded), Vec::new).is_none(), "no ENABLED rule ⇒ no engine");
}

/// A corrupt file must never brick the daemon: it loads as `None` (the OFF state), exactly like an
/// absent one. An operator's half-saved JSON cannot stop a trading node from starting.
#[test]
fn a_corrupt_rules_file_is_the_off_state_not_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("alerts.json");
    std::fs::write(&bad, "{ not valid json ]").unwrap();
    assert!(load_rules(&bad).is_none());
    assert!(maybe_mount(load_rules(&bad), Vec::new).is_none());
    // A file in an older build's words is refused the same way: OFF, and never written over.
    let old = r#"{"version":1,"rules":[{"id":"d","trigger":{"kind":"drawdown","pct":0.1}}]}"#;
    std::fs::write(&bad, old).unwrap();
    assert!(maybe_mount(load_rules(&bad), Vec::new).is_none());
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), old);
}

// ---- the ON path ------------------------------------------------------------------------------

/// The end-to-end headless path: a rules file on disk → `load_rules` → `maybe_mount` → the summary
/// tick's `on_snapshot` → a fired alert in a stubbed sink. No network, no GUI.
#[test]
fn a_rules_file_on_disk_fires_a_crossing_into_the_stubbed_sink() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alerts.json");
    let set = AlertRuleSet { rules: vec![price_rule("btc-100k", 100_000.0)], ..Default::default() };
    std::fs::write(&path, serde_json::to_string_pretty(&set).unwrap()).unwrap();

    let inbox = InProcessSink::new();
    let counter = CountingSink::default();
    let mut mount = maybe_mount_with_sinks(
        load_rules(&path),
        vec![Box::new(inbox.clone()), Box::new(counter.clone())],
    )
    .expect("one enabled rule mounts");
    assert_eq!(mount.rule_count(), 1);
    assert_eq!(mount.enabled_count(), 1);

    // Tick 1 seeds the prior sample (a rule can never fire on its first observation).
    assert!(mount.on_snapshot(&snap_mark(99_000.0), 1_000).is_empty());
    // Tick 2 crosses up → exactly one fire, delivered to BOTH sinks.
    let fired = mount.on_snapshot(&snap_mark(101_000.0), 2_000);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].rule_id, "btc-100k");
    let drained = inbox.drain();
    assert_eq!(drained.len(), 1, "the in-process sink received the alert");
    assert!(
        drained[0].body.contains("101000"),
        "the body carries the last price, not the published mark: {}",
        drained[0].body
    );
    assert_eq!(counter.n.load(Ordering::Relaxed), 1, "every registered sink saw it once");

    // Tick 3 stays above → edge-triggered, so no re-fire (the daemon ticks continuously).
    assert!(mount.on_snapshot(&snap_mark(102_000.0), 3_000).is_empty());
    assert_eq!(counter.n.load(Ordering::Relaxed), 1);
}

/// The second snapshot-driven trigger an unattended node actually wants: the equity-drawdown latch,
/// fed from the same tick. Proves `on_snapshot` covers more than price crossings.
#[test]
fn the_drawdown_latch_fires_from_the_same_snapshot_tick() {
    let inbox = InProcessSink::new();
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("drawdown", RuleTrigger::Drawdown { fraction: 0.10 })],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(inbox.clone())])
        .expect("an enabled drawdown rule mounts");

    assert!(mount.on_snapshot(&snap_equity(1_000.0), 1).is_empty(), "the peak is just seeded");
    assert_eq!(mount.on_snapshot(&snap_equity(880.0), 2).len(), 1, "12% off peak breaches 10%");
    assert!(mount.on_snapshot(&snap_equity(870.0), 3).is_empty(), "latched — no alert storm");
    assert_eq!(inbox.drain().len(), 1);
}

/// HONESTY GATE: a rule whose trigger has NO source in the daemon (a feed-health alert needs a feed transition
/// the headless daemon does not expose off-fold) still LOADS and still MOUNTS — it simply never fires from the
/// snapshot tick. This pins the documented "loads but is unfed" behavior so a future PR that wires feed health in has
/// a test to flip rather than a silent surprise (fills were the example until they were fed from the order rows).
#[test]
fn an_unfed_trigger_kind_mounts_but_never_fires_from_snapshots() {
    let counter = CountingSink::default();
    let set = AlertRuleSet {
        rules: vec![AlertRule::new(
            "any-feed",
            RuleTrigger::Feed { venue: None, state: vike_alerting::FeedState::Degraded },
        )],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(counter.clone())])
        .expect("enabled rules mount even when their input is unfed here");
    assert_eq!(mount.enabled_count(), 1);
    for tick in 1..=5 {
        assert!(
            mount.on_snapshot(&snap_mark(100.0 * tick as f64), tick).is_empty(),
            "a feed rule cannot fire from a snapshot"
        );
    }
    assert_eq!(counter.n.load(Ordering::Relaxed), 0, "no source ⇒ no delivery, never a fake one");
}

/// One order as the snapshot publishes it, on hyperliquid, in `status`, refused with `error`.
fn order(
    order_client_id: &str,
    status: vike_model::OrderStatus,
    error: Option<vike_errors::KeptError>,
) -> Arc<vike_execution::OrderView> {
    Arc::new(vike_execution::OrderView {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: vike_model::Venue::Hyperliquid.into(),
        account: None,
        symbol: "BTC".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        data_delay: None,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error,
        reduce_only: false,
        mount: None,
    })
}

/// **A venue's rejection reaches the alert engine ONCE, with the order, its venue and its `error`**: read off the
/// orders the snapshot publishes (an ended order stays listed for an hour), so the summary tick that already reads it
/// is the producer. A working or filled order is no refusal, and the next tick that still lists the rejected order
/// tells nothing again. The body is the alert's head; the refusal rides typed (`FiredAlert::error`), put into words at
/// send (`vike_tradehub::alerts::error_words`), and a rejection whose producer states no error carries none.
#[test]
fn a_rejected_order_fires_one_order_rejected_alert() {
    use vike_model::OrderStatus::{Accepted, Filled, Rejected};
    let inbox = InProcessSink::new();
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("rejects", RuleTrigger::OrderRejected)],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(inbox.clone())])
        .expect("an enabled rule mounts");
    let mut snap = snap_mark(100.0);
    snap.orders = vec![order("o-1", Accepted, None)];
    assert!(mount.on_snapshot(&snap, 1).is_empty(), "a working order is no refusal");

    let halted: Option<vike_errors::KeptError> =
        vike_model::RefusalOrderDenial::Halted.checked_error().map(Into::into);
    snap.orders = vec![order("o-1", Rejected, halted.clone()), order("o-2", Filled, None)];
    let said = |fired: Vec<FiredAlert>| {
        fired.into_iter().map(|f| (f.body, f.error.map(|e| e.code))).collect::<Vec<_>>()
    };
    assert_eq!(
        said(mount.on_snapshot(&snap, 2)),
        [("order o-1 on hyperliquid rejected".to_string(), halted)]
    );
    assert!(mount.on_snapshot(&snap, 3).is_empty(), "told once while the order is listed");
    assert_eq!(inbox.drain().len(), 1, "one alert reached the sink");

    snap.orders.push(order("o-3", Rejected, None));
    assert_eq!(
        said(mount.on_snapshot(&snap, 4)),
        [("order o-3 on hyperliquid rejected".to_string(), None)]
    );
}

/// **Every fill of a listed order reaches the alert engine as one `Fill` event**: the rise of the order's filled
/// quantity, at the price that moved its average, read off the orders the snapshot publishes. The first snapshot only
/// notes what was filled (a restored order's earlier fills are not told again), an order first listed later is told
/// whole, a tick with no rise tells nothing, and a rule scoped to another symbol is not told.
#[test]
fn a_fill_of_a_listed_order_fires_one_fill_alert_per_rise() {
    use vike_model::OrderStatus::{Filled, PartiallyFilled};
    let inbox = InProcessSink::new();
    let venue = RuleTrigger::Fill { venue: Some("hyperliquid".into()), symbol: None };
    let other_symbol = RuleTrigger::Fill { venue: None, symbol: Some("ETH".into()) };
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("fills", venue), AlertRule::new("eth", other_symbol)],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(inbox.clone())])
        .expect("an enabled rule mounts");
    let filled = |id: &str, status, qty: f64, average: f64| {
        let mut row = order(id, status, None);
        let view = Arc::make_mut(&mut row);
        (view.filled_qty, view.average_fill_price) = (qty, average);
        row
    };
    let mut snap = snap_mark(100.0);
    snap.orders = vec![filled("o-1", PartiallyFilled, 1.0, 100.0)];
    assert!(mount.on_snapshot(&snap, 1).is_empty(), "the first snapshot only notes what filled");

    snap.orders =
        vec![filled("o-1", Filled, 3.0, 102.0), filled("o-2", PartiallyFilled, 0.5, 90.0)];
    let bodies = |fired: Vec<FiredAlert>| fired.into_iter().map(|f| f.body).collect::<Vec<_>>();
    assert_eq!(
        bodies(mount.on_snapshot(&snap, 2)),
        ["fill hyperliquid BTC side 1 qty 2 @ 103", "fill hyperliquid BTC side 1 qty 0.5 @ 90"]
    );
    assert!(mount.on_snapshot(&snap, 3).is_empty(), "no rise, nothing told");
    assert_eq!(inbox.drain().len(), 2, "two alerts reached the sink");
}

/// One order the core denied, as `CoreSnapshot::denied_orders` lists it: the `sequence`-th of the run, on hyperliquid.
fn denied(sequence: u64, order_client_id: &str) -> Arc<vike_execution::OrderDeniedView> {
    Arc::new(vike_execution::OrderDeniedView {
        sequence,
        venue: vike_model::Venue::Hyperliquid,
        symbol: "BTC".into(),
        account: vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Hyperliquid,
        ),
        event: vike_model::events::OrderDenied {
            order_client_id: key(order_client_id),
            timestamp: 0,
            denial: None,
            error: vike_model::RefusalOrderDenial::Halted
                .checked_error()
                .map(vike_errors::NestedError::new),
        },
    })
}

/// **A veto reaches the alert engine ONCE, with its `error`**: a denied order has no order row, so the mount reads
/// the core's numbered list of denials and tells each one past the last it told, however many ticks still list it,
/// and the denials that came between two ticks are told on the next.
#[test]
fn a_denied_order_fires_one_order_rejected_alert_with_its_error() {
    let inbox = InProcessSink::new();
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("rejects", RuleTrigger::OrderRejected)],
        ..Default::default()
    };
    // the denials' keys are the test table's, as a core's are its own
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(inbox.clone())])
        .expect("an enabled rule mounts")
        .with_order_sessions(table());
    let bodies = |fired: Vec<FiredAlert>| fired.into_iter().map(|f| f.body).collect::<Vec<_>>();
    let mut snap = snap_mark(100.0);
    assert!(mount.on_snapshot(&snap, 1).is_empty(), "nothing denied, nothing told");

    snap.denied_orders = Some(Arc::from([denied(1, "d-1")]));
    let fired = mount.on_snapshot(&snap, 2);
    let halted: Option<vike_errors::KeptError> =
        vike_model::RefusalOrderDenial::Halted.checked_error().map(Into::into);
    let errors: Vec<_> = fired.iter().map(|f| f.error.as_ref().map(|e| e.code.clone())).collect();
    assert_eq!(errors, [halted]);
    assert_eq!(bodies(fired), ["order d-1 on hyperliquid denied"]);
    assert!(mount.on_snapshot(&snap, 3).is_empty(), "told once while it is listed");

    snap.denied_orders = Some(Arc::from([denied(1, "d-1"), denied(2, "d-2"), denied(3, "d-3")]));
    assert_eq!(
        bodies(mount.on_snapshot(&snap, 4)),
        ["order d-2 on hyperliquid denied", "order d-3 on hyperliquid denied"]
    );
    assert!(mount.on_snapshot(&snap, 5).is_empty());
    assert_eq!(inbox.drain().len(), 3, "one alert per veto reached the sink");
}

/// A webhook transport that records every POSTed body and never touches the network.
#[derive(Clone, Default)]
struct Posted(Arc<std::sync::Mutex<Vec<String>>>);

impl vike_alerting::WebhookTransport for Posted {
    fn post_json(&self, _url: &str, body: &str) -> Result<(), vike_alerting::WebhookFailure> {
        self.0.lock().unwrap().push(body.to_string());
        Ok(())
    }
}

/// **A denial's typed error is put into words at SEND, under its own id** (the owner's Q3 and B2 of 2026-12-11): the
/// webhook target given this node's words (`vike_tradehub::alerts::error_words`) sends the errors table's words for
/// the denial's `error`, bracketed by the error's own id; a denial without an `error` sends its head alone. The
/// engine's body is that head, the `error` riding typed beside it (`FiredAlert::error`).
#[test]
fn a_denied_orders_error_is_rendered_by_the_webhook_target_at_send() {
    let mut rule = AlertRule::new("rejects", RuleTrigger::OrderRejected);
    rule.targets.webhooks = vec!["webhook".into()];
    let set = AlertRuleSet { rules: vec![rule], ..Default::default() };
    let posted = Posted::default();
    let target = vike_alerting::WebhookConfig {
        name: "webhook".into(),
        kind: vike_alerting::WebhookKind::Generic { url: "https://example.test/hook".into() },
    };
    let sink = vike_alerting::WebhookSink::new(target, posted.clone())
        .with_error_words(Some(vike_tradehub::alerts::error_words));
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(sink)])
        .expect("an enabled rule mounts")
        .with_order_sessions(table());
    let mut with_error = denied(1, "d-1");
    Arc::make_mut(&mut with_error).event.error = Some(vike_errors::NestedError::new(
        vike_model::RefusalOrderDenial::MountStopped.error_code(),
    ));
    let mut without_error = denied(2, "d-2");
    Arc::make_mut(&mut without_error).event.error = None;
    let mut snap = snap_mark(100.0);
    snap.denied_orders = Some(Arc::from([with_error, without_error]));
    let bodies: Vec<String> = mount.on_snapshot(&snap, 1).into_iter().map(|f| f.body).collect();
    assert_eq!(
        bodies,
        ["order d-1 on hyperliquid denied", "order d-2 on hyperliquid denied"],
        "the body is the head, words only at send"
    );
    let texts: Vec<String> = posted
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|body| serde_json::from_str::<serde_json::Value>(body).unwrap()["text"].to_string())
        .collect();
    assert_eq!(
        texts,
        [
            "\"order d-1 on hyperliquid denied [order.risk.mount_stopped]: mount-stopped\"",
            "\"order d-2 on hyperliquid denied\""
        ]
    );
}

/// One `OrderCancelRejected` twin of the core's ring (`CoreSnapshot::recent_notes`): its `sequence`-th note, of
/// `order_client_id`, carrying `error`.
fn cancel_refused(
    sequence: u64,
    order_client_id: &str,
    error: Option<vike_errors::ErrorCode>,
) -> vike_execution::RecentNoteView {
    vike_execution::RecentNoteView {
        sequence,
        line: vike_execution::RecentLine::Order {
            kind: vike_model::events::EventKind::OrderCancelRejected,
            order_client_id: key(order_client_id),
            error: error.map(|code| Arc::new(vike_errors::KeptError::from(code))),
        },
    }
}

/// **A cancel the venue refused, or that nothing answered, is told ONCE while its order still rests** (D15's tail):
/// the order can still fill, and reconcile sees both sides resting. Read off the core's ring of typed notes, held
/// `CANCEL_SETTLE_MS` (30 s), then told by the order-rejected rule with the order, its ACCOUNT and the cancel's typed
/// error (the watchdog's advisory is its catalog id, no words). A cancel whose order ended meanwhile (a fill that
/// raced it, answered "already gone") is never told, and a cancel refused again is not told twice.
#[test]
fn a_refused_or_unanswered_cancel_of_a_resting_order_fires_one_alert_naming_its_account() {
    use vike_model::OrderStatus::{Accepted, Filled};
    let inbox = InProcessSink::new();
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("rejects", RuleTrigger::OrderRejected)],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(inbox.clone())])
        .expect("an enabled rule mounts");
    let venue_refusal = vike_model::RefusalOrderDenial::Halted.error_code();
    let unanswered = vike_errors::ErrorCode::of(
        vike_errors_table::entry_of_word("order.watchdog.unanswered_cancel")
            .expect("the core watchdog's advisory is a catalog id")
            .id,
        [],
    );
    let alt = |id: &str| {
        let mut row = order(id, Accepted, None);
        Arc::make_mut(&mut row).account =
            Some(vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label"));
        row
    };
    let mut snap = snap_mark(100.0);
    snap.orders = vec![order("k-1", Accepted, None), order("k-2", Accepted, None), alt("k-3")];
    let notes = |notes: Vec<vike_execution::RecentNoteView>| {
        Some(vike_execution::RecentNotes { sessions: table(), notes: Arc::from(notes) })
    };
    snap.recent_notes = notes(vec![
        cancel_refused(1, "k-1", Some(venue_refusal)),
        cancel_refused(2, "k-2", None),
        cancel_refused(3, "k-3", Some(unanswered)),
    ]);
    assert!(mount.on_snapshot(&snap, 1_000).is_empty(), "held until it settles");

    snap.orders[1] = order("k-2", Filled, None); // the fill that raced its cancel
    assert!(mount.on_snapshot(&snap, 20_000).is_empty(), "still settling");

    let mut said: Vec<(String, Option<vike_errors::KeptError>)> = mount
        .on_snapshot(&snap, 31_000)
        .into_iter()
        .map(|f| (f.body, f.error.map(|e| e.code)))
        .collect();
    said.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        said,
        [
            (
                "cancel of order k-1 on hyperliquid refused or unanswered: the order still rests"
                    .to_string(),
                Some(venue_refusal.into())
            ),
            (
                "cancel of order k-3 on hyperliquid#ALT refused or unanswered: the order still rests"
                    .to_string(),
                Some(unanswered.into())
            ),
        ],
        "the order, its account and the cancel's typed error; the raced one is never told"
    );

    let mut again = snap.recent_notes.as_ref().unwrap().notes.to_vec();
    again.push(cancel_refused(4, "k-1", Some(venue_refusal)));
    snap.recent_notes = notes(again);
    assert!(mount.on_snapshot(&snap, 70_000).is_empty(), "told once while its order rests");
    assert_eq!(inbox.drain().len(), 2, "two alerts reached the sink");
}

/// **Order alerts page only for a `live` or `demo` account** (the owner, 2026-12-18: they work with venues): by the
/// account's TIER as its engine runs it (`VenueBlock::tier`, from its `account.tier` row), never by its name. On one
/// venue a `demo` account's rejection, denial and refused cancel are told; the `paper` account's (labelled `PAPER`
/// here, which nothing reads) stay log lines.
#[test]
fn a_paper_accounts_refusals_raise_no_alert_and_a_demo_accounts_do() {
    use vike_model::AccountTier::{Demo, Paper};
    use vike_model::OrderStatus::{Accepted, Rejected};
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    let inbox = InProcessSink::new();
    let set = AlertRuleSet {
        rules: vec![AlertRule::new("rejects", RuleTrigger::OrderRejected)],
        ..Default::default()
    };
    let mut mount = maybe_mount_with_sinks(Some(set), vec![Box::new(inbox.clone())])
        .expect("an enabled rule mounts")
        .with_order_sessions(table());
    let demo = AccountRef::sole_account_of(vike_model::Venue::Hyperliquid);
    let paper = AccountRef { label: AccountLabel::parse("PAPER").expect("a label"), ..demo };
    let block = |account: AccountRef, tier| vike_execution::VenueBlock {
        venue: account.venue,
        account: (account.label != AccountLabel::Default).then_some(account.label),
        route_key: account,
        tier: Some(tier),
        ..Default::default()
    };
    let on = |account: AccountRef, mut row: Arc<vike_execution::OrderView>| {
        Arc::make_mut(&mut row).account =
            (account.label != AccountLabel::Default).then_some(account.label);
        row
    };
    let denied_on = |sequence, id: &str, account| {
        let mut row = denied(sequence, id);
        Arc::make_mut(&mut row).account = account;
        row
    };
    let mut snap = snap_mark(100.0);
    snap.portfolio.venues = vec![block(demo, Demo), block(paper, Paper)];
    snap.orders = vec![
        on(paper, order("t-1", Rejected, None)),
        on(demo, order("t-2", Rejected, None)),
        on(paper, order("t-3", Accepted, None)),
        on(demo, order("t-4", Accepted, None)),
    ];
    snap.denied_orders = Some(Arc::from([denied_on(1, "t-5", paper), denied_on(2, "t-6", demo)]));
    snap.recent_notes = Some(vike_execution::RecentNotes {
        sessions: table(),
        notes: Arc::from([cancel_refused(1, "t-3", None), cancel_refused(2, "t-4", None)]),
    });
    let bodies = |fired: Vec<FiredAlert>| fired.into_iter().map(|f| f.body).collect::<Vec<_>>();
    assert_eq!(
        bodies(mount.on_snapshot(&snap, 1_000)),
        ["order t-2 on hyperliquid rejected", "order t-6 on hyperliquid denied"],
        "the demo account's rejection and denial; the paper account's are no alert"
    );
    assert_eq!(
        bodies(mount.on_snapshot(&snap, 31_000)),
        ["cancel of order t-4 on hyperliquid refused or unanswered: the order still rests"],
        "the demo account's refused cancel; the paper account's is no alert"
    );
    assert_eq!(inbox.drain().len(), 3);
}
