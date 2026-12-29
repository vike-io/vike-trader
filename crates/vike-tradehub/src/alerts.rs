//! The HEADLESS alerting mount — `vike_alerting` wired into the daemon so rules keep
//! evaluating on the production box with no GUI attached.
//!
//! The engine itself (rule model, pure evaluator, delivery sinks) lives, and is CI-tested, in the
//! `vike-alerting` crate (⚠ this said "CI-tested in `vike-ops`" until 2026-09-28: the engine left
//! that crate on 2026-07-29, and the re-export that kept it reachable there on 2026-09-25); until
//! this module nothing in the workspace ever CONSTRUCTED an `AlertEngine`, so a rule could only
//! ever fire inside a running GUI — and die when the window closed. This is the half that matters
//! for an unattended node.
//!
//! ## Strictly OFF-FOLD (the `p99 < 10µs` gate is untouched)
//! Same contract as the execution stream's publisher: the mount consumes the daemon's ALREADY-PUBLISHED
//! state and never enters the `vike-core` fold. Concretely it is driven from the daemon's existing
//! periodic snapshot thread — the one that already reads the lossy `arc-swap` snapshot cell and
//! prints the one-line JSON summary — so alerting adds ONE `AlertEngine::on_snapshot` call per
//! summary tick on a thread the core never waits on. Nothing here holds a lock the fold takes,
//! back-pressures an ingest lane, or runs on a venue callback.
//!
//! ## Default OFF, byte-identical
//! The RULES FILE is the gate (the "absent config is the gate" idiom, not a second env flag):
//! [`maybe_mount`] returns `None` when there is no rules file, when the file has zero rules, and
//! when every rule in it is `enabled: false`. `None` ⇒ no engine, no sink constructed, no webhook
//! target resolved, and the summary thread runs exactly as it did before — see
//! `tests/alerts_mount.rs`.
//!
//! ## What is fed, and what is NOT
//! [`AlertEngine`] accepts four inputs; the daemon has a real source for the snapshot, the refused and filled orders
//! it publishes and the drift readings, and this module deliberately fabricates none of the others:
//!
//! - FED — `on_snapshot` (from the summary tick). Usable triggers: `Price` (last-price crossings, never a mid: the
//!   last trade price and then the bar close of a trade series the core holds, else the lane's last trade print,
//!   else the quote's side; a pair with no price source at all, or a symbol its venue's kept instrument list does not
//!   carry, is refused at creation, `AlertMount::refuse_unpriced`, and switches back on by itself once it has one,
//!   `AlertMount::readmit_priced`),
//!   `Drawdown` (the equity-peak latch) and `ReconciliationAlert` (held reconcile divergences, i.e. the
//!   reconcile path, on by default for a live mount).
//! - FED — `on_event` for `OrderRejected` (from the same tick): every order the snapshot publishes as
//!   `Rejected`, and every order the core denied (`CoreSnapshot::denied_orders`, in-process only), is one event,
//!   once, with its order client id, venue and the refusal's `error` ([`AlertMount::on_snapshot_stopped`]); and, as a
//!   `CancelRefused` event of the same rule, every CANCEL the venue refused or never answered whose order still rests
//!   after `CANCEL_SETTLE_MS`, once, with its order client id, account and error (`AlertMount::on_refused_cancels`).
//!   All three only for a `live` or `demo` account (the owner, 2026-12-18: they work with venues), by the account's
//!   tier (`pages`); a `paper` account's refusal stays the core's log line.
//! - FED — `on_event` for `Fill` (from the same tick): every rise of a listed order's filled quantity is one event,
//!   at the price that moved its average (`AlertMount::on_fills`). A venue fill of no listed order is not told.
//! - FED — `on_event` for `JournalGrowth` (from the same tick): the journal watch's crossing of its size or growth row
//!   (`crate::journal_watch`), once per crossing ([`AlertMount::on_journal_growth`]).
//! - FED — `on_event` for `JournalFenceHalt` (from the same tick): the core HALTED because its journal could not write
//!   (`CoreSnapshot::journal_fence_halt`, in-process only), once per halt, and `JournalFenceLifted` once per lift of a
//!   stall's halt (`CoreSnapshot::journal_fence_lifted`; both `AlertMount::on_journal_fence_halt`).
//! - FED — `on_event` for `MountsHalted` (from the same tick): strategy mounts started halted on accounts that do not run
//!   (their placeholder blocks, in-process only, against the NOT RUNNING list), once per process
//!   (`AlertMount::on_mounts_halted`).
//! - FED — `on_event` for `MountSandbox` (from the same tick): a sandboxed strategy mount's process stopped, or crashed
//!   again (decision 0281), once per change of its stop and crash count, read off its supervisor
//!   (`AlertMount::on_sandboxes`, `crate::config::MountBuilds::sandboxes`).
//! - UNFED — `on_indicator` (`Indicator`): a headless daemon computes no streaming indicators;
//!   that value is a GUI/chart-side computation the consumer must supply.
//! - UNFED — `on_signal` (`Feed` / `FillRateBreaker` / `PolymarketResolution` / `SeriesStale`): the
//!   daemon exposes no feed-health, breaker, resolution or series-liveness transition off-fold (its
//!   reconcile mount's feed-status map carries CEX rows only, and no feed-health alert is sourced
//!   from it). `SeriesStale` is
//!   the one whose producer exists and is simply somewhere ELSE —
//!   `crates/vike-recorder/src/alerts.rs` raises it from `vike_recorder::liveness`, and this daemon
//!   depends on no recorder crate at all, so its rules load here and can never fire.
//!
//! - FED — `on_signal` for `ModelDrift` alone (book W9): the model drift watch
//!   (`crate::tradehub_cli`'s `drift_watch`) measures each such rule on its own thread, every
//!   `DRIFT_CHECK_EVERY`, and hands the reading over a channel; [`AlertMount::on_drift_readings`] evaluates it on the
//!   summary tick, against this engine's state and sinks.
//!
//! Rules of an unfed kind still LOAD and are still counted; they simply never fire here. Wiring the
//! remaining ones is follow-up work that needs a new off-fold producer, not a change to this file.
//!
//! ## Delivery
//! [`LogSink`] always (the durable record on the vike-log trace file — STDOUT stays protocol-only),
//! plus every webhook target the workspace credential store configures, built by the engine's own
//! PURE `webhook_configs_from_env` over the map this daemon's `main.rs` already resolved (no second
//! config path invented here, and no store read inside the alerting library). No configured target
//! ⇒ log-only, which is still a real headless notification surface. A rule naming a target that is
//! not configured is refused at mount (`refuse_unconfigured_targets`). Each target is a
//! `vike_alerting::QueuedSink` (its own thread, so the summary tick never waits on the wire) in front of a target
//! that asks again after a pause and counts an alert that failed every ask (`vike_alerting::queued_ureq_webhook_sinks`,
//! the recorder's builder too)
//! ([`AlertMount::deliveries_failed`]). An order alert carries its refusal's typed `error`, which each target puts into
//! words at send ([`error_words`]); the log sink reads the alert's text.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use vike_model::orders::client_id::OrderSessionsRender;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use vike_alerting::{
    AlertEngine, AlertEvent, AlertRule, AlertRuleSet, AlertSignal, AlertSink, Compare,
    DEFAULT_QUEUE_CAPACITY, FiredAlert, GroupCurveFact, LogSink, QueuedSinkOutcome, QueuedSinkStop,
    ReconcileAlertFact, RuleTrigger, SnapshotFacts, StaleRateFact, WebhookConfig,
    queued_ureq_webhook_sinks,
};
use vike_execution::{ArmingNotRunningView, CoreSnapshot, RecentLine};
use vike_model::OrderStatus;
use vike_model::SeriesKey;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::EventKind;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use crate::server::symbol_admission::SymbolAdmitter;

/// The bar interval a `Price` alert asks for its pair when the core holds none: the shortest candle every
/// bar-serving venue states, so the close the alert reads is never older than a minute.
const ALERT_BAR_INTERVAL: &str = "1m";

/// How long a refused or unanswered cancel waits before it is told ([`AlertMount`]'s `on_refused_cancels`), in ms: a
/// cancel the venue answered "already gone" because a fill raced it ends its order within the bridges' gap-sentinel
/// (`vike_bridge_core`'s `DEFAULT_FILL_SENTINEL`, 5 s) and is never told; an order still live after this rests.
const CANCEL_SETTLE_MS: i64 = 30_000;

/// How many characters of a refusal's words [`error_words`] renders at send: a message whole, never a whole response
/// body.
const ALERT_REASON_CHARS: usize = 200;

/// **An order alert's refusal in words, at SEND**: what every webhook target of this node sends after the alert's head
/// in place of its text (`vike_alerting::WebhookSink::with_error_words`, the owner's Q3 of 2026-12-11: no text inside
/// the system), `[<id>]: <words>`, exactly as `vike_errors_table::shown_of` renders it under this node's own catalog
/// (`HubKey::LOCAL`: the node folded the code; the one door: its id is the one a screen shows, the owner's B2), cut at
/// [`ALERT_REASON_CHARS`]. `None` when the table does not know its id, and the target sends the text.
pub fn error_words(code: &vike_errors::ErrorCode) -> Option<String> {
    let local = vike_errors::HubKey::LOCAL;
    vike_errors_table::entry_of(local, code.id)?;
    let shown = vike_errors_table::shown_of(local, code);
    // `shown_of`'s `error ` lead word is dropped: the alert's head stands there (`order c1 on okx denied [<id>]: ..`),
    // the form its text has always had.
    let tail = shown.strip_prefix("error ")?;
    Some(tail.chars().take(ALERT_REASON_CHARS).collect())
}

/// How long the summary thread waits for the webhook targets' delivery threads at the stop
/// ([`AlertMount::stop_delivery`]), for the whole set: two idle targets each join within one
/// [`vike_alerting::STOP_POLL`].
pub const DELIVERY_STOP_BUDGET: Duration = vike_alerting::STOP_POLL.saturating_mul(2);

/// The always-registered sink: every fired alert becomes one structured `tracing` record. It rides
/// the vike-log file/stderr layer, NEVER stdout (which stays the newline-JSON daemon protocol).
/// `warn` because an alert is by definition something the operator asked to be told about.
const LOG_SINK: LogSink =
    LogSink::new(tracing::Level::WARN, "ALERT", true, |r| vike_alerting::log_sink_record!(r));

/// The mounted engine. Owned by (and moved into) the daemon's periodic snapshot thread, so the
/// per-rule evaluation state lives entirely on that off-fold thread — no lock is shared with the
/// core.
pub struct AlertMount {
    engine: AlertEngine,
    /// Where a `Price` rule's pair is priced when the core holds no bar series of it, and its bar lane opened: the
    /// control door's source ([`Self::with_prices`]; production: `TradeLeaseRegistry`). `None` on a node with no
    /// gatewayhub lease (paper): its pairs are its mounts', whose bars the core holds.
    prices: Option<Arc<dyn SymbolAdmitter>>,
    /// Whether the creation check ran ([`Self::refuse_unpriced`]): on the first snapshot the core published.
    checked: bool,
    /// The `Price` rules refused at creation and still off, `(rule id, why)` ([`Self::refused`]).
    refused: Vec<(String, String)>,
    /// The model drift watch's readings ([`Self::with_drift_readings`]); `None` without a `ModelDrift` rule.
    drift_readings: Option<Receiver<AlertSignal>>,
    /// The refused orders already told, by their key in the core's one order table (`Self::on_refused_orders`): kept
    /// while the snapshot still lists the order, so the memory is never longer than that list.
    told_refusals: BTreeSet<OrderIdKey>,
    /// What each listed order had filled at the last tick, `(filled quantity, average fill price)` by its key
    /// (`Self::on_fills`).
    fills_seen: BTreeMap<OrderIdKey, (f64, f64)>,
    /// The sequence of the last denied order told (`Self::on_denied_orders`): the core numbers its denials, so the
    /// next tick tells only the newer ones.
    denials_told: u64,
    /// The sequence of the last recent note read for a refused cancel (`Self::on_refused_cancels`).
    cancel_notes_read: u64,
    /// The refused or unanswered cancels not told yet, by their order's key: the clock the first was read at and the
    /// newest one's error (`Self::on_refused_cancels`).
    cancels_held: BTreeMap<OrderIdKey, (i64, Option<Arc<vike_errors::KeptError>>)>,
    /// The orders whose refused cancel was told, kept while the snapshot lists them live, so a cancel refused again is
    /// not told twice.
    cancels_told: BTreeSet<OrderIdKey>,
    /// The core's order table ([`Self::with_order_sessions`]), which a denied order's key is said in.
    order_sessions: Arc<dyn OrderSessionsRender>,
    /// Whether the journal fence's halt that holds now was told (`Self::on_journal_fence_halt`): once per halt, as the
    /// core halts; cleared once no fence halt holds (a stall's lifted), so the next one is told too.
    fence_halt_told: bool,
    /// The newest lift of a stall's halt told (`CoreSnapshot::journal_fence_lifted`).
    fence_lift_told: Option<Arc<str>>,
    /// Whether the mounts halted on accounts that do not run were told (`Self::on_mounts_halted`): once per process.
    mounts_halted_told: bool,
    /// Each sandboxed mount's `(stopped, crashes)` at the last tick, by mount id (`Self::on_sandboxes`): a change is
    /// one event.
    sandboxes_seen: HashMap<String, (bool, u32)>,
    /// How many alerts failed every ask to a webhook target, shared by the targets ([`Self::deliveries_failed`]).
    deliveries_failed: Arc<AtomicU64>,
    /// The webhook targets' delivery threads ([`Self::stop_delivery`]).
    delivery_stops: Vec<QueuedSinkStop>,
}

/// What a published `CoreSnapshot` looks like to the rule evaluator.
///
/// ⚠ **This conversion lives HERE, and that is the whole of why `vike-alerting` can be a leaf.**
/// That crate used to take a `CoreSnapshot` directly, which put a `vike-core` edge on the crate
/// whose reason for being split out of `vike-ops` was *"so a watchdog could page without it"*. It
/// now asks for facts and the caller supplies them — and the caller is this file, which already
/// holds the snapshot.
///
/// ⚠ **`drawdown_curve` MUST come from `Portfolio::drawdown_curve`, never from
/// `CoreSnapshot::equity()` or `portfolio.equity_total`, and nothing downstream can check that any
/// more.** The rule follows the core's own latch onto the daemon's OWN equity curve (configured
/// capital + realized + unrealized P&L) rather than the cross-venue equity TOTAL, which on an
/// `Authoritative` block includes the venue's wallet for the whole account the credentials open.
/// Reading the total meant a third party's withdrawal from a SHARED account fired a drawdown alert
/// with no trading behind it, while a real 25% loss on the daemon's own ~9000 of book was 3.6% of a
/// 62647 total and never fired at all (the CI box, 2026-08-17). `Portfolio::pnl_total`'s fold is pinned
/// bit-identical to the engine-side scalar `CoreThread::sweep_drawdown_latch` acts on, so the latch
/// and the alert measure one quantity by construction.
///
/// ⚠ **Once the latch has swept, the curve, its base and its PnL are the latch's OWN** (its row of
/// `Portfolio::group_curves`, [`SnapshotView::primary_curve`]): a group holding a demo or live engine leaves its paper
/// engines out of the curve (`vike_core`'s `CoreThread::counts_in_curve`, decision 0285's amendment of 2026-11-16),
/// while `Portfolio::capital_base` still adds every engine's seed, so four paper accounts at 100,000 would dilute the
/// alert as they diluted the latch. With no row (no `max_drawdown`, or before the first sweep) it is
/// `Portfolio::drawdown_curve`, as before.
///
/// The two tests below are that guard, and they MOVED here from
/// `crates/vike-alerting/src/evaluation.rs` with this conversion: once the evaluator takes a plain
/// `f64`, a test there could only prove that the number passed in is the number read back.
///
/// The second field is the node's NOT RUNNING list (`PublisherHandle::not_running`; the core publishes
/// `CoreSnapshot::not_running` empty): a stopped account keeps its last block, whose frozen rate table would
/// read as a stale rate for ever, so the stale-rate rule skips it.
///
/// The third is where a pair the core holds no bar series of is priced ([`AlertMount::with_prices`]).
struct SnapshotView<'a>(
    &'a CoreSnapshot,
    &'a [ArmingNotRunningView],
    Option<&'a dyn SymbolAdmitter>,
);

/// Whether `venue`'s candles are TRADE bars: it serves candles AND trade prints
/// (`vike_venues::VenueCapabilities::live_data`). A forex venue's candles are quotes (mid or bid), never a trade.
fn trade_bars(venue: &str) -> bool {
    vike_model::Venue::from_word(venue).is_some_and(|v| {
        let live = vike_venues::capabilities_for(v).live_data;
        live.bars && live.trades
    })
}

/// **The last trade price, then the bar close, the core's bars state for `(venue, symbol)`** (REVIEW-FIX finding 8b):
/// on a venue whose candles are trade bars ([`trade_bars`]), the close of the newest FORMING bar whose window traded,
/// else of the newest CLOSED one that traded, any interval. A bar that did not trade (`volume` 0) is never read: a
/// bar the node folds from quote MIDS (the cTrader and Polymarket synthesizer, the paper quote fold) carries no
/// volume, so its mid, up to a whole bar old, never stands in for a trade.
fn trade_close(snap: &CoreSnapshot, venue: &str, symbol: &str) -> Option<f64> {
    if !trade_bars(venue) {
        return None;
    }
    // the rule's venue word read once; the series compared by their typed keys
    let venue = vike_model::Venue::from_word(venue)?;
    let series = || {
        snap.bars
            .iter()
            .filter(|(k, _)| k.instrument.venue == venue && k.instrument.symbol == symbol)
            .map(|(_, series)| series)
    };
    let traded = |bar: &&vike_marketdata::Bar| bar.volume > 0.0;
    series()
        .filter_map(|s| s.forming.as_ref().filter(traded))
        .max_by_key(|bar| bar.timestamp)
        .or_else(|| {
            series().filter_map(|s| s.closed.last().filter(traded)).max_by_key(|bar| bar.timestamp)
        })
        .map(|bar| bar.close)
}

impl SnapshotView<'_> {
    /// The latch's row of the PRIMARY group (`Portfolio::group_curves`): its base, curve and peak, the numbers it acted
    /// on. `None` with no `max_drawdown` or before the first sweep.
    fn primary_curve(&self) -> Option<&vike_execution::GroupCurve> {
        crate::summary::latch_primary_row(&self.0.portfolio)
    }
}

impl SnapshotFacts for SnapshotView<'_> {
    /// **The last traded price, the line the chart draws, NEVER a mid** (owner, 2026-11-15: an alert compares against
    /// the last trade), from the first source that has one, none of which costs the core anything:
    ///
    /// 1. the last trade price: the close of the newest FORMING bar of a trade series the core holds for the pair,
    ///    and 2. else the close of its newest CLOSED one ([`trade_close`]; every publish carries the bar cache, and
    ///    [`AlertMount::keep_alert_bars`] opens a pair's `1m` bars where its venue serves trade candles);
    /// 3. else the last trade print the venue's lane delivered ([`SymbolAdmitter::last_trade`], the price tap);
    /// 4. else the quote's SIDE for the crossing watched: the ask for [`Compare::Above`], the bid for
    ///    [`Compare::Below`] ([`SymbolAdmitter::top_of_book`]), as a buy stop and a sell stop trigger.
    ///
    /// A bar the node folds from quote mids is never read (it states no trade). `None` only while none has a price: a
    /// pair with no source at all was refused at creation ([`AlertMount::refuse_unpriced`]).
    fn last_price(&self, venue: &str, symbol: &str, op: Compare) -> Option<f64> {
        // The rule's venue word, read once (`Venue::from_word`, exact): a word this build does not know has no lane.
        let typed = vike_model::Venue::from_word(venue);
        trade_close(self.0, venue, symbol).or_else(|| self.2?.last_trade(typed?, symbol)).or_else(
            || {
                // A quote is the venue's, whichever account asks: the default account's key names it.
                let key = AccountRef::sole_account_of(typed?);
                let (bid, ask) = self.2?.top_of_book(key, symbol)?;
                Some(match op {
                    Compare::Above => ask,
                    Compare::Below => bid,
                })
            },
        )
    }

    /// The PRIMARY group's code (`"USD"` for the dollar group): the currency [`Self::drawdown_curve`] is in, so
    /// the rule's session peak starts over when the first live engine restarts into another currency.
    fn drawdown_currency(&self) -> String {
        vike_model::ledger_label(self.0.portfolio.primary_currency().as_str()).to_string()
    }

    /// Every rate that is stale while a position is open in its currency, of every RUNNING account's newest
    /// block (decision 0183): `QuoteRateView::held` is set by the engine only on a stale row, so a stale rate
    /// nobody holds anything in is not listed.
    fn stale_rates(&self) -> Vec<StaleRateFact> {
        crate::publish::current_venue_blocks(&self.0.portfolio.venues)
            .filter(|v| !v.quote_rates.is_empty())
            .flat_map(|v| {
                let running = !self.1.iter().any(|n| n.account_key() == Some(v.route_key));
                // The alert's words name the account by its routing key's word.
                let account = v.route_key.word();
                v.quote_rates.iter().filter(move |r| running && r.stale && r.held).map(move |r| {
                    StaleRateFact {
                        account: account.clone(),
                        currency: r.currency.to_string(),
                        account_ccy: v.quote_rates_in.to_string(),
                    }
                })
            })
            .collect()
    }

    fn drawdown_curve(&self) -> f64 {
        self.primary_curve().map_or_else(|| self.0.portfolio.drawdown_curve(), |g| g.curve)
    }

    /// The latch's own high-water mark of the PRIMARY group (its row of `Portfolio::group_curves`), so the rule
    /// and the latch measure one drop from one peak. `None` with no `max_drawdown` or before the first sweep.
    fn drawdown_peak(&self) -> Option<f64> {
        self.primary_curve().map(|g| g.peak)
    }

    fn capital_base(&self) -> f64 {
        self.primary_curve().map_or(self.0.portfolio.capital_base, |g| g.base)
    }

    fn pnl_total(&self) -> f64 {
        self.primary_curve().map_or_else(|| self.0.portfolio.pnl_total(), |g| g.curve - g.base)
    }

    /// The other currency groups' curves as the core's latch last measured them (decision 0183, item 13):
    /// the latch trips the whole node when any group breaches, so the rule watches each of them too. The
    /// PRIMARY group's row (`Portfolio::group_curves` lists every group since the summary line prints them
    /// all) is left out: the rule reads that group through `drawdown_curve` and [`Self::drawdown_peak`], and a
    /// second watch on it would fire a second alert for one drop.
    fn group_curves(&self) -> Vec<GroupCurveFact> {
        let primary = self.0.portfolio.primary_currency();
        self.0
            .portfolio
            .group_curves
            .iter()
            .filter(|g| g.currency != primary)
            .map(|g| GroupCurveFact {
                currency: vike_model::ledger_label(g.currency.as_str()).to_string(),
                curve: g.curve,
                peak: g.peak,
            })
            .collect()
    }

    fn reconcile_alerts(&self) -> Vec<ReconcileAlertFact<'_>> {
        self.0
            .reconcile
            .alerts
            .iter()
            .map(|a| ReconcileAlertFact {
                kind: a.kind.word(),
                detail: a.detail.as_str(),
                proposed_event_count: a.proposed_event_count,
            })
            .collect()
    }
}

/// The account an order rests on: its venue and its label; `None` for a venue word this build does not read.
fn order_account(order: &vike_execution::OrderView) -> Option<AccountRef> {
    Some(AccountRef { venue: order.venue.get()?, label: order.account.unwrap_or_default() })
}

/// **Whether an order refusal on `account` pages anyone** (the owner, 2026-12-18: order alerts for live and demo
/// accounts, as they work with venues): told unless the account's tier is `paper`, read from its one source, the tier
/// its engine runs (`VenueBlock::tier`, set from its `account.tier` row) or, for an account that does not run, its NOT
/// RUNNING row's (`ArmingNotRunningView::tier`). A paper account's refusal stays the core's log line; one whose tier
/// nothing states (no account, a venue word this build does not read) is told, never dropped.
fn pages(
    snap: &CoreSnapshot,
    stopped: &[ArmingNotRunningView],
    account: Option<AccountRef>,
) -> bool {
    let Some(account) = account else { return true };
    let tier = crate::publish::current_venue_blocks(&snap.portfolio.venues)
        .find(|block| block.route_key == account)
        .and_then(|block| block.tier)
        .or_else(|| stopped.iter().find(|row| row.account_key() == Some(account))?.tier);
    tier != Some(vike_model::AccountTier::Paper)
}

impl AlertMount {
    /// Evaluate the snapshot-driven rules against one published `CoreSnapshot` and dispatch what
    /// fired. Called once per summary tick; returns what fired (the daemon ignores it — delivery
    /// already happened inside the engine — but tests assert on it).
    pub fn on_snapshot(&mut self, snap: &CoreSnapshot, now_ms: i64) -> Vec<FiredAlert> {
        self.on_snapshot_stopped(snap, &[], now_ms)
    }

    /// [`Self::on_snapshot`] for a node that lists accounts it does NOT run (`stopped`, the publisher's
    /// `not_running`): a stopped account keeps its last block, and the stale-rate rule must not read that block's
    /// frozen rates as live ones. The summary tick calls this one.
    pub fn on_snapshot_stopped(
        &mut self,
        snap: &CoreSnapshot,
        stopped: &[ArmingNotRunningView],
        now_ms: i64,
    ) -> Vec<FiredAlert> {
        // Creation is judged on the first snapshot the core PUBLISHED (the cell starts empty at spawn): until then
        // nothing is evaluated, so no rule ever reads a node that has not said what it trades.
        let first = !self.checked;
        if first {
            if snap.portfolio.venues.is_empty() && snap.bars.is_empty() && snap.mounts.is_empty() {
                return Vec::new();
            }
            self.checked = true;
            self.refuse_unpriced(snap);
        } else {
            self.readmit_priced(snap);
        }
        self.keep_alert_bars(snap);
        let mut fired =
            self.engine.on_snapshot(&SnapshotView(snap, stopped, self.prices.as_deref()), now_ms);
        fired.extend(self.on_refused_orders(snap, stopped, now_ms));
        fired.extend(self.on_denied_orders(snap, stopped, now_ms));
        fired.extend(self.on_refused_cancels(snap, stopped, now_ms));
        fired.extend(self.on_fills(snap, first, now_ms));
        fired.extend(self.on_journal_fence_halt(snap, now_ms));
        fired.extend(self.on_mounts_halted(snap, stopped, now_ms));
        fired
    }

    /// **Strategy mounts started HALTED because their accounts do not run** (decision 0305's ruling 3: such a node
    /// starts where it used to refuse its start and page once): one `MountsHalted` event naming each account and why,
    /// which a `mounts_halted` rule tells at the first tick that sees one. An account a mount waits on is a
    /// PLACEHOLDER block (`vike_core::not_running_placeholder`: a STAND-IN under the account's key,
    /// `vike_execution::VenueBlock::stand_in`, in the in-process snapshot only) whose account `stopped` (the node's NOT
    /// RUNNING list) still lists. Once per process:
    /// placeholders are built at the start only, so the set only shrinks as accounts start.
    fn on_mounts_halted(
        &mut self,
        snap: &CoreSnapshot,
        stopped: &[ArmingNotRunningView],
        now_ms: i64,
    ) -> Vec<FiredAlert> {
        let wanted = |r: &AlertRule| r.enabled && r.trigger == RuleTrigger::MountsHalted;
        if self.mounts_halted_told || !self.engine.rules().iter().any(wanted) {
            return Vec::new();
        }
        let halted: Vec<String> = snap
            .portfolio
            .venues
            .iter()
            .filter(|b| b.stand_in)
            .filter_map(|b| stopped.iter().find(|nr| nr.account_key() == Some(b.route_key)))
            .map(|nr| format!("{} ({})", nr.route_key(), nr.reason))
            .collect();
        if halted.is_empty() {
            return Vec::new();
        }
        self.mounts_halted_told = true;
        let words = format!(
            "strategy mounts HALTED: {} account(s) they trade do not run, so every order they send there is \
             refused: {}. They trade once the account starts (vike-trader trade health)",
            halted.len(),
            halted.join(", ")
        );
        self.engine.on_event(&AlertEvent::MountsHalted { words: &words }, now_ms)
    }

    /// **The node HALTED because its journal could not write**: one `JournalFenceHalt` event, which a
    /// `journal_fence_halt` rule tells, at the first tick that sees it (`CoreSnapshot::journal_fence_halt`, the typed
    /// fact; the body is the core's `fault`, its own words: what happens, what to do, whether it lifts by itself), once
    /// per halt. A STALL's halt that lifted itself is one `JournalFenceLifted` event per lift
    /// (`CoreSnapshot::journal_fence_lifted`, decision 0279's amendment of 2026-11-25, a new value per lift), told by the
    /// same rule, and the next halt is told again. A clean restart boots without the halt (a crash's boots halted).
    fn on_journal_fence_halt(&mut self, snap: &CoreSnapshot, now_ms: i64) -> Vec<FiredAlert> {
        let mut fired = Vec::new();
        if let Some(lifted) = &snap.journal_fence_lifted
            && self.fence_lift_told.as_ref().is_none_or(|told| !Arc::ptr_eq(told, lifted))
        {
            self.fence_lift_told = Some(Arc::clone(lifted));
            let words: &str = lifted;
            fired.extend(self.engine.on_event(&AlertEvent::JournalFenceLifted { words }, now_ms));
        }
        if !snap.journal_fence_halt {
            self.fence_halt_told = false;
            return fired;
        }
        if !self.fence_halt_told {
            self.fence_halt_told = true;
            let fault = snap.fault.as_deref().unwrap_or("the command journal could not write");
            fired.extend(self.engine.on_event(&AlertEvent::JournalFenceHalt { fault }, now_ms));
        }
        fired
    }

    /// **Every rise of an order's filled quantity is one `Fill` event** (`AlertEngine::on_event`), read off the orders
    /// the snapshot publishes (an ended order stays listed for an hour): the quantity it rose by, at the price that moved
    /// its average there, so several fills between two ticks are one event at their average. The FIRST snapshot only
    /// notes what each order had filled (a resting order a restart restored keeps the fills of the run before); an
    /// order listed later is told whole (an account started later with a restored, partly filled order would be told
    /// that part again). A venue fill of no order this node lists is no row and is not told. Nothing without an
    /// enabled `Fill` rule.
    fn on_fills(&mut self, snap: &CoreSnapshot, first: bool, now_ms: i64) -> Vec<FiredAlert> {
        let wanted = |r: &AlertRule| r.enabled && matches!(r.trigger, RuleTrigger::Fill { .. });
        if !self.engine.rules().iter().any(wanted) {
            return Vec::new();
        }
        // Rebuilt every tick from the listed orders, so the memory is never longer than that list.
        let mut seen = BTreeMap::new();
        let mut fired = Vec::new();
        for order in snap.orders.iter().filter(|o| o.filled_qty > 0.0) {
            let (filled, average) = (order.filled_qty, order.average_fill_price);
            let id = order.order_client_id;
            let (before, before_average) = self.fills_seen.remove(&id).unwrap_or((0.0, 0.0));
            seen.insert(id, (filled, average));
            if first || filled <= before {
                continue;
            }
            let last_qty = filled - before;
            let venue = order.venue.to_string();
            let event = AlertEvent::Fill {
                venue: &venue,
                symbol: order.symbol.as_str(),
                side: order.side,
                last_qty,
                last_price: (filled * average - before * before_average) / last_qty,
            };
            fired.extend(self.engine.on_event(&event, now_ms));
        }
        self.fills_seen = seen;
        fired
    }

    /// **Every order the venue rejected is told ONCE, as the event of an `OrderRejected` rule**
    /// (`AlertEngine::on_event`), with its order client id, its venue and the refusal's `error` (`OrderView::error`).
    /// Read off the orders the snapshot publishes, where an ended order stays for an hour
    /// (`crates/vike-core/src/snapshot/order_window.rs`'s `ENDED_ORDER_PUBLISH_MS`), so a tick every few seconds
    /// sees each one; a restart restores only the orders still resting (decision 0120), so every refused order listed
    /// was refused in this run. A DENIED order never enters a registry, so it is told from its own list
    /// ([`Self::on_denied_orders`]).
    fn on_refused_orders(
        &mut self,
        snap: &CoreSnapshot,
        stopped: &[ArmingNotRunningView],
        now_ms: i64,
    ) -> Vec<FiredAlert> {
        let refused: Vec<&vike_execution::OrderView> = snap
            .orders
            .iter()
            .map(Arc::as_ref)
            .filter(|o| o.status == OrderStatus::Rejected)
            .collect();
        self.told_refusals.retain(|id| refused.iter().any(|o| o.order_client_id == *id));
        let mut fired = Vec::new();
        for order in refused {
            if !self.told_refusals.insert(order.order_client_id)
                || !pages(snap, stopped, order_account(order))
            {
                continue;
            }
            // the view keeps the words (`OrderView::error`); the rule reads a live code of them, made now
            let error = order.error.as_ref().map(vike_errors::KeptError::code);
            // the key's text, through the snapshot's own table, for the alert's words
            let order_client_id = snap.order_sessions.render(order.order_client_id);
            let venue = order.venue.to_string();
            let event = AlertEvent::OrderRejected {
                order_client_id: order_client_id.as_str(),
                venue: &venue,
                error: error.as_ref(),
            };
            fired.extend(self.engine.on_event(&event, now_ms));
        }
        fired
    }

    /// **Every order the core denied is told ONCE, as the event of an `OrderRejected` rule**: the gate's veto of a
    /// strategy's order or of an operator's (after the door's Ack), a mount's refused intent. Read off
    /// `CoreSnapshot::denied_orders`, the core's newest denials numbered in order, so a tick tells those past the last
    /// one it told; a denial that rolled off the list between two ticks (more than the core keeps, a few seconds
    /// apart) is never told. The event carries the refusal's `error`.
    fn on_denied_orders(
        &mut self,
        snap: &CoreSnapshot,
        stopped: &[ArmingNotRunningView],
        now_ms: i64,
    ) -> Vec<FiredAlert> {
        let mut fired = Vec::new();
        let told = self.denials_told;
        let listed = snap.denied_orders.as_deref().unwrap_or_default();
        for denied in listed.iter().filter(|d| d.sequence > told) {
            self.denials_told = denied.sequence;
            if !pages(snap, stopped, Some(denied.account)) {
                continue;
            }
            let event = &denied.event;
            let order_client_id = self.order_sessions.render(event.order_client_id);
            let error = event.error.map(vike_errors::NestedError::written);
            let alert = AlertEvent::OrderDenied {
                order_client_id: order_client_id.as_str(),
                venue: denied.venue.word(),
                error: error.as_ref(),
            };
            fired.extend(self.engine.on_event(&alert, now_ms));
        }
        fired
    }

    /// **A CANCEL the venue refused or never answered is told ONCE while its order still rests**, as a `CancelRefused`
    /// event of an `OrderRejected` rule, naming the order, its account and the cancel's typed `error` (the venue's
    /// refusal, or the core watchdog's `order.watchdog.unanswered_cancel` once the cancel outlived its bound): that order
    /// can still fill, and reconcile sees nothing wrong, since both sides list it resting. Read off
    /// `CoreSnapshot::recent_notes` (each `OrderCancelRejected` twin past the last note read, so one that rolled off the
    /// ring between two ticks is never told) and held [`CANCEL_SETTLE_MS`], then told only if the snapshot still lists
    /// the order live (`OrderStatus::is_live`): a cancel answered "already gone" by a fill that raced it ends its order
    /// within that time, and is never told.
    fn on_refused_cancels(
        &mut self,
        snap: &CoreSnapshot,
        stopped: &[ArmingNotRunningView],
        now_ms: i64,
    ) -> Vec<FiredAlert> {
        if let Some(recent) = &snap.recent_notes {
            let read = self.cancel_notes_read;
            for note in recent.notes.iter().filter(|n| n.sequence > read) {
                if let RecentLine::Order {
                    kind: EventKind::OrderCancelRejected,
                    order_client_id,
                    error,
                } = &note.line
                {
                    // the first refusal's clock, the newest refusal's error
                    self.cancels_held.entry(*order_client_id).or_insert((now_ms, None)).1 =
                        error.clone();
                }
                self.cancel_notes_read = note.sequence;
            }
        }
        let live = |key: OrderIdKey| {
            snap.orders.iter().find(|o| o.order_client_id == key && o.status.is_live())
        };
        self.cancels_told.retain(|key| live(*key).is_some());
        let mut fired = Vec::new();
        for (key, (seen_ms, error)) in std::mem::take(&mut self.cancels_held) {
            let Some(order) = live(key) else { continue };
            if self.cancels_told.contains(&key) {
                continue;
            }
            if now_ms.saturating_sub(seen_ms) < CANCEL_SETTLE_MS {
                self.cancels_held.insert(key, (seen_ms, error));
                continue;
            }
            let held_on = order_account(order);
            if !pages(snap, stopped, held_on) {
                continue;
            }
            let account = held_on.map_or_else(|| order.venue.to_string(), |a| a.word());
            let order_client_id = snap.order_sessions.render(key);
            let code = error.as_deref().map(vike_errors::KeptError::code);
            let event = AlertEvent::CancelRefused {
                order_client_id: order_client_id.as_str(),
                account: &account,
                error: code.as_ref(),
            };
            fired.extend(self.engine.on_event(&event, now_ms));
            self.cancels_told.insert(key);
        }
        fired
    }

    /// **The journal went over its size or growth row**: one `JournalGrowth` event, which a `journal_growth` rule
    /// tells. The watch (`crate::journal_watch::JournalWatch::tick`) hands each crossing over once, so the rule needs
    /// no latch.
    pub fn on_journal_growth(
        &mut self,
        reading: &crate::journal_watch::JournalReading,
        now_ms: i64,
    ) -> Vec<FiredAlert> {
        let event = AlertEvent::JournalGrowth {
            total_bytes: reading.total_bytes,
            segments: reading.segments,
            bytes_per_hour: reading.bytes_per_hour,
        };
        self.engine.on_event(&event, now_ms)
    }

    /// **A strategy mount's sandboxed process stopped or crashed again** (decision 0281): one `MountSandbox` event per
    /// change of its `(stopped, crashes)`, which a `mount_sandbox` rule tells when the process STOPPED, or when its
    /// crashes passed the rule's `restarts`. `readings` is each sandboxed mount's, read now
    /// (`crate::config::MountBuilds::sandboxes`); the supervisor keeps the crash count after the restart that
    /// followed, so a restart over before this tick is still seen. A mount's first reading is a change too, so one
    /// already stopped at the first tick is told.
    pub fn on_sandboxes(
        &mut self,
        readings: &[(String, vike_tradehub_client::wire::MountSandboxWire)],
        now_ms: i64,
    ) -> Vec<FiredAlert> {
        use vike_tradehub_client::wire::MountSandboxState;
        let wanted =
            |r: &AlertRule| r.enabled && matches!(r.trigger, RuleTrigger::MountSandbox { .. });
        if !self.engine.rules().iter().any(wanted) {
            return Vec::new();
        }
        let mut fired = Vec::new();
        for (mount_id, reading) in readings {
            let stopped = reading.state_of() == Some(MountSandboxState::Stopped);
            // One crash is one event: its `restarting` and the `running` after it count the same crashes.
            if self.sandboxes_seen.insert(mount_id.clone(), (stopped, reading.crashes))
                == Some((stopped, reading.crashes))
            {
                continue;
            }
            let words =
                format!("strategy mount {mount_id}: {}", reading.say(vike_errors::HubKey::LOCAL));
            let event =
                AlertEvent::MountSandbox { stopped, crashes: reading.crashes, words: &words };
            fired.extend(self.engine.on_event(&event, now_ms));
        }
        fired
    }

    /// How many alerts failed every ask to a webhook target since the mount, each said at `warn` when it gave up: the
    /// shared count, which the publisher puts on every frame (`PublisherHandle::count_alert_deliveries`).
    pub fn deliveries_failed(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.deliveries_failed)
    }

    /// **Stop the webhook targets' delivery threads against ONE `budget` for the set, and say what that cost**: the
    /// summary thread calls it when its loop ends, inside the teardown's bounded join. An idle target joins within one
    /// [`vike_alerting::STOP_POLL`]; one caught sending (or between two asks) is left running and said. A session in
    /// which an alert failed every ask says the total once more.
    pub fn stop_delivery(self, budget: Duration) {
        let deadline = Instant::now() + budget;
        for stop in self.delivery_stops {
            match stop.shutdown(deadline.saturating_duration_since(Instant::now())) {
                QueuedSinkOutcome::Joined { dropped: 0, .. } => {}
                QueuedSinkOutcome::Joined { name, dropped, .. } => tracing::warn!(
                    target_name = %name, dropped,
                    "alert delivery stopped: {dropped} alert(s) were never sent to this target this session (a full \
                     queue, or still queued at the stop)"
                ),
                QueuedSinkOutcome::Abandoned { name, dropped, mid_delivery, .. } => tracing::warn!(
                    target_name = %name, dropped, mid_delivery,
                    "alert delivery did not stop inside its budget and its thread was left running; with \
                     mid_delivery the alert it was sending may not arrive"
                ),
            }
        }
        let failed = self.deliveries_failed.load(Ordering::Relaxed);
        if failed > 0 {
            tracing::warn!(
                failed,
                "alerting stopped: {failed} alert(s) failed every ask to their webhook target this session"
            );
        }
    }

    /// Price the rules' pairs through `prices` too (production: the control door's source, `TradeLeaseRegistry`), so
    /// a pair with no bar series in the core reads the last trade print and then the quote's side, and its `1m` bars
    /// are opened where its venue serves them. Without it a rule's pair is priced by the core's bars alone.
    #[must_use]
    pub fn with_prices(mut self, prices: Option<Arc<dyn SymbolAdmitter>>) -> Self {
        self.prices = prices;
        self
    }

    /// Say a denied order's id through `sessions`, the core's table (`vike_core::CoreHandle::order_sessions`): its keys
    /// mean nothing under another. Without it every key renders as no id.
    #[must_use]
    pub fn with_order_sessions(mut self, sessions: Arc<dyn OrderSessionsRender>) -> Self {
        self.order_sessions = sessions;
        self
    }

    /// The `Price` rules refused at creation and still off, `(rule id, why)`: each was said at `warn`, and leaves this
    /// list (switched back on, said once) when its pair gets a price source ([`Self::readmit_priced`]).
    pub fn refused(&self) -> &[(String, String)] {
        &self.refused
    }

    /// **A `Price` rule on a pair this node has NO price for is refused at creation, with the reason** (it would sit
    /// there and never fire): off, and said once at `warn`, until its pair gets one ([`Self::readmit_priced`]). A pair HAS a price when the core holds a bar series
    /// of it or a mount trades it, or when the node runs a price feed for its venue ([`SymbolAdmitter::price_source`])
    /// and that venue serves trade candles ([`Self::keep_alert_bars`] opens them) or its lane already delivered a trade or a
    /// quote of it.
    fn refuse_unpriced(&mut self, snap: &CoreSnapshot) {
        let rules = self.engine.rules().to_vec();
        for rule in rules.iter().filter(|r| r.enabled) {
            let RuleTrigger::Price { venue, symbol, .. } = &rule.trigger else { continue };
            let Some(why) = unpriced(snap, self.prices.as_deref(), venue, symbol) else { continue };
            tracing::warn!(
                rule = %rule.id, %venue, %symbol,
                "alert rule REFUSED: {why}. It would never fire, so it is off until its pair gets a price source \
                 (an admission, its bars, a mount, a feed of its venue): then it switches back on by itself"
            );
            self.engine.set_enabled(&rule.id, false);
            self.refused.push((rule.id.clone(), why));
        }
    }

    /// **A refused rule switches back ON by itself once its pair has a price source** (the symbol is admitted, its
    /// bars arrive, a mount trades it, its lane delivers a trade or a quote), read off the snapshot the tradehub
    /// already publishes and the price source, never the core; said once at `warn`. Its own evaluation state starts
    /// over (it seeds on its next observation); every other rule's is untouched. Per summary tick, and only while
    /// something is refused.
    fn readmit_priced(&mut self, snap: &CoreSnapshot) {
        if self.refused.is_empty() {
            return;
        }
        let (engine, prices) = (&mut self.engine, self.prices.as_deref());
        let rules = engine.rules().to_vec();
        self.refused.retain(|(id, _)| {
            let Some(RuleTrigger::Price { venue, symbol, .. }) =
                rules.iter().find(|r| &r.id == id).map(|r| &r.trigger)
            else {
                return true;
            };
            if unpriced(snap, prices, venue, symbol).is_some() {
                return true;
            }
            tracing::warn!(
                rule = %id, %venue, %symbol,
                "alert rule back ON: {venue} {symbol} now has a price source"
            );
            engine.set_enabled(id, true);
            false
        });
    }

    /// **Every enabled `Price` rule's pair gets its bar close**: a pair the core holds no bar series of, on a venue
    /// that serves TRADE candles ([`trade_bars`]), has its `1m` bars opened through the price source (the way a mount the boot did not wire
    /// gets its candles, decision 0245). Idempotent: the source opens each series once and asks a refused one again
    /// about once a minute. Nothing without a source.
    fn keep_alert_bars(&self, snap: &CoreSnapshot) {
        let Some(prices) = self.prices.as_deref() else { return };
        let wanted: Vec<SeriesKey> = self
            .engine
            .rules()
            .iter()
            .filter(|r| r.enabled)
            .filter_map(|r| match &r.trigger {
                RuleTrigger::Price { venue, symbol, .. } => Some((venue, symbol)),
                _ => None,
            })
            .filter(|(venue, symbol)| {
                trade_bars(venue) && trade_close(snap, venue, symbol).is_none()
            })
            // a rule's words are typed here, where its series enters the bar keeper; `trade_bars` named a roster
            // venue, so nothing it passed is refused
            .filter_map(|(venue, symbol)| {
                SeriesKey::from_words(venue, symbol, ALERT_BAR_INTERVAL).ok()
            })
            .collect();
        if !wanted.is_empty() {
            prices.keep_bars(&wanted);
        }
    }

    /// How many rules were loaded (ENABLED and disabled alike) — for the mount banner.
    pub fn rule_count(&self) -> usize {
        self.engine.rules().len()
    }

    /// How many of those are enabled, i.e. can actually fire.
    pub fn enabled_count(&self) -> usize {
        self.engine.rules().iter().filter(|r| r.enabled).count()
    }

    /// The loaded rules, enabled or not (what the model drift watch picks its rules from).
    pub fn rules(&self) -> &[AlertRule] {
        self.engine.rules()
    }

    /// Take the model drift readings the drift watch measures OFF this thread (`ModelDrift` rules, book W9):
    /// each one is evaluated by [`Self::on_drift_readings`] on the summary tick, against this one engine's
    /// rule state and sinks. Without it (no enabled `ModelDrift` rule) nothing is drained.
    #[must_use]
    pub fn with_drift_readings(mut self, readings: Option<Receiver<AlertSignal>>) -> Self {
        self.drift_readings = readings;
        self
    }

    /// Evaluate every model drift reading that arrived since the last tick and dispatch what fired. A watch that
    /// ended (its sender dropped) leaves nothing to read, which is no alert.
    pub fn on_drift_readings(&mut self, now_ms: i64) -> Vec<FiredAlert> {
        let Some(readings) = self.drift_readings.as_ref() else { return Vec::new() };
        let mut fired = Vec::new();
        while let Ok(reading) = readings.try_recv() {
            fired.extend(self.engine.on_signal(&reading, now_ms));
        }
        fired
    }
}

/// **Why a `Price` rule on `(venue, symbol)` would have NO price on this node**, or `None` when it has a source
/// ([`AlertMount::refuse_unpriced`]'s rule).
fn unpriced(
    snap: &CoreSnapshot,
    prices: Option<&dyn SymbolAdmitter>,
    venue: &str,
    symbol: &str,
) -> Option<String> {
    if trade_close(snap, venue, symbol).is_some()
        || snap
            .mounts
            .iter()
            .any(|m| m.venue.is_some_and(|v| v.word() == venue) && m.symbol == symbol)
    {
        return None;
    }
    if let Some(why) = unlisted(venue, symbol) {
        return Some(why);
    }
    let Some(prices) = prices else {
        return Some(format!(
            "this node takes no venue's prices but its mounts' (no gatewayhub price feed), and no mount trades \
             {venue} {symbol}"
        ));
    };
    // The rule's venue word, read once (`Venue::from_word`, exact): a word this build does not know has no feed, said
    // in the price source's own words for a venue it runs none for.
    let Some(typed) = vike_model::Venue::from_word(venue) else {
        return Some(format!("this node runs no price feed for {venue}"));
    };
    if let Err(why) = prices.price_source(typed) {
        return Some(why);
    }
    if trade_bars(venue)
        || prices.last_trade(typed, symbol).is_some()
        || prices.top_of_book(AccountRef::sole_account_of(typed), symbol).is_some()
    {
        return None;
    }
    Some(format!(
        "{venue} serves no trade candles, and this node holds no trade print or quote of {symbol} (no mount trades it \
         and no account holds its price lane)"
    ))
}

/// **Why `symbol` is not a symbol `venue` lists**: the venue's kept instrument list (`vike_catalog::kept_list`) carries
/// no row whose USER name it is (decision 0290), so its lanes never deliver a price (`binance BTCUSD`, where binance
/// lists `BTCUSDT`). The words name up to three listed user names close to it. `None` when the list carries it, or
/// when no list is held (nothing to judge by). A refused rule is judged again on every tick ([`AlertMount::readmit_priced`]), so a list refreshed with the
/// symbol switches it back on.
fn unlisted(venue: &str, symbol: &str) -> Option<String> {
    let rows = vike_catalog::kept_list(venue)?;
    if vike_catalog::kept_row_of_user_name(&rows, venue, symbol).is_ok() {
        return None;
    }
    if rows.iter().any(|row| row.venue.word() == venue && row.naming.is_none()) {
        // A list written before names were stored names nothing: say the refresh that names it.
        return Some(vike_catalog::predates_symbol_names(venue));
    }
    let bare = |s: &str| -> String {
        s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
    };
    let wanted = bare(symbol);
    let mut close: Vec<String> = rows
        .iter()
        .filter(|row| row.venue.word() == venue)
        .filter_map(|row| vike_catalog::user_name_of_row(row).ok())
        .filter(|user| {
            let user = bare(user);
            !user.is_empty()
                && !wanted.is_empty()
                && (user.starts_with(&wanted) || wanted.starts_with(&user))
        })
        .collect();
    close.sort_by_key(|user| (user.len().abs_diff(symbol.len()), user.clone()));
    close.dedup();
    close.truncate(3);
    let spelled = if close.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = close.iter().map(|raw| format!("`{raw}`")).collect();
        format!(" (it lists {})", names.join(", "))
    };
    Some(format!(
        "{venue}'s kept instrument list has no `{symbol}`{spelled}, so no price of it ever reaches this node: write the \
         rule with its user name (decision 0290)"
    ))
}

/// Load a rule set from a caller-resolved path — a thin, testable wrapper over
/// [`vike_alerting::persist::load_path`] so the daemon binary owns the path resolution (and
/// therefore the env read). Absent ⇒ `None`, the OFF state. A file that is not read (an older
/// build's words, or corrupt) is `None` too, after one `error` line naming the file and what to
/// do: a bad file never bricks the daemon, and nothing writes over it. ONE rule this build cannot
/// read (a `kind` a newer build added: a rollback) is left out alone and said at `error`, and every
/// other rule loads (`load_path` reads rule by rule). A rule the file holds but that could never
/// fire is switched off here ([`refuse_unknown_divergence_kinds`]).
pub fn load_rules(path: &Path) -> Option<AlertRuleSet> {
    let mut set = vike_alerting::persist::load_path(path).unwrap_or_else(|hint| {
        tracing::error!("{hint}");
        None
    })?;
    refuse_unknown_divergence_kinds(&mut set);
    Some(set)
}

/// **A `ReconciliationAlert` rule naming a divergence kind that does not exist is refused at load**: it
/// would never fire (the evaluator matches the held alert's word exactly), so it is OFF, said once at
/// `error` with the words it may name. `vike-alerting` is vike-free and keeps the kind a `String`, so
/// this loader holds it to `vike_model::ReconcileDivergenceKind`. In memory only: the file is not
/// rewritten, and a rule naming no kind (every held alert) is untouched.
fn refuse_unknown_divergence_kinds(set: &mut AlertRuleSet) {
    for rule in set.rules.iter_mut().filter(|r| r.enabled) {
        let RuleTrigger::ReconciliationAlert { divergence_kind: Some(kind) } = &rule.trigger else {
            continue;
        };
        if vike_model::ReconcileDivergenceKind::from_word(kind).is_some() {
            continue;
        }
        tracing::error!(
            rule = %rule.id, %kind,
            "alert rule REFUSED: `{kind}` is no reconcile divergence kind, so it would never fire; it is off \
             until the rule names one of {}",
            vike_model::ReconcileDivergenceKind::WORDS.join(", ")
        );
        rule.enabled = false;
    }
}

/// Mount the engine IFF `rules` carries at least one ENABLED rule — the DEFAULT-OFF gate.
///
/// `None` is returned for all three "unconfigured" shapes (no file ⇒ `rules: None`; a file with an
/// empty `rules` array; a file whose every rule is `enabled: false`), and in that case NOTHING is
/// constructed: no engine, no [`LogSink`], and — critically — no `WebhookSink`.
///
/// `webhooks` is a THUNK, not a value, precisely so the gate runs FIRST: an unconfigured daemon
/// never calls it, so no webhook target is built and no sink holds a Telegram token on the OFF path.
/// The store read is the binary's, and it happens at boot either way: the thunk is
/// `|| webhook_configs_from_env(&workspace_credentials())` (`crates/vike-tradehub/src/tradehub_cli/paths.rs`'s
/// `maybe_mount_alerts`), over the map the boot read, which carries the pager's names held from
/// `keys.db`, so the read is at `Layer::Binary` where the settings-registry rule puts it.
///
/// Past the gate, a rule naming a target the thunk did not configure is refused
/// (`refuse_unconfigured_targets`), and each configured target is built by `vike_alerting::queued_ureq_webhook_sinks`:
/// a queue in front of a target that asks again, so the summary tick only enqueues and the asks again sleep on the
/// target's own thread; an alert that failed every ask is counted in [`AlertMount::deliveries_failed`].
pub fn maybe_mount<F>(rules: Option<AlertRuleSet>, webhooks: F) -> Option<AlertMount>
where
    F: FnOnce() -> Vec<WebhookConfig>,
{
    let mut set = rules?;
    if !set.rules.iter().any(|r| r.enabled) {
        return None;
    }
    let configs = webhooks();
    refuse_unconfigured_targets(&mut set, &configs);
    let failed = Arc::new(AtomicU64::new(0));
    let mut sinks: Vec<Box<dyn AlertSink>> = vec![Box::new(LOG_SINK)];
    let (targets, stops) =
        queued_ureq_webhook_sinks(configs, DEFAULT_QUEUE_CAPACITY, &failed, Some(error_words));
    sinks.extend(targets);
    let mut mount = mount_with_sinks(set, sinks);
    mount.deliveries_failed = failed;
    mount.delivery_stops = stops;
    Some(mount)
}

/// **A rule that delivers to a webhook target this node does not configure is refused at mount**: no sink is built
/// for that name, so the rule would never be told there. It is OFF, said once at `error` with the targets that are
/// configured and the credential rows that configure one (`vike_alerting::WEBHOOK_KEYS`, names only). In memory only,
/// as [`refuse_unknown_divergence_kinds`]: the file is not rewritten.
fn refuse_unconfigured_targets(set: &mut AlertRuleSet, configs: &[WebhookConfig]) {
    let configured: Vec<&str> = configs.iter().map(|c| c.name.as_str()).collect();
    for rule in set.rules.iter_mut().filter(|r| r.enabled) {
        let missing: Vec<&str> = rule
            .targets
            .webhooks
            .iter()
            .map(String::as_str)
            .filter(|name| !configured.contains(name))
            .collect();
        if missing.is_empty() {
            continue;
        }
        let missing = missing.join(", ");
        let present = if configured.is_empty() { "none".into() } else { configured.join(", ") };
        tracing::error!(
            rule = %rule.id, targets = %missing,
            "alert rule REFUSED: it delivers to the webhook target(s) {missing}, which this node does not \
             configure (configured: {present}), so it would never be told there; it is off until each \
             target it names is configured (the credential rows {}) or it names only configured ones",
            vike_alerting::WEBHOOK_KEYS.join(", ")
        );
        rule.enabled = false;
    }
}

/// [`maybe_mount`] with the sinks supplied directly — the TEST seam (an `InProcessSink` or a
/// counting double stands in for the real webhook transport, so no test ever touches the network).
/// Applies the SAME default-OFF gate, so a test proving the off path proves the production one.
pub fn maybe_mount_with_sinks(
    rules: Option<AlertRuleSet>,
    sinks: Vec<Box<dyn AlertSink>>,
) -> Option<AlertMount> {
    let set = rules?;
    if !set.rules.iter().any(|r| r.enabled) {
        return None;
    }
    Some(mount_with_sinks(set, sinks))
}

/// Shared tail of the two constructors, past the gate: build the engine and register the sinks.
fn mount_with_sinks(set: AlertRuleSet, sinks: Vec<Box<dyn AlertSink>>) -> AlertMount {
    let mut engine = AlertEngine::from_rule_set(set);
    for sink in sinks {
        engine.add_sink(sink);
    }
    AlertMount {
        engine,
        prices: None,
        checked: false,
        refused: Vec::new(),
        drift_readings: None,
        told_refusals: BTreeSet::new(),
        fills_seen: BTreeMap::new(),
        denials_told: 0,
        cancel_notes_read: 0,
        cancels_held: BTreeMap::new(),
        cancels_told: BTreeSet::new(),
        order_sessions: Arc::new(OrderSessions::new()),
        fence_halt_told: false,
        fence_lift_told: None,
        mounts_halted_told: false,
        sandboxes_seen: HashMap::new(),
        deliveries_failed: Arc::new(AtomicU64::new(0)),
        delivery_stops: Vec::new(),
    }
}

#[path = "alerts_tests.rs"]
#[cfg(test)]
mod alerts_tests;
