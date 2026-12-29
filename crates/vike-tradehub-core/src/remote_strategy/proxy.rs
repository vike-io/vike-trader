//! The core's side of a sandboxed mount: [`RemoteStrategy`] (the `Strategy<LiveBroker>` the core calls),
//! the queue it shares with the supervisor thread, and the handle the host keeps.
//!
//! Everything a hook does here runs ON THE FOLD THREAD and is bounded: a copy of the broker's read side
//! ([`FoldView::capture`]) and of its order-id counter's last id ([`Shared::note_core_ids`]), one lock, a queue
//! push (with a scan for the stream it conflates, or for the status tell an order's consequence goes behind), and
//! a wake-up only when the supervisor is parked idle. No encoding, no I/O, no wait.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use vike_core::{BarHistory, LiveBroker};
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::{
    FeedStatus, Fill, FlowToxicity, OrderEvent, OrderStrategyId, Strategy, StrategyParams,
    StrategyState, TickMark,
};

use super::protocol::{BrokerCall, FromChild, Hook, Opened, PipeStatus, ViewRow};
use super::supervisor::{self, Launcher, QUEUE_CAP};

/// The `tracing` target every line of a sandboxed mount logs under.
pub(super) const TARGET: &str = "vike_tradehub_core::remote_strategy";

/// What a sandboxed mount runs: the strategy file, its params, and the mount it is.
#[derive(Debug, Clone)]
pub struct RemoteSpec {
    /// The strategy file, as the strategies folder names it.
    pub file: String,
    /// The file's sha256 (recorded: logged at open).
    pub sha256: String,
    /// The mount's params as TOML text.
    pub params: String,
    /// The mount FACTS the file is handed (interface 9): its own series (`symbol`, `venue`, `interval`, from
    /// which with `controller_id` the core's one rule, `vike_model::mount_id_with`, derives
    /// the id the core names the mount by), and what the host knows of the grid and the commission rates.
    pub facts: vike_model::params::MountFacts,
    pub controller_id: Option<String>,
    /// This process's build, the pipe's first frame, which the child must match (`child_pipe::check_build`):
    /// the binary's `vike_buildinfo::summary`, handed in because a library links no `vike-buildinfo`.
    pub build: String,
    /// The longest a reply that came before the host attached the core's lane may have waited when the lane comes
    /// and still be applied: the core's own bound on how late it lets a decision run, the box's live moment timeout
    /// (`config.bar_moment_timeout_ms`, decision 0307: a live moment waits for its bars at most that long). An older
    /// one is answered rejected and the strategy re-decides on fresh events (decision 0273: never re-sent from a stale
    /// view).
    pub held_reply_max_age: std::time::Duration,
}

impl RemoteSpec {
    /// The id the core names this mount by.
    #[must_use]
    pub fn mount_id(&self) -> String {
        let interval = self.facts.interval.map(vike_marketdata::interval::BarInterval::word);
        vike_model::mount_id_with(
            self.controller_id.as_deref(),
            self.facts.venue.map_or("", vike_model::Venue::word),
            self.facts.symbol.map_or("", |symbol| symbol.as_str()),
            interval.as_ref().map_or("", |interval| interval.as_str()),
        )
    }
}

/// What the operator is told about a sandboxed mount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteStatus {
    Running,
    /// The child died and a fresh one is being started: `crashes` in the window, and why the last died.
    Restarting {
        crashes: usize,
        reason: SandboxDeath,
    },
    /// No more restarts until an operator restarts the mount.
    Stopped {
        reason: String,
    },
}

impl std::fmt::Display for RemoteStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoteStatus::Running => f.write_str("RUNNING"),
            RemoteStatus::Restarting { crashes, reason } => {
                write!(f, "RESTARTING ({crashes}/{}): {reason}", supervisor::CRASH_LIMIT)
            }
            RemoteStatus::Stopped { reason } => write!(f, "STOPPED: {reason}"),
        }
    }
}

/// **Why a sandboxed child last died**: the words the operator reads (its `Display`), and their typed twin when the
/// catalog names that death ([`NoteTradehubCoreSandbox`], whose code renders back to exactly these words); every other
/// death (an open that failed, a broken pipe, a garbage reply) is its words alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxDeath {
    /// What the operator reads: `<why> (<exit>[, last words: <line>])`, or a failed open's words.
    pub words: String,
    /// The note's code, kept by value, when the catalog names this death and the code renders back to `words`.
    pub says: Option<vike_errors::KeptError>,
}

impl From<String> for SandboxDeath {
    /// A death the catalog does not name: its words, no twin.
    fn from(words: String) -> Self {
        SandboxDeath { words, says: None }
    }
}

impl std::fmt::Display for SandboxDeath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words)
    }
}

vike_errors::error_enum! {
    /// **How a sandboxed strategy's process died**, as the supervisor words it
    /// (`crates/vike-tradehub-core/src/remote_strategy/supervisor.rs`'s `died`): it ended by itself (an exit code or a
    /// signal), or it hung on a hook and was killed. A NOTE, not a refusal: the mount's sandbox row carries it as the
    /// typed twin of its reason (`vike_tradehub_client::wire::MountSandboxWire::says`). `last` is the last line the
    /// child printed (its stderr's tail: the strategy's own words, carried as text); a death with no tail is an id of
    /// its own. Each template is the words the supervisor wrote before, byte for byte
    /// (`crates/vike-tradehub-core/src/remote_strategy_tests.rs`'s `every_sandbox_death_renders_back_to_its_words`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteTradehubCoreSandbox with ids NoteTradehubCoreSandboxId {
        /// The child ended by itself with exit `code` and printed nothing.
        Exited { code: i32 } => "tradehub_core.sandbox.exited": "the strategy process ended (exit code {code})",
        /// [`Self::Exited`], its last printed line `last`.
        ExitedSaid { code: i32, last: String } => "tradehub_core.sandbox.exited_said":
            "the strategy process ended (exit code {code}, last words: {last})",
        /// The child was ended by `signal` (an OOM kill, the jail's seccomp, an outside kill) and printed nothing.
        Killed { signal: i32 } => "tradehub_core.sandbox.killed":
            "the strategy process ended (killed by signal {signal})",
        /// [`Self::Killed`], its last printed line `last`.
        KilledSaid { signal: i32, last: String } => "tradehub_core.sandbox.killed_said":
            "the strategy process ended (killed by signal {signal}, last words: {last})",
        /// The child gave no reply to `hook` within `ms` (`HOOK_DEADLINE`) and the supervisor killed it with `signal`.
        Hung { hook: &'static str, ms: u64, signal: i32 } => "tradehub_core.sandbox.hung":
            "hang: no reply to {hook} within {ms} ms (killed by signal {signal})",
        /// [`Self::Hung`], its last printed line `last`.
        HungSaid { hook: &'static str, ms: u64, signal: i32, last: String } => "tradehub_core.sandbox.hung_said":
            "hang: no reply to {hook} within {ms} ms (killed by signal {signal}, last words: {last})",
        /// A death none of the above names (an open that failed, a broken pipe, a garbage reply), in the supervisor's
        /// words: what the observe wire carries for it, which has no words beside a twin since protocol 6.
        Said { words: String } => "tradehub_core.sandbox.said": "{words}",
    }
}

vike_errors::error_enum! {
    /// **Why the supervisor answered a sandboxed strategy's own order `Rejected`** when the order never reached the core
    /// (`crates/vike-tradehub-core/src/remote_strategy/supervisor.rs`'s `not_sent_answers`, decision 0273). The plain
    /// case is `vike_model::RefusalOrder::NotSent`; this table holds the ones that need their own id.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RefusalTradehubCoreSandbox with ids RefusalTradehubCoreSandboxId {
        /// The core gave the order's id to one of its own while the event the strategy placed it on was in flight.
        /// A DEFENSIVE GUARD that no path reaches: every sandboxed mount carries its gate by type
        /// (`vike_core::StrategyMounted`: a root holds the proxy only sealed, and its one way into a mount,
        /// [`crate::StrategyHosted::into_build`], builds the gated handle; in this crate only tests build one any
        /// other way), a core turn records
        /// each id before it uses it (`vike_core::MintGate::record`), and every event shuts the gate, so no turn
        /// mints while a reply is minted. A slot's restore may raise or mint the counter while its own `load_state`
        /// is in flight, but that reply is never applied and its orders are answered above the raised counter
        /// (`PlacedOnLoadState`), so no id is shared there. Kept so an id is never sent twice should one ever be
        /// taken. Heard under that id, beside the core's events under it: a rebalance's
        /// child carries its rebalance's id (`vike_model::OrderEvent::rebalance_strategy_id`), while a rebalance
        /// restored from a format-37 record, which takes the mount's next id at its end, carries none. The strategy's
        /// order never existed.
        IdTaken => outcome NotSent, "tradehub_core.sandbox.order_id_taken":
            "the order was not sent: the core gave its id to an order of its own meanwhile",
        /// The order was placed in a reply to a `load_state`: a restore only restores state (decision 0273), so the
        /// reply is applied not at all and each order it placed is answered with this, never sent.
        PlacedOnLoadState => outcome NotSent, "tradehub_core.sandbox.placed_on_load_state":
            "the order was not sent: it was placed while the strategy restored its state",
    }
}

/// The read side of one hook call, as the fold copied it: the rows the core's `LiveBroker` answered,
/// and the histories as `Arc` handles. What the child is SENT of them is decided at send time against
/// what it already holds, so a conflated event cannot lose a bar.
#[derive(Clone)]
pub(super) struct FoldView {
    pub(super) rows: Vec<ViewRow>,
    pub(super) declared: bool,
    pub(super) equity: f64,
    pub(super) index: usize,
    /// The hook's time (`LiveBrokerState::now`, a bar step's OPEN): the clock the reply's orders are judged by
    /// (`vike_execution::MountReply::now`).
    pub(super) now: i64,
    /// What the hook's `OrderBroker::now` answered (a bar step's CLOSE, `LiveBroker::now`): what the child's
    /// `now()` answers.
    pub(super) strategy_now: i64,
    /// `LiveBrokerState::bar_views` by refcount (a declared mount's), or the hook's own history unnamed (an
    /// undeclared one's): what [`Self::series`] answers an id from, as `LiveBroker::bars` answers it.
    pub(super) bars: Vec<(vike_marketdata::Symbol, BarHistory)>,
    /// The mount's universe by refcount (`LiveBrokerState::universe`): its keys number the rows' names on the pipe
    /// and name the series a leg's id reads. `None` without one (a test's broker).
    pub(super) universe: Option<Arc<vike_core::MountUniverse>>,
    pub(super) inputs: Option<vike_core::InputsAt>,
    pub(super) closed: Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
    /// On a declared mount, the row of the series this hook dispatched on: the one whose history IS the
    /// hook's own (`LiveBroker::history`; the core lends both from one series, `Arc` for `Arc`). `None` on an
    /// undeclared mount, and on a declared one whose dispatching series holds no history yet (no `Arc` to match).
    pub(super) dispatched: Option<usize>,
    /// The mount-wide status (`trading_status(None)`), what every order of the mount is judged against.
    pub(super) trading_status: vike_model::TradingStatus,
    /// The mount's leverage ceiling (`OrderBroker::leverage_ceiling`).
    pub(super) leverage_ceiling: vike_model::LeverageCeiling,
}

impl FoldView {
    /// Copy `ctx`'s read side: one row per id of the mount's universe (its own at least), read through `ctx`'s own
    /// answers, and the histories (its own on an undeclared mount, its own and each declared one's otherwise).
    pub(super) fn capture(ctx: &LiveBroker) -> FoldView {
        let declared = !ctx.bar_views.is_empty();
        // the hook's own history as the core lent it (a step's by borrow): `LiveBroker::history`, never the field
        let history = ctx.history();
        let ids = vike_model::SymbolIds::new(vike_model::OrderBroker::symbols(ctx).len().max(1));
        let rows = ids.map(|id| ViewRow::of(ctx, id)).collect();
        let bars = if declared {
            ctx.bar_views.clone()
        } else {
            vec![(vike_marketdata::Symbol::default(), history.clone())]
        };
        let dispatched = if declared {
            ctx.bar_views.iter().position(|(_, series)| BarHistory::ptr_eq(series, history))
        } else {
            None
        };
        FoldView {
            rows,
            declared,
            equity: vike_model::OrderBroker::equity(ctx),
            index: ctx.index,
            now: ctx.now,
            strategy_now: vike_model::OrderBroker::now(ctx),
            bars,
            universe: ctx.universe().cloned(),
            inputs: ctx.inputs.clone(),
            closed: ctx.closed_trades.clone(),
            dispatched,
            trading_status: vike_model::OrderBroker::trading_status(ctx, None),
            leverage_ceiling: vike_model::OrderBroker::leverage_ceiling(ctx),
        }
    }

    /// The history id `place` reads, as `LiveBroker::bars` answers it: the own id the first series (an undeclared
    /// mount's one), a leg its universe key's series (none without a universe or past it; the one history on an
    /// undeclared mount).
    pub(super) fn series(&self, place: usize) -> &[Bar] {
        let first = self.bars.first().map_or(&[][..], |(_, series)| series.as_slice());
        if place == 0 {
            return first;
        }
        let Some(key) = self.universe.as_deref().and_then(|u| u.keys().get(place)) else {
            return &[];
        };
        if !self.declared {
            return first;
        }
        self.bars.iter().find(|(s, _)| s == key).map_or(&[], |(_, series)| series.as_slice())
    }
}

/// One hook call waiting to be sent.
#[derive(Clone)]
pub(super) struct Pending {
    pub(super) hook: Hook,
    pub(super) view: Option<FoldView>,
}

impl Pending {
    /// Whether a newer `other` (read with `view`) replaces this one while it waits: the same conflating
    /// stream. A book names no symbol, so on a DECLARED mount two books are one stream when they
    /// dispatched on the same leg ([`FoldView::dispatched`]); one whose leg is not known is queued.
    pub(super) fn conflates_with(&self, other: &Hook, view: Option<&FoldView>) -> bool {
        let leg = |v: Option<&FoldView>| v.map(|v| (v.declared, v.dispatched));
        match (&self.hook, other) {
            (Hook::TickQuote(a), Hook::TickQuote(b)) => a.symbol == b.symbol,
            (Hook::Mark(a), Hook::Mark(b)) => a.symbol == b.symbol,
            (
                Hook::ReferenceQuote { venue: va, quote: a },
                Hook::ReferenceQuote { venue: vb, quote: b },
            ) => va == vb && a.symbol == b.symbol,
            (Hook::Flow(_), Hook::Flow(_)) => true,
            (Hook::OrderBook(_), Hook::OrderBook(_)) => {
                match (leg(self.view.as_ref()), leg(view)) {
                    (Some((false, _)), Some((false, _))) => true,
                    (Some((true, Some(a))), Some((true, Some(b)))) => a == b,
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

/// What the child sent, or that it is gone, tagged with the child's generation (a reader of a killed
/// child may still deliver; the supervisor ignores every generation but its current one).
pub(super) enum Inbound {
    Message(FromChild),
    Gone(supervisor::Crash),
    /// What no restart can mend (a state whose bytes are not msgpack): the mount stops, once.
    Unusable(String),
}

/// The queue the fold and the supervisor share.
#[derive(Default)]
pub(super) struct Outbox {
    pub(super) events: VecDeque<Pending>,
    /// What the reader delivered that the supervisor has not taken, each with its frame's bytes: at most
    /// `supervisor::INBOX_FRAMES_MAX` frames and `supervisor::INBOX_BYTES_MAX` bytes (the reader's bound).
    pub(super) inbox: VecDeque<(u64, Inbound, usize)>,
    /// The supervisor is parked waiting for an EVENT (not for a reply): only then does a push wake it.
    pub(super) idle: bool,
    /// The proxy was dropped (the mount went away, or the core stopped).
    pub(super) closing: bool,
    /// Stopped (a crash loop): events are dropped, counted.
    pub(super) refusing: bool,
    /// The queue passed [`QUEUE_CAP`]: the supervisor restarts the child.
    pub(super) overflow: bool,
    /// Events dropped since the last time it was said.
    pub(super) dropped: u64,
    /// While the core applies a reply (`Some(k)`, from its write until the core told its consequences: the tell the
    /// write answers when the core takes the mount's turn in that apply, `vike_core::MountReplyIntents::write`, else
    /// the ack, `vike_core::MountReplyIntents::applied`): the CONSEQUENCES of those orders the core delivers (a
    /// `Denied`, a fill) go to the head of the queue, the next one at `k`, ahead of every hook queued while
    /// the reply travelled, so the strategy hears them first, as it would in-process; but behind a queued
    /// `Hook::TradingStatus`, so a refusal never overtakes the tell of the status it was judged at. What the
    /// same apply delivers after the tell (the waiting rebalance's turn) is no consequence and queues at the back.
    pub(super) applying: Option<usize>,
    /// The core said the last reply handed to it was applied, consequences and all.
    pub(super) acked: bool,
    /// What the core's replay of the last reply handed to it found, for the supervisor to read once it is acked.
    pub(super) replayed: Option<Replayed>,
    /// A re-arm the host asked for (`RemoteHandle::commission_rearm`): the commission schedule the mount's account
    /// resolved, which the supervisor turns into the facts' account rate and a rebuilt strategy.
    pub(super) rearm: Option<Option<vike_model::CommissionSchedule>>,
    /// The supervisor's answer to that re-arm, in words, for the host waiting on it.
    pub(super) rearmed: Option<String>,
}

/// What the core's replay of a reply found (`Supervisor::apply_at_core`), written on the core's thread.
pub(super) struct Replayed {
    /// The core's last id for the mount after the replay and BEFORE the reply's spend: a refused order under an id above
    /// its event's floor and at or below this one names an id the core gave an order of its own, and is answered as
    /// such (`supervisor.rs`'s `not_sent_answers`). Read where the reply is written, never later:
    /// every hook handed to the mount after the spend notes the spent ids (`Shared::note_core_ids`).
    pub(super) core_last: Option<OrderStrategyId>,
    /// The calls the replay applied NOT AT ALL (`protocol::apply_reply`: an order id that is not new for the mount, a
    /// group whose first id and legs disagree) and why, for the supervisor to answer and restart the child.
    pub(super) refused: Option<(Vec<BrokerCall>, String)>,
}

/// The cache the core's synchronous reads are answered from.
#[derive(Default)]
pub(super) struct Cache {
    /// The state as the bytes the child last sent (the strategy's own msgpack), saved as they are when the
    /// core saves it ([`RemoteStrategy`]'s `save_state`) and handed back as they are to a restarted child.
    pub(super) state: Option<StrategyState>,
    pub(super) params: Option<StrategyParams>,
}

/// What the proxy, the supervisor and the handle share.
pub(super) struct Shared {
    pub(super) mount_id: vike_model::MountId,
    pub(super) outbox: Mutex<Outbox>,
    pub(super) wake: Condvar,
    pub(super) cache: Mutex<Cache>,
    pub(super) status: Mutex<RemoteStatus>,
    /// Why the child last died, kept after the restart that followed.
    pub(super) last_reason: Mutex<Option<SandboxDeath>>,
    /// The crashes in [`supervisor::CRASH_WINDOW`] the supervisor counted at the last one, kept after the restart
    /// that followed (a restart is over in seconds, so a reader polling [`Self::status`] alone would miss it).
    pub(super) crashes: AtomicUsize,
    /// The core's lane the replies go to, attached once the core is spawned.
    pub(super) lane: OnceLock<vike_execution::EventSender>,
    /// The current child's shared-ring waker (`supervisor.rs`'s `HostRing`), set at its open: the proxy's close pokes it,
    /// so a supervisor asleep on the ring sees the close at once, not at the hook's deadline. `None` on the pipe.
    pub(super) ring_wake: Mutex<Option<vike_ring_shm::RingShmWake>>,
    /// The highest order id the core's counter for this mount had used when last read (a hook's broker, an applied
    /// reply's), `0` for none. The core mints too (a rebalance's children, a restored order's id), so a child mints
    /// above it (`protocol::Open::order_ids_floor`).
    pub(super) core_ids_last: AtomicU64,
    /// The mount's MINT GATE (decision 0313 as amended 2026-12-21): the supervisor shuts it while an event that can
    /// place is in flight in the child and opens it once that event's ids are spent at the core, and the core mints no
    /// id for the mount while it is shut. The host hands the core this one with the mount ([`RemoteHandle::mint_gate`]).
    pub(super) mint_gate: Arc<vike_core::MintGate>,
    /// TESTS ONLY: the replies the supervisor began holding for the lane (`Supervisor::hold_for_lane`), so a test
    /// attaches once a hold began and not after a sleep it hoped was long enough.
    #[cfg(test)]
    pub(super) holds: AtomicUsize,
    /// TESTS ONLY (`test-support`): the replies the supervisor took off a shared ring, so an end-to-end test proves its
    /// child ATTACHED one and did not fall back to the pipe.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) ring_replies: AtomicU64,
}

impl Shared {
    pub(super) fn outbox(&self) -> MutexGuard<'_, Outbox> {
        self.outbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn set_status(&self, status: RemoteStatus) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
    pub(super) fn set_last_reason(&self, reason: &SandboxDeath) {
        *self.last_reason.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason.clone());
    }
    pub(super) fn set_crashes(&self, crashes: usize) {
        self.crashes.store(crashes, Ordering::Relaxed);
    }
    /// Keep `last`, the core counter's last id as just read, when it is the highest seen (the counter only rises).
    pub(super) fn note_core_ids(&self, last: Option<OrderStrategyId>) {
        if let Some(last) = last {
            self.core_ids_last.fetch_max(last.get(), Ordering::Relaxed);
        }
    }
    /// The highest id the core's counter was seen to have used (as noted, or as the core's last turn at the mount's gate
    /// left it: `vike_core::MintGate::core_last`), `None` before any.
    pub(super) fn core_ids_last(&self) -> Option<OrderStrategyId> {
        OrderStrategyId::new(self.core_ids_last.load(Ordering::Relaxed))
            .max(self.mint_gate.core_last())
    }
}

/// The host's handle on a sandboxed mount: it attaches the core's lane once the core runs, and reads the
/// mount's status.
#[derive(Clone)]
pub struct RemoteHandle {
    shared: Arc<Shared>,
}

impl RemoteHandle {
    /// Give the mount the core's lane (`vike_core::CoreHandle::event_sender`). A reply before it is held
    /// for it (until it comes or the mount ends) and applied the moment it is given when it waited no longer than its
    /// spec's `RemoteSpec::held_reply_max_age`; otherwise its orders are answered `Rejected` once the core took their
    /// ids' spend. A second call is ignored.
    pub fn attach(&self, lane: vike_execution::EventSender) {
        // Set under the outbox lock the waiting supervisor reads the lane under, so its wake-up is not lost.
        let out = self.shared.outbox();
        let _ = self.shared.lane.set(lane);
        drop(out);
        self.shared.wake.notify_all();
    }

    /// The mount's mint gate ([`Shared::mint_gate`]), born with the proxy, which hands it to the core WITH the mount
    /// (`crate::StrategyHosted::into_build`, inside `vike_core::StrategyMounted`): read here, never needed to mount.
    #[must_use]
    pub fn mint_gate(&self) -> Arc<vike_core::MintGate> {
        Arc::clone(&self.shared.mint_gate)
    }

    /// The mount's status now.
    #[must_use]
    pub fn status(&self) -> RemoteStatus {
        self.shared.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The mount's COMMISSION RE-ARM (`crate::CommissionRearm`), the sandboxed twin of the in-process maker's: called with
    /// the commission schedule the mount's account resolved, once, after the engines are built and before the core
    /// is spawned (`crate::commission_rearm_mounts`), it moves the facts' `commission_round_trip_rate_account` to the
    /// value `vike_market_making::commission_floor_rearm` arms from that schedule and REBUILDS the file's strategy in a fresh
    /// child with those facts (a strategy file is handed its facts at create only), when and only when that
    /// law moves the floor; it waits for the rebuild. It returns no strategy: the mount keeps this proxy.
    pub fn commission_rearm(&self) -> crate::CommissionRearm {
        let handle = self.clone();
        Box::new(move |schedule| {
            let answer = handle.rearm_commission(schedule);
            tracing::info!(target: TARGET, mount_id = %handle.shared.mount_id, %answer,
                "sandboxed strategy commission re-arm");
            None
        })
    }

    /// Ask the supervisor to re-arm at `schedule` and wait for its answer.
    fn rearm_commission(&self, schedule: Option<vike_model::CommissionSchedule>) -> String {
        let mut out = self.shared.outbox();
        (out.rearm, out.rearmed, out.idle) = (Some(schedule), None, false);
        drop(out);
        self.shared.wake.notify_all();
        let deadline = std::time::Instant::now() + supervisor::OPEN_DEADLINE * 2;
        let mut out = self.shared.outbox();
        loop {
            if let Some(answer) = out.rearmed.take() {
                return answer;
            }
            if out.closing {
                return "the mount went away".to_string();
            }
            let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return "no answer from the supervisor".to_string();
            };
            out =
                self.shared.wake.wait_timeout(out, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Why the child last died (kept once it was restarted), or `None` while it never has: [`Self::last_death`]'s words.
    #[must_use]
    pub fn last_reason(&self) -> Option<String> {
        self.last_death().map(|death| death.words)
    }

    /// Why the child last died, its words with their typed twin read together ([`SandboxDeath`]), or `None` while it
    /// never has.
    #[must_use]
    pub fn last_death(&self) -> Option<SandboxDeath> {
        self.shared.last_reason.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The crashes in [`supervisor::CRASH_WINDOW`] counted at the child's last one (`0` while it never crashed),
    /// kept after the restart that followed: a mount at [`supervisor::CRASH_LIMIT`] is stopped.
    #[must_use]
    pub fn crashes(&self) -> usize {
        self.shared.crashes.load(Ordering::Relaxed)
    }

    /// TESTS ONLY: how many replies the supervisor began holding for the lane ([`Shared::holds`]).
    #[cfg(test)]
    pub(super) fn holds(&self) -> usize {
        self.shared.holds.load(Ordering::SeqCst)
    }

    /// TESTS ONLY (`test-support`): how many replies the supervisor took off a shared ring (a slot of the reply, or one
    /// naming the socket), counted over every child of the mount; `0` while every hook crossed the pipe.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn ring_replies(&self) -> u64 {
        self.shared.ring_replies.load(Ordering::Relaxed)
    }

    /// TESTS ONLY: how many deliveries of the reader wait in the inbox ([`Outbox::inbox`]) once its last is the
    /// child's end (the reader stopped); `None` before.
    #[cfg(test)]
    pub(super) fn inbox_when_ended(&self) -> Option<usize> {
        let out = self.shared.outbox();
        matches!(out.inbox.back(), Some((_, Inbound::Gone(_), _))).then_some(out.inbox.len())
    }

    /// The id the core names the mount by.
    #[must_use]
    pub fn mount_id(&self) -> &str {
        self.shared.mount_id.name()
    }
}

/// The proxy the core mounts: every hook becomes an event for the child. Outside this crate it is held only inside
/// [`StrategySandboxed`], so no root boxes it into a mount without its gate.
pub struct RemoteStrategy {
    shared: Arc<Shared>,
    opened: Opened,
}

/// **A sandboxed strategy as a root holds it** (decision 0313's mint gate): the mount's [`RemoteStrategy`], which no
/// code outside this crate holds bare, so it reaches a mount only through `crate::StrategyHosted::into_build`, which
/// builds the mount's strategy handle with the proxy's own gate inside it (`vike_core::StrategyMounted::gated`), so no
/// root mounts the proxy without its gate. Boxed: the box its mount takes, made once.
pub struct StrategySandboxed(Box<RemoteStrategy>);

impl StrategySandboxed {
    /// [`RemoteStrategy::open`]'s proxy, sealed, and its handle.
    ///
    /// # Errors
    /// The reason the strategy did not open, as [`RemoteStrategy::open`] answers it.
    pub fn open(
        spec: RemoteSpec,
        launcher: Launcher,
    ) -> Result<(StrategySandboxed, RemoteHandle), vike_utility::errors::CarriedRefusal> {
        RemoteStrategy::open(spec, launcher)
            .map(|(proxy, handle)| (StrategySandboxed(Box::new(proxy)), handle))
    }

    /// The proxy, to read (its `echo`, its params): it is mounted only whole.
    #[must_use]
    pub fn proxy(&self) -> &RemoteStrategy {
        &self.0
    }

    /// The proxy boxed for its mount, and its own gate (`crate::StrategyHosted::into_build`).
    pub(crate) fn into_parts(self) -> (Box<RemoteStrategy>, Arc<vike_core::MintGate>) {
        let gate = Arc::clone(&self.0.shared.mint_gate);
        (self.0, gate)
    }
}

impl RemoteStrategy {
    /// Start the mount's supervisor, which starts the child with `launcher` and opens the strategy in it;
    /// answers once the child said `Opened`, or the reason it did not (refused, no answer within
    /// [`supervisor::OPEN_DEADLINE`], no process). The mount does not run on an `Err`. Crate-only: a root opens
    /// one sealed ([`StrategySandboxed::open`]).
    ///
    /// # Errors
    /// The reason the strategy did not open, in words for the mount's `NOT RUNNING` line, under the child's own id
    /// when its refusal has one (`FromChild::Refused`).
    pub(crate) fn open(
        spec: RemoteSpec,
        launcher: Launcher,
    ) -> Result<(RemoteStrategy, RemoteHandle), vike_utility::errors::CarriedRefusal> {
        let shared = Arc::new(Shared {
            mount_id: vike_model::MountId::new(&spec.mount_id()),
            outbox: Mutex::new(Outbox::default()),
            wake: Condvar::new(),
            cache: Mutex::new(Cache::default()),
            status: Mutex::new(RemoteStatus::Running),
            last_reason: Mutex::new(None),
            crashes: AtomicUsize::new(0),
            lane: OnceLock::new(),
            ring_wake: Mutex::new(None),
            core_ids_last: AtomicU64::new(0),
            mint_gate: Arc::new(vike_core::MintGate::new()),
            #[cfg(test)]
            holds: AtomicUsize::new(0),
            #[cfg(any(test, feature = "test-support"))]
            ring_replies: AtomicU64::new(0),
        });
        let opened = supervisor::start(Arc::clone(&shared), spec, launcher)?;
        let handle = RemoteHandle { shared: Arc::clone(&shared) };
        Ok((RemoteStrategy { shared, opened }, handle))
    }

    /// The file's effective-params line (its `echo` export) as the child opened it, `(key, value)` in the
    /// file's order; `None` for a file with no `echo` export.
    #[must_use]
    pub fn echo(&self) -> Option<&[(String, String)]> {
        self.opened.echo.as_deref()
    }

    /// Queue one hook call for the child. On the fold thread: see the module doc.
    fn push(&self, hook: Hook, ctx: Option<&mut LiveBroker>) {
        let view = ctx.map(|ctx| self.capture(ctx));
        self.push_view(hook, view);
    }

    /// The hook's read side, and the core's last minted id noted (`Shared::note_core_ids`).
    fn capture(&self, ctx: &mut LiveBroker) -> FoldView {
        self.shared.note_core_ids(ctx.order_ids().last());
        FoldView::capture(ctx)
    }

    /// [`Self::push`] with the read side already copied.
    fn push_view(&self, hook: Hook, view: Option<FoldView>) {
        let mut out = self.shared.outbox();
        if out.refusing {
            out.dropped += 1;
            return;
        }
        if let Some(at) = out.applying {
            // A consequence of the reply the core is applying now: see `Outbox::applying`. Never ahead of a status
            // tell still queued, whose status its view already reads: the child hears no refusal of a status it
            // was not told.
            let told = out.events.iter().rposition(|p| matches!(p.hook, Hook::TradingStatus(_)));
            let at = told.map_or(at, |t| at.max(t + 1));
            out.events.insert(at, Pending { hook, view });
            out.applying = Some(at + 1);
            return self.wake_idle(out);
        }
        // Only a market stream conflates, so only one scans the queue for its older self.
        let stream = matches!(
            hook,
            Hook::TickQuote(_)
                | Hook::OrderBook(_)
                | Hook::Mark(_)
                | Hook::ReferenceQuote { .. }
                | Hook::Flow(_)
        );
        let older = if stream {
            out.events.iter().position(|p| p.conflates_with(&hook, view.as_ref()))
        } else {
            None
        };
        if let Some(at) = older {
            out.events.remove(at);
        } else if out.events.len() >= QUEUE_CAP {
            out.overflow = true;
            if !hook.is_lossless() {
                out.dropped += 1;
                return self.wake_idle(out);
            }
        }
        out.events.push_back(Pending { hook, view });
        self.wake_idle(out);
    }

    fn wake_idle(&self, mut out: MutexGuard<'_, Outbox>) {
        if out.idle {
            out.idle = false;
            drop(out);
            self.shared.wake.notify_all();
        }
    }
}

impl Drop for RemoteStrategy {
    fn drop(&mut self) {
        self.shared.outbox().closing = true;
        self.shared.wake.notify_all();
        if let Some(ring) = &*self.shared.ring_wake.lock().unwrap_or_else(PoisonError::into_inner) {
            ring.wake();
        }
    }
}

impl Strategy<LiveBroker<'_>> for RemoteStrategy {
    fn warmup(&self) -> usize {
        self.opened.warmup
    }
    fn inputs(&self) -> Vec<String> {
        self.opened.inputs.clone()
    }
    fn symbols(&self) -> Vec<String> {
        self.opened.symbols.clone()
    }
    fn hears_bar_steps(&self) -> bool {
        self.opened.hears_bar_steps
    }
    fn hears_order_events(&self) -> bool {
        self.opened.hears_order_events
    }
    fn hears(&self) -> vike_model::StrategyHears {
        vike_model::StrategyHears::from_bits(self.opened.hears)
    }
    fn on_start(&mut self, broker: &mut LiveBroker) {
        self.push(Hook::Start, Some(broker));
    }
    /// A live mount's WARM bar (`LiveBroker::warming_up`) goes as `Hook::BarWarm`: its child refuses what it places.
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let hook =
            if broker.warming_up() { Hook::BarWarm(bar.clone()) } else { Hook::Bar(bar.clone()) };
        self.push(hook, Some(broker));
    }
    /// Its reply answers a bar step, as `on_bar`'s does (`vike_execution::MountReply::on_bar`). The child reads the
    /// step's close (`FoldView::strategy_now`, the hook's `now()`); the reply carries the step's open, its time, and
    /// is drained at the core's clock (`vike_core`'s `CoreThread::apply_mount_reply`).
    fn on_bar_step(&mut self, broker: &mut LiveBroker, step: &vike_model::BarStep<'_>) {
        let mut view = self.capture(broker);
        view.now = step.timestamp;
        self.push_view(Hook::BarStep(Box::new(super::protocol::BarStepCopy::of(step))), Some(view));
    }
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, q: &TickQuote) {
        self.push(Hook::TickQuote(q.clone()), Some(broker));
    }
    fn on_tick_trade(&mut self, broker: &mut LiveBroker, t: &TickTrade) {
        self.push(Hook::TickTrade(t.clone()), Some(broker));
    }
    /// The core's own book by its `Arc` (`LiveBroker::shared_l2_book`): no level is copied on the fold thread; the
    /// supervisor encodes it from the shared book. Only a book the core's lane did not lend is copied.
    fn on_l2_book(&mut self, broker: &mut LiveBroker, book: &L2Book) {
        let book = broker.shared_l2_book(book).unwrap_or_else(|| Arc::new(book.clone()));
        self.push(Hook::OrderBook(book), Some(broker));
    }
    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.push(Hook::Fill(fill.clone()), Some(broker));
    }
    fn on_feed_status(&mut self, broker: &mut LiveBroker, status: FeedStatus) {
        self.push(Hook::FeedStatus(status), Some(broker));
    }
    /// Lossless (`Hook::is_lossless`): never dropped at a full queue, re-sent to a child that died holding it.
    fn on_trading_status(&mut self, broker: &mut LiveBroker, status: &vike_model::TradingStatus) {
        self.push(Hook::TradingStatus(PipeStatus::of(*status)), Some(broker));
    }
    fn on_tick_mark(&mut self, broker: &mut LiveBroker, mark: &TickMark) {
        self.push(Hook::Mark(*mark), Some(broker));
    }
    fn on_tick_quote_reference(
        &mut self,
        broker: &mut LiveBroker,
        venue: vike_model::Venue,
        q: &TickQuote,
    ) {
        let hook = Hook::ReferenceQuote { venue, quote: q.clone() };
        self.push(hook, Some(broker));
    }
    fn on_flow_toxicity(&mut self, broker: &mut LiveBroker, flow: FlowToxicity) {
        self.push(Hook::Flow(flow), Some(broker));
    }
    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        self.push(Hook::OrderEvent(*event), Some(broker));
    }
    fn on_order_resized(
        &mut self,
        broker: &mut LiveBroker,
        order: OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.push(Hook::OrderResized { order, asked, sent }, Some(broker));
    }
    fn on_strategy_params(&mut self, broker: &mut LiveBroker, params: &StrategyParams) {
        self.push(Hook::ParamsUpdated(Box::new(params.clone())), Some(broker));
    }
    fn params(&self) -> Option<StrategyParams> {
        self.shared.cache().params.clone()
    }
    fn on_stop(&mut self, broker: &mut LiveBroker) {
        self.push(Hook::Stop, Some(broker));
    }
    /// The state the child last sent, as its bytes: what the core saves (an unmount, the shutdown, the
    /// state timer) is the strategy's own msgpack, checked once when it arrived (a mount whose state is
    /// not msgpack is stopped there), never decoded here.
    fn save_state(&self) -> Option<StrategyState> {
        self.shared.cache().state.clone()
    }
    /// Handed to the child, which loads it on its side and reports a refusal there in the strategy's words
    /// (`serve`, its line logged under this mount's id): the pipe carries no answer back, so the core is
    /// answered `Ok` (sdk-7 ships the shape; what a refusal does on the tradehub is a later word, W2).
    fn load_state(
        &mut self,
        state: &StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        self.shared.cache().state = Some(state.clone());
        self.push(Hook::LoadState(state.clone()), None);
        Ok(())
    }
}
