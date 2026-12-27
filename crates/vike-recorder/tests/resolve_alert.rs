//! **A venue that never resolves a symbol is LOUD.** Driven through the real production tick
//! (`vike_recorder::alerts::resolve_tick`) over the crate's PUBLIC surface — the same call the
//! daemon binary makes, with the same arguments.
//!
//! ## What this exists to stop happening again
//!
//! A clean-install validation on the CI box followed `docs/ops/recorder-deploy.md` literally and got a
//! daemon that **recorded nothing and reported success**. The whole of its output was one line per
//! tick:
//!
//! ```text
//! WARN recorder: could not resolve the desired set — subscriptions unchanged venue=polymarket \
//!   error=network: io: Connection refused
//! ```
//!
//! `POLY_PROXY_ENABLED` then defaulted ON (now `venue.polymarket.proxy_enabled`, OFF by default since
//! the owner's ruling of 2026-11-22), so a fresh install's most likely state was "proxy enabled, proxy
//! not reachable" — and in that state
//! the daemon ran forever at `warn`, raising no alert. The silence watchdog could not help: it
//! diffs against what the runtime SUBSCRIBED, and this venue subscribed nothing, so its expected
//! set was empty and it reported nothing at 2 seconds or at 2 days.
//!
//! The one variable that changed in the A/B was `POLY_PROXY_ENABLED=false`, which produced
//! `subscriptions changed venue=polymarket symbols=4 started=8 stopped=0 failed=0`. Both states
//! exited 0; `crates/vike-recorder/src/runtime.rs`'s `dry_run_failures` is the other half of this
//! repair, and it is unit-tested there.
//!
//! Everything here is plain data: no store, no venue, no network, and `now_ms` is a parameter all
//! the way down.

use vike_recorder::alerts::resolve_tick;
use vike_recorder::config::Alerting;
use vike_recorder::liveness::resolve_watch::ResolveWatch;
use vike_recorder::runtime::FeedTick;
use vike_recorder::session::ReconcileReport;

use vike_recorder::test_support::mounted;

/// The measured failure: the resolver refuses and the feed has never produced a symbol.
fn refused(venue: &str) -> FeedTick {
    FeedTick::ResolveFailed {
        venue: venue.to_string(),
        error: "network: io: Connection refused".into(),
        live: 0,
        last_nonempty_ms: None,
    }
}

/// The retry shape: the same refusal, on a feed that HAS resolved before and still holds live books.
fn refused_after_working(venue: &str, worked_at_ms: i64) -> FeedTick {
    FeedTick::ResolveFailed {
        venue: venue.to_string(),
        error: "gamma: connection reset".into(),
        live: 8,
        last_nonempty_ms: Some(worked_at_ms),
    }
}

fn healthy(venue: &str, now_ms: i64) -> FeedTick {
    FeedTick::Reconciled {
        venue: venue.to_string(),
        symbols: 4,
        report: ReconcileReport::default(),
        live: 8,
        last_nonempty_ms: Some(now_ms),
    }
}

/// The five-minute default, in seconds — what `--silent-secs` resolves to, and the grace this
/// watchdog shares with its series-level sibling.
const GRACE_SECS: u64 = 300;

/// **The deliverable.** A venue that has never resolved, past its grace, produces a delivered alert
/// NAMING it — not a `warn!` nothing can observe.
#[test]
fn a_venue_that_never_resolves_delivers_an_alert_naming_it() {
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();
    let ticks = [refused("polymarket")];

    // Inside the grace: a feed is unresolved BY DEFINITION on the tick it is mounted, so reporting
    // it at once would fire on every startup of every box.
    assert!(resolve_tick(&mut watch, &mut alerts, &ticks, 0, GRACE_SECS).is_empty());
    assert!(pager.delivered().is_empty(), "no false positive on startup");

    // Past it: this state does not fix itself.
    let unresolved = resolve_tick(&mut watch, &mut alerts, &ticks, 301_000, GRACE_SECS);
    assert_eq!(unresolved, vec!["polymarket".to_string()]);

    let delivered = pager.delivered();
    assert_eq!(delivered.len(), 1, "exactly one alert: {delivered:?}");
    assert_eq!(delivered[0].rule_id, "recorder-venue-unresolved");
    assert!(
        delivered[0].body.contains("polymarket"),
        "the alert must NAME the venue: {}",
        delivered[0].body
    );
}

/// ⚠ **The retry case, which must stay a `warn!` and must NOT page.** `FeedTick::ResolveFailed`'s
/// "this is a retry, not a gap" is correct for a venue that resolved before: the daemon leaves its
/// live books alone on purpose, and paging for a Gamma blip is how a pager gets muted.
///
/// MUTATION PROOF for the whole never-vs-stopped distinction: make `ResolveWatch::check` ignore
/// `last_nonempty_ms` (report every feed with no live subscription this tick) and this test goes
/// red while the one above stays green.
#[test]
fn a_venue_that_resolved_once_never_pages_however_long_it_has_been_failing() {
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();
    let ticks = [refused_after_working("polymarket", 1_000)];

    for tick in 0..10 {
        let now = 1_000 + tick * 3_600_000; // ten HOURS of failing resolves
        assert!(
            resolve_tick(&mut watch, &mut alerts, &ticks, now, GRACE_SECS).is_empty(),
            "a venue that worked once is on the retry path at t={now}"
        );
    }
    assert!(pager.delivered().is_empty(), "…and nothing paged: {:?}", pager.delivered());
}

/// ⚠ **The QUIETER sibling.** A family that resolves to zero symbols returns `Ok`, subscribes
/// nothing, and produces a `ReconcileReport::is_quiet` report the daemon does not even log — not
/// one WARN, ever. It must escalate exactly like the refusal above.
#[test]
fn a_family_that_only_ever_resolves_to_nothing_also_pages() {
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();
    let ticks = [FeedTick::Reconciled {
        venue: "binance".into(),
        symbols: 0,
        report: ReconcileReport::default(),
        live: 0,
        last_nonempty_ms: None,
    }];
    assert!(match &ticks[0] {
        FeedTick::Reconciled { report, .. } => report.is_quiet(),
        _ => false,
    });

    let _ = resolve_tick(&mut watch, &mut alerts, &ticks, 0, GRACE_SECS);
    assert_eq!(resolve_tick(&mut watch, &mut alerts, &ticks, 301_000, GRACE_SECS).len(), 1);
    assert_eq!(pager.delivered().len(), 1, "the quietest failure reaches the pager too");
}

/// A healthy venue produces nothing, ever — the steady state this must not be noisy in.
#[test]
fn a_healthy_venue_delivers_nothing() {
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();
    for tick in 0..20 {
        let now = tick * 30_000;
        assert!(
            resolve_tick(&mut watch, &mut alerts, &[healthy("polymarket", now)], now, GRACE_SECS)
                .is_empty()
        );
    }
    assert!(pager.delivered().is_empty());
}

/// A three-venue box with one dead venue pages for exactly that one, and the healthy venues do not
/// mask it — the strictness that "any venue resolved" would have thrown away.
#[test]
fn one_dead_venue_among_healthy_ones_still_pages_and_only_it_does() {
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();
    let ticks = [healthy("binance", 0), refused("polymarket"), healthy("okx", 0)];

    let _ = resolve_tick(&mut watch, &mut alerts, &ticks, 0, GRACE_SECS);
    assert_eq!(
        resolve_tick(&mut watch, &mut alerts, &ticks, 301_000, GRACE_SECS),
        vec!["polymarket".to_string()]
    );
    let delivered = pager.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert!(delivered[0].body.contains("polymarket"), "{}", delivered[0].body);
}

/// THREE dead venues page THREE times. One rule covers every venue, and `AlertRule::cooldown_ms` is
/// per RULE — so without the producer-side gate in `ResolveWatch::alertable` a three-venue outage
/// would page once and read to an operator as a single-venue fault. That is the CI box's six-series
/// silence episode, one layer up.
#[test]
fn every_unresolved_venue_of_one_episode_reaches_the_pager() {
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();
    let ticks = [refused("polymarket"), refused("binance"), refused("aster")];

    let _ = resolve_tick(&mut watch, &mut alerts, &ticks, 0, GRACE_SECS);
    assert_eq!(resolve_tick(&mut watch, &mut alerts, &ticks, 301_000, GRACE_SECS).len(), 3);
    assert_eq!(pager.delivered().len(), 3, "all three, not just the first");
}

/// The pager is rate-limited per venue across ticks (the daemon ticks every 30 s and a
/// misconfiguration lasts until somebody fixes it), while the returned set is reported every tick.
#[test]
fn a_persisting_misconfiguration_pages_once_but_keeps_reporting_every_tick() {
    let (mut alerts, pager) = mounted(&Alerting::default()); // repeat_secs = 3600
    let mut watch = ResolveWatch::new();
    let ticks = [refused("polymarket")];

    // The mount tick: the grace runs from here, so it must exist before any of the assertions.
    assert!(resolve_tick(&mut watch, &mut alerts, &ticks, 0, GRACE_SECS).is_empty());

    for tick in 0..10 {
        let now = 301_000 + tick * 30_000;
        assert_eq!(
            resolve_tick(&mut watch, &mut alerts, &ticks, now, GRACE_SECS).len(),
            1,
            "still unresolved at tick {tick} — always reported"
        );
    }
    assert_eq!(pager.delivered().len(), 1, "…but paged ONCE inside the repeat window");
}

/// `--silent-secs 0` disables BOTH watchdogs: no judgement, no log, no alert. An operator who turns
/// the alarm off must get silence, not a quieter alarm. (The `--once` dry run is unaffected — it
/// judges the tick's content directly, never through this watch.)
#[test]
fn a_disabled_watchdog_delivers_nothing_at_all() {
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();
    assert!(
        resolve_tick(&mut watch, &mut alerts, &[refused("polymarket")], 86_400_000, 0).is_empty()
    );
    assert!(pager.delivered().is_empty());
}

/// ⚠ A profile that scoped its SERIES alerts to one family must not thereby silence the venue that
/// produced no family at all. `series_prefix` is a prefix on `{kind}/{venue}/{symbol}`, and a venue
/// that never resolved has no series to match — so the feed rule deliberately ignores it.
#[test]
fn a_series_prefix_scope_does_not_silence_the_venue_alert() {
    let config = Alerting { series_prefix: Some("book/polymarket/".into()), ..Default::default() };
    let (mut alerts, pager) = mounted(&config);
    let mut watch = ResolveWatch::new();
    let ticks = [refused("binance")]; // a venue the prefix does not even mention

    let _ = resolve_tick(&mut watch, &mut alerts, &ticks, 0, GRACE_SECS);
    assert_eq!(resolve_tick(&mut watch, &mut alerts, &ticks, 301_000, GRACE_SECS).len(), 1);
    assert_eq!(
        pager.delivered().len(),
        1,
        "the feed rule is not series-scoped: {:?}",
        pager.delivered()
    );
}

// ---- A venue of EXPLICIT symbols, with the gatewayhub down from the start (decision 0164) ----------
//
// A symbol list needs no lookup, so such a venue always "resolves"; before the gatewayhub its
// subscribe could not fail on a dead daemon, and now it can. Driven through the REAL
// `RecorderRuntime::tick` (not hand-built ticks) so the judgement that stamps `last_nonempty_ms` is
// under test.

mod dead_daemon {
    use std::cell::Cell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    use vike_data::{DataClient, DataClientError, DataClientSubscriptionId};
    use vike_model::StreamLabel;
    use vike_recorder::membership::Membership;
    use vike_recorder::runtime::{RecorderRuntime, VenueFeed};

    /// A client whose subscribes fail while `up` is false, as `DataClientStream` does with the
    /// gatewayhub down or unkeyed.
    struct Gateway {
        up: Rc<Cell<bool>>,
        next: u64,
    }

    impl Gateway {
        fn subscribe(&mut self) -> Result<DataClientSubscriptionId, DataClientError> {
            if !self.up.get() {
                return Err(DataClientError::Subscribe(
                    "gatewayhub 127.0.0.1:7883: the link is down".into(),
                ));
            }
            self.next += 1;
            Ok(DataClientSubscriptionId(self.next))
        }
    }

    impl DataClient for Gateway {
        fn subscribe_bars(
            &mut self,
            _: vike_marketdata::Symbol,
            _: vike_marketdata::interval::BarInterval,
        ) -> Result<DataClientSubscriptionId, DataClientError> {
            Err(DataClientError::Unsupported("no bars"))
        }
        fn subscribe_quotes(
            &mut self,
            _: vike_marketdata::Symbol,
        ) -> Result<DataClientSubscriptionId, DataClientError> {
            self.subscribe()
        }
        fn subscribe_trades(
            &mut self,
            _: vike_marketdata::Symbol,
        ) -> Result<DataClientSubscriptionId, DataClientError> {
            self.subscribe()
        }
        fn subscribe_book(
            &mut self,
            _: vike_marketdata::Symbol,
        ) -> Result<DataClientSubscriptionId, DataClientError> {
            self.subscribe()
        }
        fn unsubscribe(&mut self, _: DataClientSubscriptionId) {}
        fn shutdown(&mut self) {}
    }

    /// An explicit-symbol venue: `desired` is a fixed list and never fails.
    struct Explicit(Gateway);

    impl VenueFeed for Explicit {
        fn venue(&self) -> &str {
            "binance"
        }
        fn family(&self) -> Option<&str> {
            None
        }
        fn desired(&mut self, _: i64) -> Result<BTreeSet<String>, String> {
            Ok(["BTCUSDT.P".to_string()].into())
        }
        fn client(&mut self) -> &mut dyn DataClient {
            &mut self.0
        }
    }

    pub fn runtime(up: &Rc<Cell<bool>>) -> RecorderRuntime {
        let mut rt = RecorderRuntime::new(Membership::new(), vec![StreamLabel::Trades]);
        rt.add_feed(Box::new(Explicit(Gateway { up: Rc::clone(up), next: 0 })));
        rt
    }
}

/// **The regression this closes.** A venue of explicit symbols, the gatewayhub down since the daemon
/// started: every subscribe fails, so nothing is live for the silence watchdog to expect rows from,
/// and a symbol list never fails to resolve. It must escalate exactly like a venue that never
/// resolved - after the same grace, as the same alert - and CLEAR when the daemon comes up. A daemon
/// that dies later is the silence watchdog's, as before: the live series stay expected, and the
/// feed-level escalation stays quiet.
///
/// MUTATION PROOF: stamp `last_nonempty_ms` on `!desired.is_empty()` alone (the old rule) in
/// `RecorderRuntime::tick` and the first assertion block goes red.
#[test]
fn explicit_symbols_with_the_gatewayhub_down_from_the_start_page_after_the_grace_and_clear_on_recovery()
 {
    use std::cell::Cell;
    use std::rc::Rc;

    let up = Rc::new(Cell::new(false));
    let mut rt = dead_daemon::runtime(&up);
    let (mut alerts, pager) = mounted(&Alerting::default());
    let mut watch = ResolveWatch::new();

    // Down since start: inside the grace nothing pages (every start of every box would), past it
    // the venue pages once, by name.
    let ticks = rt.tick(0);
    assert!(resolve_tick(&mut watch, &mut alerts, &ticks, 0, GRACE_SECS).is_empty());
    assert_eq!(rt.subscription_count(), 0, "every subscribe failed");
    let ticks = rt.tick(30_000);
    assert!(resolve_tick(&mut watch, &mut alerts, &ticks, 30_000, GRACE_SECS).is_empty());
    assert!(pager.delivered().is_empty(), "no false positive inside the grace");
    let ticks = rt.tick(301_000);
    let unresolved = resolve_tick(&mut watch, &mut alerts, &ticks, 301_000, GRACE_SECS);
    assert_eq!(unresolved, vec!["binance".to_string()], "past the grace the venue is reported");
    let delivered = pager.delivered();
    assert_eq!(delivered.len(), 1, "exactly one alert: {delivered:?}");
    assert_eq!(delivered[0].rule_id, "recorder-venue-unresolved");
    assert!(delivered[0].body.contains("binance"), "{}", delivered[0].body);

    // The daemon comes up: the next tick subscribes, the venue has a live subscription, it clears.
    up.set(true);
    let ticks = rt.tick(331_000);
    assert_eq!(rt.subscription_count(), 1);
    assert!(
        resolve_tick(&mut watch, &mut alerts, &ticks, 331_000, GRACE_SECS).is_empty(),
        "a venue with a live subscription is no longer reported"
    );

    // It dies mid-run: the live series stay EXPECTED (the silence watchdog's input, unchanged), and
    // the feed-level escalation does not fire - this is the old path, not the new one.
    up.set(false);
    let ticks = rt.tick(700_000);
    assert!(resolve_tick(&mut watch, &mut alerts, &ticks, 700_000, GRACE_SECS).is_empty());
    assert_eq!(rt.expected_series().len(), 1, "the silence watchdog still expects rows");
    assert_eq!(pager.delivered().len(), 1, "no second page from the feed-level rule");
}
