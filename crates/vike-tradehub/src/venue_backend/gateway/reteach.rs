//! **After the gatewayhub restarts under a live lease: re-teach it, then reconcile at once** (wave 2,
//! W13; plan B.7, "orders across the hop").
//!
//! A new `gateway_epoch` means everything the gatewayhub held in memory for the account is gone: the venue
//! adapter, the bridge's order-client-id to venue-order-id map (polymarket's CLOB ids, ig's deal ids,
//! ctrader's order ids, hyperliquid's cloid registry), the dedup set, the watermark. Resting orders
//! are still at the venue (decision D6: nothing cancels on a link loss), but a CANCEL of one fails with
//! "no venue order id for ..." until something teaches the map again. The link client announces the
//! change ([`TradeLinkSignal::epoch_changed`], on the link thread) and this module is what the tradehub does
//! about it, on a thread of its own because the link thread cannot wait for its own answers:
//!
//! 1. **`AdapterStart` again** (`TradeLease::restart_adapter`), with the parameters of the first (the gatewayhub has no adapter, so
//!    nothing else works). Its answer releases the boot teaching the client held across the restart, and
//!    NOT the risk-off cancels it held: those wait for step 2's `TradeLease::release_held` (the
//!    teaching goes first, or a cancel fails with "no venue order id" on a venue whose map the restart
//!    emptied). A refused start (`NotRunning`) is said at `error`: the account no longer arms, and the
//!    held cancels become visible advisories. It reaches the observe frame too (`say_no_adapter`), because the
//!    lease stays up over it and would read as up on every surface. ONE refusal is not the end: an FX venue's start
//!    the daemon refused because the FX market is closed (`fx_market_closed`, owner ruling 2026-11-13: no login while
//!    it is closed) is said the same way, waits for the open, and is asked again once then.
//! 2. **`AdoptRestored` for EVERY resting order of the account**, read off the core's published
//!    snapshot ([`SnapshotCell`], filled by the composition root once the core is up): the same
//!    `(order client id, unified symbol)` pairs the boot restore announces, each with the venue order id the core
//!    holds for it. A hyperliquid cancel (and modify) works again, an fxcm order lists under its order client id and
//!    its venue events route to it, an IG order is cancellable again. Then `release_held`, which sends the
//!    held cancels behind that teaching.
//! 3. **`ResolveOrders` for the submits that stayed UNKNOWN across the restart** (the client asked once
//!    at the reconnect, before any adapter existed, and was always answered "no resolver").
//! 4. **The admitted symbols, told again** (`TradeLease::retell_symbols`, decision 0174): the new daemon's
//!    reconcile client reads the mounted symbol only until it is told which others the engine admitted, and
//!    the facts cache would answer the next admission without asking it. One committing `SymbolProperties` request per
//!    symbol the old daemon was told (at most `MAX_EXTRA_SYMBOLS`), BEFORE the pass below, so that pass reads
//!    them; a symbol it refuses is asked again on a capped backoff (never on a lease that closed meanwhile:
//!    the next start's boot re-admission tells it), and until it is told the core HOLDS (never retires) the
//!    orders resting on it.
//! 5. **An immediate reconcile pass** (the manager's trigger): a bridge map a reconcile fetch re-teaches
//!    (ctrader's, which its connect also seeds from the venue) is re-taught within one pass instead of one
//!    interval, and anything that happened while the gatewayhub was down is found (`MissingFill`, held
//!    under `quarantine`). ⚠ Polymarket's order-client-id-to-CLOB registry is re-taught by NOTHING: its rows carry no
//!    order client id of ours, its reconcile client only reads the registry, and step 2 does not rebuild it (that needs
//!    the order's side, which the teaching does not carry), so a pre-restart order's cancel answers "no
//!    venue order id" and its rows stay `UnknownOrder` (`crates/bridges/polymarket/CLAUDE.md`'s "UNKNOWN
//!    submits (the re-query row and its in-memory residual)").
//!
//! Failure is retried, but not for ever and not into a teardown: while the lease is open an unanswered
//! `AdapterStart` (the link flapped again) is asked again on a capped backoff, and the held risk-off
//! cancels that wait on it are released after `HELD_CANCEL_PATIENCE` to be answered. A refusal asking
//! again cannot change (`Unsupported`, `Protocol`) ends the worker at once; a client the daemon bound at
//! another tier ends the LEASE, as the boot path does; and nothing is started on a lease whose teardown
//! has begun (`TradeLease::is_stopping`). Every way out of the worker releases the held risk-off cancels: after the teaching,
//! `release_held_anyway` when it gives up or when a teardown begins (before or after the adapter answered), so the shutdown
//! sweep's cancels go out ahead of the final `Detach` instead of becoming advisories while the adapter is up. The tier mismatch
//! alone discards them, by design (the lease ends and the account does not run).
//!
//! **The same thread carries the venue-path watch** (`venue_link`): each EDGE of the path (a positive report of it
//! down, then up) reaches the core's trading status as `vike_execution::TradingStatusFact::VenueLink` on the account's
//! own lane, and a path back up pokes the account's reconcile pass (decision 0305).
//!
//! **The same thread carries the lease's late-currency watch** ([`super::late_currency`]): an fxcm lease started while
//! the venue stated no currency asks the same start again on a slow cadence, and the reply of step 1 is judged by the
//! same rule, so a currency the venue states late (a login that succeeded after the start, or a restarted daemon that
//! could log in) starts the account again on the pair that carries it, through the account watcher.

use std::cell::Cell;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use vike_execution::{
    CoreSnapshot, EventSender, ExecutionClient, RestoredOrder, TradingStatusFact,
};
use vike_gatewayhub_client::proto::{AdapterReply, AdapterStart};
use vike_gatewayhub_client::trade::{
    TradeError, TradeLease, TradeLinkSignal, TradeLinkSignalCore, TradeLinkState,
};
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountRef;
use vike_venues::reconnect::ReconnectBackoff;

use super::late_currency::{self, Heard, Late};
use super::trade_lease_registry::TradeLeaseRegistry;
use super::venue_link::{PathWatch, Reading, back_words, failing, no_adapter};
use crate::link_notes::NoteTradehubLink;

/// The core's published snapshot, late-bound: the leases are opened while the core is being assembled
/// and the snapshot exists only after it spawned. Filled once by the composition root.
pub type SnapshotCell = Arc<OnceLock<Arc<ArcSwap<CoreSnapshot>>>>;

/// How long the worker waits on its inbox before it looks at the lease again.
const POLL: Duration = Duration::from_millis(250);
/// The first pause after an unanswered `AdapterStart`, doubling to [`RETRY_MAX`].
const RETRY_FIRST: Duration = Duration::from_millis(500);
/// The longest pause between asks.
const RETRY_MAX: Duration = Duration::from_secs(5);

/// The pauses between asks of a restarted gatewayhub (the adapter's start, the symbols it refused): [`RETRY_FIRST`]
/// doubling to [`RETRY_MAX`], the one ladder (`vike_venues::reconnect::ReconnectBackoff`).
fn retry_ladder() -> ReconnectBackoff {
    ReconnectBackoff::new(RETRY_FIRST, RETRY_MAX)
}
/// How long the held risk-off cancels wait on an adapter that will not start before they are released to
/// be answered (an advisory each): a cancel left waiting for ever on a daemon that never comes back is a
/// resting order nobody is told about.
const HELD_CANCEL_PATIENCE: Duration = Duration::from_secs(30);
/// How long the worker keeps asking the restarted daemon for the symbols it refused to be told.
const RETELL_PATIENCE: Duration = Duration::from_secs(60);

/// The link signal the tradehub installs: everything [`TradeLinkSignalCore`] says, plus the epoch change
/// handed to the worker (the signal is called on the link thread, which must not wait for answers).
pub(super) struct ReteachSignal {
    core: TradeLinkSignalCore,
    tx: Sender<(u64, u64)>,
    /// Where the publisher reads the link's state from. Weak: the registry holds the session that holds this signal.
    facts: Weak<TradeLeaseRegistry>,
    route_key: AccountRef,
}

impl ReteachSignal {
    pub(super) fn new(
        core: TradeLinkSignalCore,
        tx: Sender<(u64, u64)>,
        facts: Weak<TradeLeaseRegistry>,
        route_key: AccountRef,
    ) -> Self {
        Self { core, tx, facts, route_key }
    }

    /// The link's own words (`Some`), or that it is back (`None`).
    fn tell_facts(&self, why: Option<&str>) {
        if let Some(facts) = self.facts.upgrade() {
            let said = why.map(|words| NoteTradehubLink::Said { words: words.to_string() });
            facts.set_trade_link_lost(self.route_key, said.as_ref());
        }
    }
}

impl TradeLinkSignal for ReteachSignal {
    fn link_losing(&self, why: &str) {
        // Before the lease reads down: the registry lists a down lease with these words, never with none.
        self.tell_facts(Some(why));
    }

    fn link_lost(&self, why: &str) {
        // First: the core's lane can block, and the operator's reading must not wait behind it. After a loss this
        // repeats `link_losing`'s words (the first instant is kept); a lease closed for good is told only here.
        self.tell_facts(Some(why));
        self.core.link_lost(why);
    }

    fn link_restored(&self) {
        self.tell_facts(None);
        self.core.link_restored();
    }

    fn epoch_changed(&self, old: u64, new: u64) {
        // A closed channel is a worker that has ended with its lease: nothing left to re-teach.
        let _ = self.tx.send((old, new));
    }

    fn events_missed(&self) {
        // The core waits for the pass the caller (or, after an epoch change, step 5 of the re-teaching) asks for next.
        self.core.events_missed();
    }
}

/// Everything the worker needs to answer one epoch change.
pub(super) struct Reteach {
    pub(super) session: TradeLease,
    pub(super) start: AdapterStart,
    pub(super) account: AccountRef,
    pub(super) tier: AccountTier,
    pub(super) trigger: Option<Sender<String>>,
    pub(super) cell: SnapshotCell,
    /// The lease's watch for a currency the venue did not state at its start ([`late_currency`]); `None` for
    /// every lease that needs none.
    pub(super) late: Option<Late>,
    /// The lease registry the publisher stamps the observe frame from: the venue path's state goes here.
    pub(super) facts: Arc<TradeLeaseRegistry>,
    /// The lease's watch of its adapter and its venue path (`venue_link`).
    pub(super) path: PathWatch,
    /// The account's event lane to the core: each EDGE of the venue path reaches the core's trading status on it
    /// ([`Self::tell_path_edge`]), behind the account's events.
    pub(super) events: EventSender,
    /// What THIS worker last told the core of the venue path: down (`true`) or not. The edge is read off it, never off
    /// the registry's shared entry, which a stop or an old lease's worker may clear behind this one.
    pub(super) told_down: Cell<bool>,
}

impl Reteach {
    /// Run the worker on a thread named `gateway-reteach` until the lease closes.
    pub(super) fn spawn(self, rx: Receiver<(u64, u64)>) -> std::io::Result<()> {
        std::thread::Builder::new()
            .name("gateway-reteach".to_string())
            .spawn(move || self.run(&rx))
            .map(drop)
    }

    fn run(mut self, rx: &Receiver<(u64, u64)>) {
        self.run_loop(rx);
        // The lease is over: an outage it reported is history (`forget_lease` clears the same entry when the account
        // stops first). The core is told nothing: a lease that ends is no path that came back (the trade link's own
        // loss says the account cannot trade).
        let key = self.session.account().route_key;
        self.facts.set_venue_link_down(key, None);
        self.facts.note_venue_path_up(key, false);
    }

    /// **The lease is up and the gatewayhub has no adapter behind it**, in the words of whatever said so. The lease reads
    /// up on every surface and nothing else looks, so this is the one place the operator can hear of it.
    fn say_no_adapter(&self, why: &NoteTradehubLink) {
        let key = self.session.account().route_key;
        self.facts.set_venue_link_down(key, Some(no_adapter(key, why)));
        self.tell_path_edge(true);
    }

    /// **Tell the core's trading status an EDGE of the venue path** (decision 0305: `VenueLinkDown`), AFTER the registry
    /// write, so the operator's reading never waits behind the core's lane. The edge is against what this worker told
    /// last ([`Self::told_down`]); a path only a positive report called down is down. A path back up also pokes the
    /// account's reconcile pass: the core waits for that pass (`AwaitingReconcile`), and the poke follows the fact on
    /// this one thread, so the wait is set before any pass it causes can land.
    fn tell_path_edge(&self, down: bool) {
        if self.told_down.replace(down) == down {
            return;
        }
        let route_key = self.session.account().route_key;
        // Stamped before the send and the poke, on the wall clock the reconcile manager stamps its passes with: the
        // poked pass begins after it, and one fetched before the path came back does not end the wait.
        let at_ms = vike_model::now_ms();
        let fact = TradingStatusFact::VenueLink { route_key, up: !down, at_ms };
        // A closed lane is a core that has gone: nothing left to tell.
        let _ = self.events.trading_status_fact(fact);
        if !down && let Some(trigger) = &self.trigger {
            let _ = trigger.send(route_key.word());
        }
    }

    fn run_loop(&mut self, rx: &Receiver<(u64, u64)>) {
        let mut late = self.late.take();
        let mut path = self.path;
        loop {
            match rx.recv_timeout(POLL) {
                Ok((old, new)) => {
                    // A burst of changes (a restart that flapped) is one re-teaching of the last.
                    let mut new = new;
                    while let Ok((_, n)) = rx.try_recv() {
                        new = n;
                    }
                    // A change that arrives while the re-teaching is still asking the daemon for
                    // symbols is answered next, at once, not after the patience runs out.
                    let mut change = Some((old, new));
                    while let Some((o, n)) = change {
                        change = self.reteach(rx, o, n, &mut late);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.session.link_state() == TradeLinkState::Closed {
                        return;
                    }
                    if let Some(watch) = late.as_mut().filter(|w| w.due(Instant::now())) {
                        self.ask_currency(watch);
                    }
                    if path.due(Instant::now()) {
                        self.ask_path(&mut path);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if late.as_ref().is_some_and(Late::is_over) {
                late = None;
            }
        }
    }

    /// **One ask of the venue-path watch** (`venue_link`): the daemon's status, judged. A failed ask (the link is
    /// down, the daemon is busy) says nothing and is the next period's; a lease that is closing is not asked. The
    /// loss of the path and its return are each said once ([`say_path`]), because the engine itself stays `RUNNING`.
    fn ask_path(&self, watch: &mut PathWatch) {
        watch.asked(Instant::now());
        if self.gone() {
            return;
        }
        let Ok(status) = self.session.status() else { return };
        // The account's own route key: `self.start` is the start as the node built it, which the link names the account
        // on only when it sends it.
        let key = self.session.account().route_key;
        if let Some(count) = watch.foreign_ids_due(Instant::now(), &status) {
            say_foreign_ids(self.account.venue.word(), key, count);
        }
        let reading = watch.hear(key, &status);
        say_path(self.account.venue.word(), key, &reading);
        match reading {
            Reading::Nothing => {}
            Reading::Up { .. } => {
                self.facts.set_venue_link_down(key, None);
                // A daemon that reports no path said nothing of the path: only a report reads up.
                self.facts.note_venue_path_up(key, status.venue_link.is_some());
                self.tell_path_edge(false);
            }
            Reading::Down { down, .. } => {
                self.facts.note_venue_path_up(key, false);
                if down.no_adapter {
                    self.facts.note_no_adapter(key, down);
                } else {
                    self.facts.set_venue_link_down(key, Some(down));
                }
                self.tell_path_edge(true);
            }
        }
    }

    /// **One ask of the late-currency watch** ([`late_currency`]): while the daemon calls the adapter up, the SAME
    /// `AdapterStart` is sent again (a plain start, not `restart_adapter`: nothing is taught, nothing is held), and
    /// the reply is judged ([`Self::hear_currency`]). Not asked of a lease that is closing, nor of an adapter the
    /// daemon does not call up (a question must not revive a dead one); a failed ask is the next pause's.
    fn ask_currency(&self, watch: &mut Late) {
        watch.asked(Instant::now());
        if self.gone() || !matches!(self.session.status(), Ok(s) if s.adapter_up) {
            return;
        }
        if let Ok(reply) = self.session.start_adapter(self.start.clone()) {
            self.hear_currency(watch, &reply);
        }
    }

    /// What a reply of the start says about the account's money, for a lease the venue gave no word on: a currency
    /// the venue states now and a pair follows asks the account watcher to start the account again (it decides
    /// whether it may, [`late_currency`]); one no pair follows is said once and left as it is.
    fn hear_currency(&self, watch: &mut Late, reply: &AdapterReply) {
        match watch.hear(self.account.venue.word(), self.tier, &self.start.symbol, reply) {
            Heard::Nothing => {}
            Heard::Moves { currency: currency_value, pair } => {
                tracing::warn!(
                    venue = %self.account.venue, route_key = %watch.route_key(),
                    "{}: the venue now states the account's money is {currency_value}, which this account's engine was NOT \
                     started on (the venue stated none at its start, so the ledger is anchored to an assumed \
                     currency on the mount `{}`). Asking the account watcher to start the account again, \
                     which starts the session on `{pair}`: it does so only while the account holds no position \
                     and no live order",
                    self.account.venue, self.start.symbol
                );
                late_currency::request_remount(watch.route_key());
            }
            Heard::Stays { currency: currency_value } => tracing::info!(
                venue = %self.account.venue, route_key = %watch.route_key(),
                "{}: the venue now states the account's money is {currency_value}; no pair carries that ledger for this \
                 venue, so the engine stays as it was (anchored to the currency it was assumed in, balance \
                 held) until the account is started again (`account.active` off and on)",
                self.account.venue
            ),
        }
    }

    /// The resting orders of this account, with the venue order id the core holds. Empty before the core is up.
    pub(super) fn resting(&self) -> Vec<RestoredOrder> {
        resting_orders(
            self.cell.get().map(|c| c.load_full()).as_deref(),
            self.account,
            self.session.order_sessions(),
        )
    }

    /// The lease is over or going over: nothing new may be started on it.
    fn gone(&self) -> bool {
        self.session.link_state() == TradeLinkState::Closed || self.session.is_stopping()
    }

    /// **Wait for the FX week to open** for this lease's venue (`vike_venues::session::fx_login_closed_until`, on the
    /// wall clock): ONE wait, looked at every [`POLL`] only so a lease that closes meanwhile ends it. `false` when the
    /// lease went first.
    fn wait_for_the_fx_open(&self) -> bool {
        while vike_venues::session::fx_login_closed_until(self.account.venue, vike_model::now_ms())
            .is_some()
        {
            if self.gone() {
                return false;
            }
            std::thread::sleep(POLL);
        }
        !self.gone()
    }

    fn reteach(
        &self,
        rx: &Receiver<(u64, u64)>,
        old: u64,
        new: u64,
        late: &mut Option<Late>,
    ) -> Option<(u64, u64)> {
        tracing::warn!(
            venue = %self.account.venue, old_epoch = old, new_epoch = new,
            "the gatewayhub restarted under this account's lease: starting the adapter again, \
             re-teaching its resting orders and reconciling at once"
        );
        let mut ladder = retry_ladder();
        let asked_since = Instant::now();
        let mut said_patience = false;
        loop {
            // Not during a teardown either: the lease's final `Detach` would retire an adapter started
            // in the ack drain, so the start would be spent on nothing.
            if self.gone() {
                // ...and the held risk-off cancels are not left held for a re-teaching that will not happen
                // (W13c): they go out ahead of the final `Detach`, the adapter's answer or not.
                self.session.release_held_anyway();
                return None;
            }
            match self.session.restart_adapter(self.start.clone()) {
                Ok(reply @ AdapterReply::Running { bound_tier, .. }) => {
                    if bound_tier != self.tier {
                        // As strict as the boot path (`VenueBackendGateway::start_adapter`): a client the
                        // daemon bound at another tier is a live order path the operator did not ask
                        // for (or a downgrade the account never agreed to). The lease ends; the held
                        // cancels get their advisory at the close, and the account takes no more orders.
                        tracing::error!(
                            venue = %self.account.venue,
                            "the restarted gatewayhub bound a client at tier {bound_tier} but the \
                             account's row states {}: refused, the lease is detached and the account \
                             does NOT RUN",
                            self.tier
                        );
                        // The engine stays published: the lease this ends must not read as healthy.
                        let why = NoteTradehubLink::BoundAtAnotherTier {
                            bound: bound_tier.to_string(),
                            stated: self.tier.to_string(),
                        };
                        self.facts
                            .set_trade_link_lost(self.session.account().route_key, Some(&why));
                        self.session.detach();
                        return None;
                    }
                    // The restarted daemon may have logged in where the first one could not: a currency it states
                    // now, for a lease the venue gave no word on, is the late-currency watch's to judge.
                    if let Some(watch) = late.as_mut() {
                        self.hear_currency(watch, &reply);
                    }
                    // A refusal this worker said earlier is over.
                    self.facts.set_venue_link_down(self.session.account().route_key, None);
                    self.tell_path_edge(false);
                    break;
                }
                // The restarted daemon makes no FX login while the FX market is closed (owner ruling 2026-11-13): the
                // account waits for the open and is asked for ONCE then, not given up on and not asked on a backoff.
                Ok(AdapterReply::NotRunning { block_word, refusal_text })
                    if block_word.block() == vike_model::ArmingBlock::FxMarketClosed =>
                {
                    tracing::warn!(
                        venue = %self.account.venue,
                        "the restarted gatewayhub did not start this account's adapter ({refusal_text}): its held \
                         cancels are answered as advisories, its resting orders stay at the venue, and the adapter \
                         is asked for again at the FX open"
                    );
                    self.say_no_adapter(&NoteTradehubLink::NoAdapterRefused {
                        words: refusal_text,
                    });
                    self.session.release_held();
                    if !self.wait_for_the_fx_open() {
                        self.session.release_held_anyway();
                        return None;
                    }
                    // The daemon's clock may be a moment behind this one: the ask after the open is paced too.
                    std::thread::sleep(ladder.failed());
                }
                Ok(AdapterReply::NotRunning { block_word, refusal_text }) => {
                    tracing::error!(
                        venue = %self.account.venue, block_word = %block_word,
                        "the restarted gatewayhub did NOT start this account's adapter ({refusal_text}): \
                         the account no longer trades; its held cancels are answered as advisories and \
                         its resting orders stay at the venue for the operator"
                    );
                    self.say_no_adapter(&NoteTradehubLink::NoAdapterRefused {
                        words: refusal_text,
                    });
                    self.session.release_held();
                    return None;
                }
                // A refusal that asking again cannot change: the daemon lacks the verb, or answered it
                // with something it cannot (a desync). Said once; the held cancels are released to be
                // answered, not left waiting on an adapter that will never come.
                Err(e @ (TradeError::Unsupported(_) | TradeError::Protocol(_))) => {
                    tracing::error!(
                        venue = %self.account.venue,
                        "re-starting the adapter after a gatewayhub restart was refused ({e}): not \
                         asking again; the account's orders fail until the tradehub or the gatewayhub \
                         is fixed"
                    );
                    self.say_no_adapter(&NoteTradehubLink::NoAdapterRestartRefused {
                        error: e.to_string(),
                    });
                    self.session.release_held_anyway();
                    return None;
                }
                // A link that came back mid-ask, a silent daemon: asked again for as long as the lease
                // lives. But the held risk-off cancels do not wait on it for ever: past
                // `HELD_CANCEL_PATIENCE` they are released, to be answered (as advisories) by a daemon
                // with no adapter, and the failure is said at `error`.
                Err(e) => {
                    if !said_patience && asked_since.elapsed() >= HELD_CANCEL_PATIENCE {
                        said_patience = true;
                        tracing::error!(
                            venue = %self.account.venue,
                            "the adapter could not be restarted for {HELD_CANCEL_PATIENCE:?} after a \
                             gatewayhub restart ({e}): releasing the held risk-off cancels to be \
                             answered; the adapter is still asked for"
                        );
                        self.say_no_adapter(&NoteTradehubLink::NoAdapterStillAsked {
                            patience: format!("{HELD_CANCEL_PATIENCE:?}"),
                            error: e.to_string(),
                        });
                        self.session.release_held_anyway();
                    }
                    let pause = ladder.failed();
                    tracing::warn!(
                        venue = %self.account.venue, retry_in_ms = pause.as_millis(),
                        "re-starting the adapter after a gatewayhub restart did not land ({e}); asking again"
                    );
                    std::thread::sleep(pause);
                }
            }
        }
        if self.gone() {
            // The adapter ANSWERED and the shutdown sweep's risk-off cancels are held for the teaching this
            // worker will no longer queue: send them (W13c). Left held, `close_for_good` turns them into
            // advisories while the adapter is up and the orders keep resting.
            self.session.release_held_anyway();
            return None;
        }

        let resting = self.resting();
        if !resting.is_empty() {
            tracing::info!(
                venue = %self.account.venue, orders = resting.len(),
                "re-teaching the restarted gatewayhub's adapter {} resting order(s)", resting.len()
            );
            self.session.execution_client().adopt_restored(&resting, self.session.order_sessions());
        }
        // The held risk-off cancels follow the teaching (the boot teaching went out with the adapter's
        // answer, the orders minted since boot just now): a cancel ahead of it fails with "no venue
        // order id" on a venue whose map the restart emptied. FIFO behind the frame above.
        self.session.release_held();

        let unknown = self.session.unknown_order_keys();
        if !unknown.is_empty() {
            match self.session.resolve_orders(&unknown) {
                Ok(results) => tracing::warn!(
                    venue = %self.account.venue, asked = unknown.len(), answered = results.len(),
                    "{} submit(s) were Written across the gatewayhub restart; the venue's own event, \
                     the reconcile pass below and the stuck-order watchdog settle them",
                    unknown.len()
                ),
                Err(e) => {
                    let sessions = self.session.order_sessions();
                    let order_client_ids: Vec<_> =
                        unknown.iter().map(|key| sessions.render(*key)).collect();
                    tracing::error!(
                        venue = %self.account.venue, order_client_ids = ?order_client_ids,
                        "submits Written across the gatewayhub restart stay UNKNOWN and could not be \
                         resolved ({e}); the reconcile pass and the watchdog are the backstop"
                    )
                }
            }
        }

        // 3b. The admitted symbols (decision 0174): the new daemon's reconcile client reads the mounted
        // symbol only until it is told which others the engine admitted, and the node's facts cache
        // would answer the next admission without ever asking. Ask for every one the old daemon was
        // told, BEFORE the pass below, so that pass reads them.
        let mut refused = self.retell();
        if let Some(trigger) = &self.trigger {
            // A closed trigger is a manager that has stopped (teardown): nothing to reconcile for.
            let _ = trigger.send(self.session.account().route_key.word());
        }
        self.retell_until_told(rx, &mut refused)
    }

    /// Tell the new daemon the symbols the old one was told; the ones it refused, with its reason.
    /// Each refusal is said at `error`: the core HOLDS (never retires) the orders on a symbol the
    /// client was not told, and an operator should know there are some. Not on a lease that closed
    /// meanwhile: nothing asks again on it, and [`Self::retell_until_told`] says so once.
    fn retell(&self) -> Vec<(String, String)> {
        let refused = self.session.retell_symbols();
        if self.gone() {
            return refused;
        }
        for (symbol, why) in &refused {
            tracing::error!(
                venue = %self.account.venue, %symbol,
                "the restarted gatewayhub's reconcile client could not be told `{symbol}` ({why}): \
                 orders resting on it are HELD, not adopted, until it is told; asking again"
            );
        }
        refused
    }

    /// Ask again, on the capped backoff and for at most [`RETELL_PATIENCE`], for the symbols the new
    /// daemon refused; one more reconcile pass is requested when the last of them is told. Whatever is
    /// still refused afterwards stays owed (`TradeLease::retell_symbols` asks again) and the next
    /// order on the symbol asks the daemon itself (`TradeLeaseRegistry::admission` does not trust its cache
    /// for an untold symbol). A lease that CLOSES meanwhile (this tradehub's own stop, the `stopped` of a
    /// deploy that restarts both daemons, or a lease ended for good) ends the asking at once: no lease
    /// is left to ask on, and the next tradehub start's boot re-admission (`crate::readmit`) tells them.
    ///
    /// Returns a gatewayhub restart that arrived meanwhile (the wait listens on the epoch channel), for
    /// the caller to answer next.
    fn retell_until_told(
        &self,
        rx: &Receiver<(u64, u64)>,
        refused: &mut Vec<(String, String)>,
    ) -> Option<(u64, u64)> {
        let mut ladder = retry_ladder();
        let began = Instant::now();
        while !refused.is_empty() && !self.gone() && began.elapsed() < RETELL_PATIENCE {
            match rx.recv_timeout(ladder.failed()) {
                Ok((old, mut new)) => {
                    while let Ok((_, n)) = rx.try_recv() {
                        new = n;
                    }
                    return Some((old, new));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
            *refused = self.session.retell_symbols();
            if refused.is_empty()
                && let Some(trigger) = &self.trigger
            {
                let _ = trigger.send(self.session.account().route_key.word());
            }
        }
        if refused.is_empty() {
            return None;
        }
        let symbols: Vec<&str> = refused.iter().map(|(s, _)| s.as_str()).collect();
        if self.gone() {
            tracing::warn!(
                venue = %self.account.venue, ?symbols, why = %refused[0].1,
                "the lease closed before the restarted gatewayhub's reconcile client was told these symbols \
                 (this tradehub is stopping, or the lease ended): nothing asks again on it; the next tradehub \
                 start re-admits them at boot"
            );
        } else {
            tracing::error!(
                venue = %self.account.venue, ?symbols,
                "gave up telling the restarted gatewayhub's reconcile client these symbols after \
                 {RETELL_PATIENCE:?}; their orders stay HELD until an order on the symbol, the next \
                 gatewayhub restart or the next tradehub start tells it"
            );
        }
        None
    }
}

/// The live orders of the account `account` in `snapshot` (each row's book compared as the typed key,
/// `crate::server::refusal::order_account`), each with its unified symbol and the venue order
/// id the core's registry holds (the accept's, or a modify's that replaced it; an empty one is none): the shape
/// `ExecutionClient::adopt_restored` takes. The id is what lets a bridge that keys its state by the venue's id
/// (fxcm's routes and its reconcile listing, IG's `dealId`s, hyperliquid's `oid`) rebuild it. `None` (no core
/// yet) is none. Each id is keyed in `sessions`, the table of the client it is handed to.
pub fn resting_orders(
    snapshot: Option<&CoreSnapshot>,
    account: AccountRef,
    sessions: &vike_order_sessions::OrderSessions,
) -> Vec<RestoredOrder> {
    let Some(snapshot) = snapshot else { return Vec::new() };
    snapshot
        .orders
        .iter()
        .filter(|o| crate::server::refusal::order_account(o) == Some(account) && o.status.is_live())
        // The row's key said through the snapshot's table, then keyed in the client's.
        .map(|o| RestoredOrder {
            order_client_id: sessions
                .parse(snapshot.order_sessions.render(o.order_client_id).as_str()),
            symbol: o.symbol.as_str().to_owned(),
            venue_order_id: o.venue_order_id.clone().filter(|id| !id.is_empty()),
        })
        .collect()
}

/// **The lines of one ask of the venue-path watch, by the path's STATE** (`venue_link`'s module doc, item 4): a loss the
/// watch calls worth saying is ERROR when the path FAILED (`venue_link::failing`) or the lease has no adapter, and WARN
/// when it is a reopen that outlived an ask (IB Gateway's nightly reset holds its link down a minute or two); the return of
/// a loss that was said is WARN, so `journalctl -p warning` shows each outage's end. No venue list chooses a level.
fn say_path(venue: &str, key: AccountRef, reading: &Reading) {
    match reading {
        Reading::Up { was_down: true } => tracing::warn!(
            venue = %venue, route_key = %key,
            "{venue}: the venue path is back: {}",
            back_words(venue)
        ),
        Reading::Down { down, newly: true } => {
            let effect = down.effect_words(vike_errors::HubKey::LOCAL);
            let line = if down.no_adapter {
                format!("{venue}: {} while the engine runs", down.say(vike_errors::HubKey::LOCAL))
            } else {
                format!(
                    "{venue}: the venue path is DOWN while the engine runs: {effect} (`trade health` says so on the \
                     engine's row)"
                )
            };
            if down.no_adapter || failing(down.failed_restarts) {
                tracing::error!(venue = %venue, route_key = %key, why = %down.why_words(vike_errors::HubKey::LOCAL), "{line}");
            } else {
                tracing::warn!(venue = %venue, route_key = %key, why = %down.why_words(vike_errors::HubKey::LOCAL), "{line}");
            }
        }
        // Nothing new: no verdict, an up with no said loss, a loss already said or not worth a line yet.
        _ => {}
    }
}

/// **The gatewayhub's foreign-id count, said** (`TradeStatusReport::foreign_ids`, the raw value: the daemon's ONE order
/// table across every account it serves, the EMPTY id included), so decision 0317's reopen condition ("a gatewayhub
/// table whose foreign ids outgrow the orders it serves") can be read off the journal over days.
/// How often: at a lease's first status report that carries the count, then at most once an hour per lease
/// ([`PathWatch::foreign_ids_due`]).
#[cold]
#[inline(never)]
fn say_foreign_ids(venue: &str, key: AccountRef, foreign_ids: u64) {
    tracing::info!(
        venue = %venue, route_key = %key, foreign_ids,
        "{venue}: the gatewayhub's order table has numbered {foreign_ids} foreign ids, the empty id included"
    );
}

#[path = "reteach_tests.rs"]
#[cfg(test)]
mod reteach_tests;
