//! One venue ACCOUNT's reconcile leg, and the manager that runs one pass over every leg.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::mpsc::WeakSender;

use vike_execution::recon::{ReconcileClient, ReconcileMassStatus, admitted_throughout};
use vike_execution::{Command, Ingest, ReconcileReports};

use super::first_balance::ReconcileFirstBalance;
use super::liveness::{
    ESCALATION_REMINDER, ReconcileLegLiveness, SUPPRESSED_REASON, staleness_threshold,
};
use super::{ReconcileConfig, ReconcileHealth, ReconcileHealthProbe};

/// **ONE venue ACCOUNT's reconcile leg** — the unit a pass runs over, and the type that keeps the
/// two facts a payload needs from collapsing back into one string.
///
/// ⚠ **This replaced a `(String, Box<dyn ReconcileClient>)` tuple whose single key was doing two
/// incompatible jobs**, and both spellings of that tuple were wrong in a different direction the
/// moment a venue had two accounts — which is exactly the failure
/// [`vike_execution::ReconcileReports`]'s own doc enumerates from the payload's side:
///
/// * Key it CANONICALLY (`"binance"`, what every default account was keyed as) and a second
///   account's pass carries `venue: "binance"` with no route key, so
///   `vike_core::runtime::CoreThread::reconcile_reports` resolves the FIRST account's engine:
///   account B's venue truth is diffed against account A's local view. Under `hybrid` that is not
///   an alert — `PositionDrift` auto-applies, rewriting A's position size onto B's number and
///   booking realized PnL at B's average price, with no operator in front of it.
/// * Key it by ROUTE KEY (`"binance#ALT"`, what the runtime assembly's account fan-out was keyed as) and the
///   routing lands right, but the string then travels in the payload's `venue` field: the per-venue
///   health gate ([`ReconcileManager::should_reconcile`]) probes `"binance#ALT"`, misses, reads
///   `Healthy`, and that account is never suppressed while binance's feed is mid-gap. The same
///   decorated string then labels every ring note and log line, keys the held alerts' dedup
///   identity, and is handed to the journal-view provider.
///
/// So it is TWO fields, both carried, neither derived from the other — the same split
/// [`vike_execution::Engine`] already carries as `venue`/`route_key`, and the same one
/// `vike_model::accounts::account_keys::AccountRef`'s `sole_account_of` exists to make a caller name out loud.
///
/// # Byte-identity on a single-account box
///
/// Structural, not remembered: [`ReconcileLeg::sole_account_of`] is the only constructor a
/// one-account-per-venue assembly reaches and it sets `route_key: None`, which is the literal
/// value the pre-split producer hardcoded. [`ReconcileLeg::account`] additionally NORMALIZES a route
/// key equal to its own venue back to `None`, so a default account routed through the labelled
/// constructor is byte-identical too — that is the invariant `a_default_accounts_leg_carries_no_route_key`
/// pins, and it is what makes "every deployment running today is unchanged" a property of the type
/// rather than of the caller's care.
pub struct ReconcileLeg {
    /// The CANONICAL exchange (`binance`), typed where the leg is built (every leg is built off an armed account's
    /// typed venue, so no text enters here).
    ///
    /// ⚠ Never a route key, however many accounts this box mounts. This is the health-probe key,
    /// the label on every note and log line a pass emits, the dedup identity of a held alert, and
    /// the string the journal-view provider is asked about. [`Self::route_key`] is the other half.
    pub venue: vike_model::Venue,
    /// Which ENGINE this leg's divergences fold into — `None` meaning "[`Self::venue`]'s sole
    /// account in this process", the inert default every single-account box produces.
    ///
    /// Copied verbatim onto [`vike_execution::ReconcileReports::route_key`], which is read through its
    /// `route()` accessor and nowhere else. Typed (the account key; its word is what the journal writes).
    pub route_key: Option<vike_model::accounts::account_keys::AccountRef>,
    /// This account's own reconcile client — a fresh signer+transport dedicated to reconcile
    /// reads, never the exec side's transport. `vike_tradehub_core::make_engine_for_account` builds one
    /// per account, which is why the client side of a per-account pass needed no work.
    pub client: Box<dyn ReconcileClient>,
    /// **Raised once this leg's FIRST answered balance is on the core's lane** (decisions 0169 and 0246): an engine
    /// judges orders on `seed_cash` until then, and the control door holds its opening orders on this cell (which also
    /// carries the reason while it has not landed). Every leg the BOOT builds gets one from
    /// [`super::first_balance::await_first_balances`], and so does a hot start's; `None` for a leg nobody waits on (a
    /// constructor's default). See [`Self::awaited`] and `ReconcileManager::run_legs_at`'s raise.
    pub(crate) balance_synced: Option<Arc<ReconcileFirstBalance>>,
}

impl ReconcileLeg {
    /// This leg, raising `synced` once the venue's balance answer for it has been enqueued: `Ok(Some(_))` (the
    /// figure the engine adopts) or `Ok(None)` (a venue that reports none, so the seed is what it trades on
    /// by design). A balance READ THAT FAILED raises nothing, and neither does a pass that did not happen
    /// (NOT READY, a suppressed feed, a failed mass-status fetch): the engine is still on its seed then, and the cell
    /// keeps the reason in words ([`ReconcileFirstBalance::why`]).
    #[must_use]
    pub(crate) fn awaited(mut self, synced: Arc<ReconcileFirstBalance>) -> Self {
        self.balance_synced = Some(synced);
        self
    }

    /// `venue` is a CANONICAL venue id AND this process mounts exactly ONE account of it, so its
    /// venue id doubles as its routing key and the payload carries no route key at all.
    ///
    /// The twin of `vike_model::accounts::account_keys::AccountRef::sole_account_of`, and the same claim: true for
    /// every venue on every box with no `[accounts]` table, and the one that stops being true the moment
    /// a second account of one exchange is mounted.
    pub fn sole_account_of(venue: vike_model::Venue, client: Box<dyn ReconcileClient>) -> Self {
        ReconcileLeg { venue, route_key: None, client, balance_synced: None }
    }

    /// ONE named account of `venue` — `route_key` is that account's own (typed)
    /// `vike_execution::Engine::route_key`, and `venue` stays the canonical exchange id beside it.
    ///
    /// ⚠ The DEFAULT account of `venue` normalizes to `None` rather than being carried: its key's word is
    /// the bare venue id, and storing it would put a `Some` on the wire — and in the journal, where a
    /// command payload is a persisted schema — for every existing deployment. A `None` routes to
    /// `venue`'s sole account (`ReconcileReports::route`), the same engine, so the normalization changes no
    /// decision, only bytes.
    pub fn account(
        venue: vike_model::Venue,
        route_key: vike_model::accounts::account_keys::AccountRef,
        client: Box<dyn ReconcileClient>,
    ) -> Self {
        let route_key = (!route_key.is_default() || route_key.venue != venue).then_some(route_key);
        ReconcileLeg { venue, route_key, client, balance_synced: None }
    }

    /// This leg's routing key as the payload will carry it — `route_key` when it has one, else the
    /// venue. Used for the LOG lines that must name a leg unambiguously on a two-account box, and by the
    /// assembly that tells the core's trading status the boot's legs owe their first pass
    /// (`crate::core_status`); the payload itself carries the two fields separately and is routed through
    /// `ReconcileReports::route`.
    pub(crate) fn leg_key(&self) -> vike_model::accounts::account_keys::AccountRef {
        self.route_key
            .unwrap_or(vike_model::accounts::account_keys::AccountRef::sole_account_of(self.venue))
    }

    /// [`Self::leg_key`]'s WORD, for the log lines and the liveness rows that name a leg (a sole account's key word
    /// is its venue's).
    pub(crate) fn leg_word(&self) -> String {
        self.leg_key().word()
    }

    /// **Every account of a venue this process runs SEVERAL ENGINES of NAMES ITSELF** — the
    /// assembly step that makes `vike_execution::ReconcileReports::route_key == None` mean exactly one
    /// thing, so the fold thread can REFUSE the other one.
    ///
    /// ## Why an assembly step rather than a constructor rule
    ///
    /// A venue's DEFAULT account reaches the manager through [`Self::sole_account_of`] (the
    /// `assemble_runtime` list) while its labelled accounts reach it through [`Self::account`] (the
    /// per-account fan-out), and neither constructor can see the other's rows. So on a fifty-
    /// account binance box the default leg carried `route_key: None` — the literal string a
    /// single-account box produces — beside forty-nine legs that named themselves. It ROUTED
    /// correctly (`AccountRef::sole_account_of(Venue::Binance)` is an exact match on the default engine's
    /// own route key, not a guess), which is precisely why it could not be spotted by reading: the
    /// value was right and its MEANING was wrong. `None`'s documented meaning is "this venue's
    /// sole account in this process", and on that box it is not.
    ///
    /// That mattered the moment the spec's Class E refusal was built: the fold thread refuses a
    /// `None`-routed pass on a venue it runs several engines of, and without this step it would
    /// have refused the default account's own leg every interval. One stamp here, and the refusal
    /// can only ever fire for a payload NO producer in this process wrote — a replayed journal
    /// from a build that predates the account fan-out.
    ///
    /// ## ⚠ THE PREDICATE IS THE ENGINE SET, AND IT HAS TO BE
    ///
    /// `engine_venues` is the canonical `vike_execution::Engine::venue` of EVERY engine this
    /// process is about to run — the primary plus every extra, in `spawn_core_multi`'s own order.
    /// It is a PARAMETER rather than a count taken off `legs`, and that is the whole correction of
    /// 2026-09-14: this function used to count LEGS, while the refusal it exists to keep unreachable
    /// counts ENGINES (`CoreThread::reconcile_reports` asks `CoreThread::engines_of_venue`). Two
    /// guards, two different sets — and `crates/vike-tradehub-core/src/node/accounts.rs`'s `runnable_accounts_of` makes them diverge BY
    /// CONSTRUCTION: it pushes `AccountExtras::engines` unconditionally and `AccountExtras::recon`
    /// only when that account produced a `ReconcileClient`.
    ///
    /// So a venue with two ARMED accounts whose second one built no reconcile client — a cTrader or
    /// IBKR account whose synchronous connect failed at mount, an IG / OANDA / deribit account whose
    /// dedicated recon handshake returned `None` while its exec client spawned live — arrives here
    /// as TWO engines and ONE leg. ⚠ Per ACCOUNT, not per venue: each account's handle is built
    /// inside its own `vike_tradehub_core::make_engine_for_account` call, with its own credentials and its
    /// own handshake, so one succeeding while its sibling fails is a single transient error apart.
    /// Counting legs, nothing was stamped; counting engines, the fold thread then refused the
    /// surviving DEFAULT account's own pass, every interval, for as long as the process ran.
    /// Counting engines here instead makes the two guards read one set, and the refusal goes back
    /// to being reachable only by a replayed payload.
    ///
    /// The same shape is what `RARE_MULTI_ACCOUNT` (vike-core's `CoreThread::rare`) is computed from (`assemble_core`), for
    /// the same reason: a venue's engines are what a routing key can address, and a leg is only
    /// evidence that one of them is being read.
    ///
    /// ## What it does NOT touch
    ///
    /// A venue with ONE ENGINE, which is every venue on every box with no `[accounts]` table.
    /// Those keep `route_key: None` and their journal bytes are unchanged, which is the whole
    /// reason this is a scan over the assembled vector rather than a blanket stamp. A leg naming a
    /// venue this process runs NO engine of is untouched too — nothing can address it, and the
    /// fold thread's own no-engine note is what answers such a pass.
    pub fn name_accounts_of_shared_venues(legs: &mut [ReconcileLeg], engine_venues: &[&str]) {
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for venue in engine_venues {
            *seen.entry(*venue).or_insert(0) += 1;
        }
        let shared: BTreeSet<&str> =
            seen.into_iter().filter(|&(_, n)| n > 1).map(|(v, _)| v).collect();
        for leg in legs.iter_mut() {
            if leg.route_key.is_none() && shared.contains(leg.venue.word()) {
                leg.route_key = Some(
                    vike_model::accounts::account_keys::AccountRef::sole_account_of(leg.venue),
                );
            }
        }
    }
}

impl fmt::Debug for ReconcileLeg {
    /// Hand-written because `Box<dyn ReconcileClient>` is not `Debug`; prints the two routing facts,
    /// which are the whole of what a reader of a driver dump needs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReconLeg")
            .field("venue", &self.venue)
            .field("route_key", &self.route_key)
            .finish_non_exhaustive()
    }
}

/// A change to the legs of a RUNNING driver (decision 0169, slice S1), sent through
/// [`super::ReconcileDriver::leg_sender`] and applied by the driver thread between two passes.
///
/// Legs only ever grow, like the core's engines: a leg's index is what the NOT READY retry and the
/// liveness rows are keyed by.
#[derive(Debug)]
pub enum ReconcileLegChange {
    /// Every leg of `venue` that carries no route key now names itself ([`ReconcileLeg::name_accounts_of_shared_venues`]).
    /// Sent BEFORE the venue's second engine joins the core: a keyed leg routes exactly as an un-keyed one
    /// while the venue has one engine, and the core REFUSES an un-keyed pass the moment it has two.
    NameAccountsOf(String),
    /// Mount one more leg. `venue_is_shared`: the venue now has several engines, so the leg (and its
    /// venue's siblings) must name themselves.
    Add {
        /// The new account's leg.
        leg: ReconcileLeg,
        /// Whether the core now runs several engines of this leg's venue.
        venue_is_shared: bool,
    },
    /// The account with this route key was STOPPED (decision 0169, slice S2): every pass skips its leg
    /// from now on and the staleness escalation stops judging it. The leg stays where it is (an index is
    /// what the NOT READY retry names); a later start of the same account `Add`s a new leg. A held
    /// divergence of the stopped account is not dropped here (slice S4).
    Retire(vike_model::accounts::account_keys::AccountRef),
}

/// The reconcile manager: owns the per-venue [`ReconcileClient`]s + config + a WEAK ingest sender.
/// Lives on the driver thread; its only side effect is enqueuing [`Command::ReconcileReports`].
pub struct ReconcileManager {
    /// ONE ROW PER ACCOUNT, not per venue — see [`ReconcileLeg`]. Two accounts of one exchange are
    /// two rows carrying the SAME canonical `venue` and DIFFERENT route keys, and the pass below
    /// runs each of them against its own engine.
    pub(crate) clients: Vec<ReconcileLeg>,
    pub(crate) config: ReconcileConfig,
    pub(crate) ingest: WeakSender<Ingest>,
    /// Task 15: mirrors `config.health` (hoisted onto the struct so [`ReconcileManager::should_reconcile`]
    /// doesn't need to reach through `config` — same shape as `ingest`/`clients`).
    pub(crate) health: Option<ReconcileHealthProbe>,
    /// **The staleness escalation's whole state** (2026-09-11). Per venue, in `clients` order.
    pub(crate) liveness: Vec<ReconcileLegLiveness>,
}

impl ReconcileManager {
    /// Apply one [`ReconcileLegChange`]. Runs on the driver thread, between two passes, so no pass sees a half-applied
    /// change; the new leg's first pass is the next one (a caller that wants it sooner pokes the trigger),
    /// and the leg is the first one that pass visits ([`ReconcileLegLiveness::fresh`]).
    pub(crate) fn apply_leg_change(&mut self, change: ReconcileLegChange) {
        match change {
            ReconcileLegChange::NameAccountsOf(venue) => {
                ReconcileLeg::name_accounts_of_shared_venues(
                    &mut self.clients,
                    &[venue.as_str(), venue.as_str()],
                );
            }
            ReconcileLegChange::Add { leg, venue_is_shared } => {
                let venue = leg.venue.word();
                self.liveness.push(ReconcileLegLiveness::for_leg(&leg));
                self.clients.push(leg);
                if venue_is_shared {
                    ReconcileLeg::name_accounts_of_shared_venues(
                        &mut self.clients,
                        &[venue, venue],
                    );
                }
            }
            ReconcileLegChange::Retire(route_key) => {
                for (leg, row) in self.clients.iter().zip(self.liveness.iter_mut()) {
                    if leg.leg_key() == route_key {
                        row.retired = true;
                    }
                }
            }
        }
    }

    /// Task 15 gate, consulted before EACH VENUE's leg of a pass (startup, trigger-driven, AND Task
    /// 16's interval-driven — see [`ReconcileManager::run_startup_pass`]). `true` (reconcile this venue)
    /// when no probe is wired (`health: None` — back-compat, byte-identical to pre-Task-15 behavior)
    /// or the probe reports [`ReconcileHealth::Healthy`] for `venue`; `false` (suppress this venue's leg)
    /// when it reports [`ReconcileHealth::Degraded`] (that venue's feed mid-gap, or local network down).
    /// Suppression DEFERS this venue's leg only — it sets no pending flag and never blocks a DIFFERENT
    /// healthy venue in the same pass, so a Degraded venue simply isn't reconciled until the next
    /// poke lands while it reads Healthy.
    ///
    /// ⚠ An ASSOCIATED function over the probe rather than a `&self` method: the pass now mutates
    /// per-venue liveness state in the same loop, so a `&self` call would borrow the whole struct
    /// and conflict with it. Taking the one field it actually reads is the narrower borrow and
    /// says so at the signature.
    fn should_reconcile(health: &Option<ReconcileHealthProbe>, venue: &str) -> bool {
        match health {
            None => true,
            Some(probe) => probe(venue) == ReconcileHealth::Healthy,
        }
    }

    /// One reconcile pass: for each venue client, blocking-fetch the atomic mass-status bundle
    /// (orders + positions + fills via [`ReconcileClient::fetch_mass_status`], whose default composes
    /// the same three per-report fetches) and enqueue it for the fold thread to diff/resolve.
    /// Blocking REST runs HERE (never the fold). A fetch
    /// error skips that venue with a pass-boundary warning; a dropped core (weak upgrade / send
    /// fails) ends the pass. Called once at startup and again (Task 16) on every
    /// [`ReconcileConfig::interval`] tick — the SAME pass over ALL configured legs. A reconcile-trigger
    /// poke (Task 13) names the account that reconnected, and the driver runs THAT leg through
    /// [`Self::run_retry_pass`] ([`Self::legs_of`]); a poke naming no leg runs this pass. Idempotent by construction: a
    /// report the fold thread has already seen (fill trade_id already in `seen_trade_ids`, order
    /// already terminal, position already matching) diffs to zero divergences, so a redundant pass
    /// folds nothing new (see `tests/reconcile_continuous_audit.rs`). Task 15: gated PER VENUE by
    /// [`ReconcileManager::should_reconcile`] — a Degraded probe suppresses only THAT venue's leg (no
    /// fetch, no enqueue for it), so a healthy venue in the same pass still reconciles. Returns the legs
    /// (indices into `clients`) SKIPPED as NOT READY (a `fetch_mass_status` error that is `FailureOutcome::NotSent`), which the driver answers with a
    /// short retry of THOSE legs ([`ReconcileConfig::not_ready_retry`], [`ReconcileManager::run_retry_pass`]) instead of
    /// waiting for the next interval tick.
    pub(crate) fn run_startup_pass(&mut self, stop: &AtomicBool) -> Vec<usize> {
        self.run_pass_at(stop, vike_model::now_ms())
    }

    /// [`Self::run_startup_pass`] with the wall clock injected, so the staleness escalation is
    /// testable without sleeping through a ten-minute threshold.
    pub(crate) fn run_pass_at(&mut self, stop: &AtomicBool, now_ms: i64) -> Vec<usize> {
        self.run_legs_at(stop, now_ms, None)
    }

    /// **The NOT READY retry: the legs that were NOT READY, and only those** (W13c). A stuck leg (link down,
    /// prefetch owed) used to make EVERY leg of the box refetch orders, fills, positions and balance every
    /// retry period for up to a minute at boot; on ctrader (a full handshake per pass) and fxcm (30 s calls)
    /// that is a rate-limit exposure at the worst moment. `legs` are indices into `clients`, as the previous
    /// pass returned them; the answer is the ones still NOT READY.
    pub(crate) fn run_retry_pass(&mut self, stop: &AtomicBool, legs: &[usize]) -> Vec<usize> {
        self.run_legs_at(stop, vike_model::now_ms(), Some(legs))
    }

    /// The legs (indices into `clients`) of the accounts a reconcile poke named, each by its route key
    /// ([`ReconcileLeg::leg_key`]: the route key a lease carries, the bare venue for a default account).
    pub(crate) fn legs_of(
        &self,
        route_keys: &[vike_model::accounts::account_keys::AccountRef],
    ) -> Vec<usize> {
        (0..self.clients.len())
            .filter(|&index| route_keys.contains(&self.clients[index].leg_key()))
            .collect()
    }

    /// The pass itself; `only` restricts it to those legs (`None`: all of them).
    fn run_legs_at(
        &mut self,
        stop: &AtomicBool,
        now_ms: i64,
        only: Option<&[usize]>,
    ) -> Vec<usize> {
        // Wall clock: reconcile `since` bounds are venue REST timestamps, so a wall clock is correct
        // here (unlike the core's injectable fold clock).
        let since = (now_ms - self.config.lookback_ms).max(0);
        // Split the borrow by FIELD: the loop reads `clients`/`config`/`ingest`/`health` while
        // mutating `liveness`, and a `&self` method call would borrow the whole struct.
        let ReconcileManager { clients, config, ingest, health, liveness } = self;
        // A leg skipped as NOT READY: the driver asks again soon ([`ReconcileConfig::not_ready_retry`]).
        let mut not_ready: Vec<usize> = Vec::new();
        // A leg no pass has visited goes FIRST (decision 0169): an account started in the running node
        // judges orders on `seed_cash` until its first visit, and its leg is the LAST of `clients`, so
        // in index order it waited behind every other account's fetches. A STABLE sort: at the boot every
        // leg is new and the order is the given one, and after the visit it is the given one again.
        let mut visit: Vec<usize> = (0..clients.len()).collect();
        visit.sort_by_key(|&index| !liveness[index].fresh);
        for index in visit {
            let leg = &clients[index];
            if only.is_some_and(|legs| !legs.contains(&index)) {
                continue; // a retry pass: this leg was ready last time.
            }
            if liveness[index].retired {
                continue; // its account was stopped (decision 0169): nothing to check.
            }
            liveness[index].fresh = false;
            // Destructured rather than reached through `leg.` so every line below reads exactly as
            // it did when this loop walked a `(venue, client)` tuple — and so the ONE new fact,
            // `route_key`, has to be spelled at the payload rather than defaulted there.
            let ReconcileLeg { venue, route_key, client, balance_synced } = leg;
            if stop.load(Ordering::Relaxed) || ingest.upgrade().is_none() {
                return Vec::new();
            }
            // Per-venue health gate: skip only THIS venue's leg when its feed is Degraded; other
            // venues in the same pass are unaffected.
            if !Self::should_reconcile(health, venue.word()) {
                if let Some(first) = balance_synced {
                    first.fail(&format!("reconcile leg suppressed: {SUPPRESSED_REASON}"));
                }
                // ⚠ EDGE-TRIGGERED, and that is the incident's second lesson. This line used to
                // fire on EVERY pass: on the CI box it produced 2,516 identical copies over 42 hours,
                // which buried the fact rather than reporting it. Entering suppression speaks once;
                // leaving it speaks once (below); the staleness escalation is what says the
                // condition PERSISTS. Same rule `vike_core`'s `runtime::cold::recon_held::warn_newly_held`
                // already learned here for a different repetition.
                //
                // ⚠ The edge is on the REASON, not on a bool — see `ReconcileLegLiveness::degraded`. A
                // bool shared with the fetch arm below swallowed the 401 of a venue that recovered
                // its feed and lost its REST in the same window.
                if liveness[index].degraded.as_deref() != Some(SUPPRESSED_REASON) {
                    liveness[index].degraded = Some(SUPPRESSED_REASON.to_string());
                    tracing::warn!(
                        target: "vike_core::reconcile",
                        venue = %venue,
                        // WHICH LEG. At fifty accounts of one exchange the venue alone names
                        // fifty of them; equal to `venue` on a venue with one account.
                        account = %leg.leg_word(),
                        "reconcile leg suppressed: {SUPPRESSED_REASON}"
                    );
                }
                continue;
            }
            // Atomic mass-status snapshot (the `ReconcileMassStatus` bundle): one bundled
            // fetch of orders + positions + fills. The default `fetch_mass_status` composes the same
            // three per-report fetches in the same order (orders → fills → positions), so this is
            // byte-identical to the pre-seam per-report fetch for every current venue; a venue with a
            // real single-call snapshot endpoint may override it for cross-report consistency. A
            // fetch error still skips only THIS venue's leg with a pass-boundary warning, exactly as
            // the per-report fetches did.
            //
            // **The admitted symbols this client had been told, read around the fetch.** The core's
            // restore step reads an order a successful report lacks as gone, and a client that was not
            // told a symbol did not fetch it (decision 0174): the pass carries the list so the
            // restore judges only what was read. Before AND after, so a symbol told or forgotten
            // mid-fetch is not claimed (`admitted_throughout`).
            let admitted_before = client.admitted_symbols();
            let ReconcileMassStatus { orders, positions, fills } =
                match client.fetch_mass_status(since) {
                    Ok(v) => v,
                    Err(e) => {
                        // **NOT READY is a skipped pass, not a failed fetch** (wave 2, W13; R12): the gatewayhub
                        // (or the link to it) said the pass was not ATTEMPTED - no adapter yet, the link is down,
                        // the boot wire-id prefetch is owed, the venue's feed is mid-gap. It is the health gate's
                        // twin and is treated as one: said once at INFO (it is expected at every start and
                        // reconnect, and a WARN per cause would bury the real fetch errors), the leg is marked
                        // degraded with the reason so the staleness escalation still names an unchecked venue
                        // after its threshold, and nothing is enqueued - so `plan_restore` is never handed a
                        // pass that did not happen. Decided on the error's outcome (`NotSent`), never its words.
                        if e.outcome == vike_utility::errors::FailureOutcome::NotSent {
                            let reason = format!("reconcile leg not ready: {e}");
                            if let Some(first) = balance_synced {
                                first.fail_retrying(&reason);
                            }
                            if liveness[index].degraded.as_deref() != Some(reason.as_str()) {
                                tracing::info!(
                                    target: "vike_core::reconcile",
                                    venue = %venue,
                                    account = %leg.leg_word(),
                                    "{reason}"
                                );
                                liveness[index].degraded = Some(reason);
                            }
                            not_ready.push(index);
                            continue;
                        }
                        // ⚠ Edge-triggered for the SAME reason as the suppression line above, and this
                        // is the arm that makes an elapsed-time escalation strictly wider than a
                        // suppression counter: a venue whose fetch fails every pass is exactly as
                        // silently dead as a suppressed one, and carried no counter at all before now.
                        //
                        // ⚠ On the REASON TEXT, which here VARIES with the error. That is deliberate:
                        // `{e}` is the only per-occurrence diagnostic this arm carries, so a cause that
                        // changes (401 → timeout → 500) must be reportable, and a suppression that
                        // preceded it must not swallow the first one. `ReconcileLegLiveness::degraded` argues
                        // the bound.
                        let reason = format!("mass-status report fetch failed: {e}");
                        if let Some(first) = balance_synced {
                            first.fail(&reason);
                        }
                        if liveness[index].degraded.as_deref() != Some(reason.as_str()) {
                            tracing::warn!(
                                target: "vike_core::reconcile",
                                venue = %venue,
                                account = %leg.leg_word(),
                                "{reason}"
                            );
                            liveness[index].degraded = Some(reason);
                        }
                        continue;
                    }
                };
            let admitted_symbols = admitted_throughout(admitted_before, client.admitted_symbols());
            // Task 3: the venue's authoritative cash. A failure is swallowed here rather than
            // skipping the whole pass — a venue that doesn't report balance still gets its
            // order/fill/position divergences diffed and folded, it just leaves `Account` balance
            // untouched.
            //
            // ⚠ **It used to be swallowed SILENTLY, and this was the one fetch in the pass with no
            // log at all.** `Err` was collapsed into `None` by `unwrap_or(None)`, which is also
            // what a venue that doesn't surface a balance returns, so the two were
            // indistinguishable downstream and neither reached an operator. The incident's
            // headline loss was a wallet figure frozen across 2,209 summaries, so a balance fetch
            // that fails silently is precisely the shape that must not stay silent. Same
            // reason-keyed edge as the two arms above, so a permanently-401ing balance endpoint
            // says so once rather than once a minute.
            //
            // The RESIDUAL is carried to the end of the leg rather than written here: this half
            // failing does not stop the pass (orders/fills/positions still fold), so the
            // recovery bookkeeping below owns the transition and this arm only reports.
            //
            // The read's moment, on the wall clock the core folds by, never before the pass's: a fill that reaches the
            // core after it may not be in the figure (`ReconcileReports::balance_read_ms`).
            let balance_read_ms = vike_model::now_ms().max(now_ms);
            let (balance, balance_reason) = match client.fetch_balance() {
                Ok(b) => {
                    // `Ok(Some(_))` ARMS and advances the balance clock; `Ok(None)` is "this venue
                    // does not report one" and must never arm it (see `last_balance_ms`).
                    if b.is_some() && config.reconcile_balance {
                        liveness[index].last_balance_ms = Some(now_ms);
                    }
                    (b, None)
                }
                Err(e) => {
                    let reason = format!("balance fetch failed: {e}");
                    if liveness[index].degraded.as_deref() != Some(reason.as_str()) {
                        tracing::warn!(
                            target: "vike_core::reconcile",
                            venue = %venue,
                            account = %leg.leg_word(),
                            "{reason}"
                        );
                    }
                    (None, Some(reason))
                }
            };
            // Upgrade at the last moment: a core that exited mid-fetch ends the pass with nothing folded. A client
            // that moved a read cursor for it would lose those rows, so OANDA's fill floor waits for the next pass's
            // orders read on the same lease (`crates/bridges/oanda/src/reconcile/mod.rs`'s `FillRead`), and the next
            // process's lease reads them again.
            let Some(tx) = ingest.upgrade() else { return Vec::new() };
            let reports = ReconcileReports {
                venue: *venue,
                since,
                orders,
                fills,
                positions,
                policy: config.policy.clone(),
                balance,
                generate_missing_orders: config.generate_missing_orders,
                reconcile_balance: config.reconcile_balance,
                balance_tol: config.balance_tol,
                // **THE PRODUCER.** Both facts, stamped from the same `ReconcileLeg` — and this is the
                // one edit the type's whole existence was waiting for.
                //
                // ⚠ `venue` is CANONICAL and stays canonical on a two-account box: it is the key
                // `should_reconcile` probed above, the label on the ring note and log lines the
                // fold thread writes, the dedup identity of every held alert, and the string
                // `journal_view_provider` is asked about. `route_key` is the OTHER question — which
                // of this process's engines the divergences fold into — and `CoreThread::
                // reconcile_reports` reads it through `ReconcileReports::route` and never off
                // `venue`. Collapsing the two back into one string is the defect this replaced;
                // `ReconcileLeg`'s doc enumerates both directions it fails in.
                //
                // `None` for every single-account box, which is every deployment running today:
                // `ReconcileLeg::sole_account_of` sets it and `ReconcileLeg::account` normalizes a default
                // account's self-named key back to it, so the payload is byte-identical there.
                //
                // ⚠ The JOURNAL half of that claim used to be argued from a
                // `skip_serializing_if` the field did not carry — a `None` was therefore
                // SERIALIZED, as `"route_key":null`, and the bytes were not identical at all. The
                // attribute is on the field now (`vike_execution::ReconcileReports::route_key`), so the
                // sentence and the code finally agree; the conclusion was right for a weaker
                // reason (serde's `default` means a pre-field journal still REPLAYS identically,
                // whatever this pass writes).
                //
                // ⚠ And on a box that runs several ENGINES of this venue, none of its legs reaches
                // here with `None`: `ReconcileLeg::name_accounts_of_shared_venues` stamps the default
                // account's leg too, precisely so the fold thread can refuse a `None` it cannot
                // attribute instead of folding it against a guess. ⚠ Several ENGINES, not several
                // legs — a venue can mount two engines and produce ONE leg, and counting legs there
                // left this payload unstamped for the fold thread to refuse (see that function).
                route_key: *route_key,
                admitted_symbols,
                // The kind twin of the symbol claim just above: whether this client's open-order read
                // lists trigger orders. A constant of the client, so it needs no before/after bracket;
                // `false` (the default) makes the restore step HOLD an absent stop instead of
                // declaring it gone.
                lists_trigger_orders: client.lists_trigger_orders(),
                // The PASS's clock, read before any leg's fetch: never later than this fetch began. The core's
                // trading status ends a reconnect's wait only with a pass that began after the recovery (0305).
                fetch_started_ms: Some(now_ms),
                // The balance read FAILED (not "the venue reports none"): the core's first-balance wait stands, as
                // the door's does (`ReconcileFirstBalance::fail` below never lands it).
                balance_failed: balance_reason.is_some(),
                balance_read_ms: Some(balance_read_ms),
            };
            // Plain std thread (no tokio runtime) → blocking_send is legal and lossless.
            if tx
                .blocking_send(Ingest::Command(Command::ReconcileReports(Box::new(reports))))
                .is_err()
            {
                return Vec::new(); // core exited
            }
            // The balance of an account started in the running node (decision 0169) is ANSWERED once its
            // pass is on the core's lane with a balance read that did not fail: raise the flag the control
            // door holds the account's opening orders on. AFTER the send, so an order the door lets through
            // on seeing it queues behind this pass (one FIFO) and is judged on what the pass folded.
            if let Some(first) = balance_synced {
                match &balance_reason {
                    None => first.land(),
                    Some(why) => first.fail(why),
                }
            }
            // This venue's leg RAN. Clear the degraded edge (announcing the recovery, since a
            // divergence going away is a fact too) and stamp the liveness clock the escalation
            // reads.
            //
            // ⚠ A pass whose BALANCE half failed is not a full recovery: the reports folded, so
            // `last_pass_ms` advances and no `resumed` is claimed, and `balance_reason` becomes the
            // carried state so the next pass's balance arm dedups against it rather than warning
            // again. `last_balance_ms` deliberately does NOT advance — that is what makes the
            // escalation see a wallet that stopped being re-read behind a healthy order leg.
            let prior = liveness[index].degraded.take();
            if prior.is_some() && balance_reason.is_none() {
                tracing::info!(
                    target: "vike_core::reconcile",
                    venue = %venue,
                    // WHICH LEG resumed — the recovery half of the three WARNs above, and equally
                    // unreadable at fifty accounts without it.
                    account = %leg.leg_word(),
                    stale_ms = liveness[index].last_pass_ms.map(|t| now_ms - t).unwrap_or(0),
                    prior = %prior.as_deref().unwrap_or(""),
                    "reconcile leg resumed"
                );
            }
            liveness[index].degraded = balance_reason;
            liveness[index].last_pass_ms = Some(now_ms);
            // ⚠ The escalation reminder is re-armed by [`Self::escalate_stale_venues`] when NOTHING
            // is late, not here. Clearing it on any successful pass would make a venue whose
            // BALANCE is stale behind a healthy order leg re-fire its ERROR every single pass —
            // the 2,516-line flood one severity up, which is the failure this whole escalation
            // exists to replace.
        }
        self.escalate_stale_venues(now_ms);
        not_ready
    }

    /// **THE ESCALATION.** A venue whose reconcile leg has not run for longer than
    /// [`staleness_threshold`] gets an `tracing::error!`, once, then a decaying reminder every
    /// [`ESCALATION_REMINDER`].
    ///
    /// ⚠ **TWO CLOCKS, not one, and the second is the one that sees the incident's headline loss.**
    /// The leg clock ([`ReconcileLegLiveness::last_pass_ms`]) answers "did this venue reconcile at all";
    /// the balance clock ([`ReconcileLegLiveness::last_balance_ms`]) answers "was its authoritative cash
    /// re-read". They come apart because `fetch_balance`'s failure does not stop a pass: the
    /// orders/fills/positions still fold and the leg clock still advances. the CI box's loss was
    /// reported as a wallet figure frozen across 2,209 summaries, so a one-clock escalation would
    /// have been silent about exactly that shape (it caught the actual 2026-09-10 incident only
    /// because the WHOLE leg was suppressed). Each ERROR names which claim went stale and carries
    /// the last reported `cause` — the reason string [`ReconcileLegLiveness::degraded`] holds — so the
    /// escalation is not a bare age with no diagnosis.
    ///
    /// ⚠ **Why an ERROR line and not `CoreSnapshot.fault`, which is the obvious-looking carrier.**
    /// That field's doc reads "set once a handler panicked — the core is HALTED in safe-state", and
    /// both of its setters prove it: `vike_core`'s `runtime::cold::watchdog_orders::enter_safe_state` sets `fault`,
    /// sets `TradingState::Halted`, halts every extra engine and cancels every working order with
    /// `OrderCancelIntent::RiskOff`; `vike_core`'s `runtime::cold::publish::publish_guarded` does the same on a
    /// publish panic. Writing a stale-reconcile escalation there would either HALT THE DAEMON AND
    /// PULL ITS BOOK over a health-gate false positive — the exact inverse of
    /// `vike_tradehub::reconcile_config`'s fail-soft asymmetry, and this incident's false positive is
    /// precisely what would have triggered it — or, set without `enter_safe_state`, publish
    /// `fault: "…"` beside `trading_state: "Active"` and break the invariant every reader of that
    /// field relies on.
    ///
    /// ⚠ **What is DEFERRED, and it is the consumer half.** This escalation is a JOURNAL line —
    /// visible to `journalctl -p err` and to any unit-level notifier, which is more than the 2,516
    /// WARNs offered and is deliberately the cheapest thing that is not nothing. What it is NOT is
    /// a channel-delivered alert, and TWO pieces of that are blocked rather than merely unbuilt:
    ///
    /// 1. `vike_execution::ReconcileBlock` should gain `last_pass_by_venue: Vec<(String, i64)>`,
    ///    written where `reconcile_last_pass_timestamp` is written today. That scalar is a single GLOBAL
    ///    written by whichever venue folded last, so on a multi-venue mount one healthy venue keeps
    ///    it fresh while another goes dark forever — a pre-existing defect this field would also
    ///    fix. The one EXHAUSTIVE construction of `ReconcileBlock` is
    ///    `crates/vike-core/src/runtime/cold/publish.rs`'s `reconcile_block`, so a new field lands there;
    ///    `crates/vike-tradehub-client/src/observe_decode.rs`'s `wire_to_core` builds the block
    ///    with `ReconcileBlock::default()`, and the alerting tests use their own `SnapshotFacts`.
    /// 2. `crates/vike-tradehub/src/summary.rs`'s `summary_line` should then gain
    ///    `recon_stale_venues` and `recon_oldest_pass_age_ms`, computed from that map and placed
    ///    BESIDE `fault`, never inside it. It has nothing to read until (1) lands.
    ///
    /// And the alerting RULE itself is a third: `crates/vike-alerting/src/rule.rs` has exactly one
    /// recon rule and it keys on `snap.recon.alerts` PRESENCE, so pass-staleness is a new rule
    /// shape in that same crate. **Sequencing: (1) must land before the rule, or the rule has
    /// nothing to read.**
    ///
    /// ⚠ **Not covered, stated so it is not claimed.** Nothing here escalates a venue that was
    /// never in `clients` at all — an unarmed venue has no leg to be stale. That is the mount's
    /// `ARMING:` line's job (`vike_tradehub_core`'s `report_table_decision` and `report_not_running`: an
    /// account that does not run says why, decision 0156), not this counter's. And this
    /// runs at the END of an attempted PASS, so a deployment with `VIKE_RECONCILE_INTERVAL_MS=0`
    /// (the interval arm disabled entirely) evaluates staleness only when a trigger poke lands.
    /// That is the honest scope rather than a gap: with no cadence there is no expected pass for a
    /// venue to be late for, and adding a second timer to judge a driver that was asked not to run
    /// would be a different feature.
    fn escalate_stale_venues(&mut self, now_ms: i64) {
        let threshold = staleness_threshold(self.config.interval).as_millis() as i64;
        let balance_claimed = self.config.reconcile_balance;
        for row in &mut self.liveness {
            if row.retired {
                continue; // a stopped account is not "unchecked"
            }
            // The FIRST pass establishes this venue's baseline and never escalates on it: before
            // it there is no expected pass for the venue to be late for, and a `0` sentinel would
            // make every venue read 55 years stale on the driver's first tick.
            let Some(last) = row.last_pass_ms else {
                row.last_pass_ms = Some(now_ms);
                continue;
            };
            let pass_age = now_ms - last;
            // ⚠ **TWO CLOCKS, because the leg clock cannot see the incident's headline loss.** The
            // BALANCE clock is judged only when this deployment reconciles balances at all AND this
            // venue has proven it reports one (`ReconcileLegLiveness::last_balance_ms` argues both gates);
            // otherwise `None` and no balance claim is made. Without it a venue whose orders, fills
            // and positions reconcile perfectly while its balance endpoint 401s keeps a permanently
            // fresh `last_pass_ms` and escalates nothing — which is exactly the state the CI box
            // reported as "the wallet figure frozen at an identical value across all 2,209
            // summaries".
            let balance_age =
                if balance_claimed { row.last_balance_ms.map(|t| now_ms - t) } else { None };
            let stale_pass = pass_age >= threshold;
            let stale_balance = balance_age.is_some_and(|a| a >= threshold);
            if !stale_pass && !stale_balance {
                // Nothing is late. Re-arm the reminder HERE rather than on any successful pass, so
                // a venue that is half-healthy (leg running, balance stale) keeps its hourly decay
                // instead of re-escalating every minute.
                row.last_escalation_ms = 0;
                continue;
            }
            let due = row.last_escalation_ms == 0
                || now_ms - row.last_escalation_ms >= ESCALATION_REMINDER.as_millis() as i64;
            if !due {
                continue;
            }
            row.last_escalation_ms = now_ms;
            if stale_pass {
                tracing::error!(
                    target: "vike_core::reconcile",
                    venue = %row.venue,
                    account = %row.leg_key,
                    stale_ms = pass_age,
                    threshold_ms = threshold,
                    cause = %row.degraded.as_deref().unwrap_or("unknown"),
                    "reconcile leg has not run for longer than its staleness threshold — this \
                     venue's orders, fills, positions and authoritative balance are UNCHECKED \
                     against the exchange"
                );
            } else {
                tracing::error!(
                    target: "vike_core::reconcile",
                    venue = %row.venue,
                    account = %row.leg_key,
                    stale_ms = balance_age.unwrap_or(0),
                    threshold_ms = threshold,
                    cause = %row.degraded.as_deref().unwrap_or("unknown"),
                    "reconcile legs are RUNNING but this venue's authoritative BALANCE has not \
                     been re-read for longer than the staleness threshold — the equity the \
                     pre-trade margin lane judges against is the last figure the venue gave"
                );
            }
        }
    }

    /// Task 16 [`ReconcileConfig::audit_interval`] tick — DELEGATED, not a reimplemented sweep. This
    /// does NOT run a reconcile pass and does NOT itself decide anything is stuck: it enqueues
    /// [`Ingest::Watchdog`], the same message `runtime::spawn_core`'s own `th-core-watchdog`
    /// thread already injects on a cadence whenever `CoreConfig::submit_ack_timeout` is
    /// configured. `Ingest::Watchdog` is a pure WAKER on the fold thread (`Ingest::Watchdog =>
    /// {}` in the dispatch match) — its only effect is making the core reach its drain-loop
    /// boundary sooner, where [`vike_core::TimerWheel`] runs the existing
    /// `sweep_stuck_orders` if-and-when it is actually due. So: with `submit_ack_timeout` unset
    /// (the default), this poke is inert — this manager has no visibility into `CoreConfig` (and
    /// must not; down-only layering) and does not need any to stay correct. Best-effort: a failed
    /// upgrade/send is silently dropped, same as any other poke on the weak ingest sender.
    pub(crate) fn run_audit_tick(&self) {
        if let Some(tx) = self.ingest.upgrade() {
            // Best-effort poke (see above): `CoreGone` = shutting down; nothing to wake.
            let _ = tx.blocking_send(Ingest::Watchdog);
        }
    }
}
