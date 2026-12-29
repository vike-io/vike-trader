//! THE TIER INTERLOCK: a bridge past a `demo` account's tier (resolve, bind or identity) leaves
//! the account NOT RUNNING — and so does a `live` account whose bridge would bind DEMO (the
//! no-downgrade rule). Never a paper engine in its place (decision 0156).
use super::*;

/// A live client that records its shutdown.
struct Detaching(&'static AtomicBool);
impl vike_execution::ExecutionClient for Detaching {
    type Sessions = vike_order_sessions::OrderSessions;

    fn submit(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn detach(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A bridge past its tier: `resolve` answers `resolution` and `start` binds `binds` whatever
/// `AdapterInputs::tier` says (the defects the interlock exists for). It carries a
/// reconcile client, an identity report and an exclusive resource, so a test sees all three
/// dropped.
struct Overreach {
    venue: vike_model::Venue,
    resource: &'static str,
    resolution: ArmingResolution,
    binds: AccountTier,
    detached: &'static AtomicBool,
    mounts: AtomicUsize,
}

impl VenueAdapter for Overreach {
    fn venue(&self) -> vike_model::Venue {
        self.venue
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        crate::trade::adapters::testutil::exclusive_declaration(self.resource)
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        self.resolution
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        self.mounts.fetch_add(1, Ordering::SeqCst);
        detaching_outcome(self.detached, self.binds, "0xplanted", "a planted answer")
    }
}

/// A live start on a [`Detaching`] client bound at `tier`, with a reconcile client and an identity
/// report of `book` at `tier`: what both planted bridges past their tier answer.
fn detaching_outcome(
    detached: &'static AtomicBool,
    tier: AccountTier,
    book: &str,
    evidence: &'static str,
) -> AdapterOutcome {
    AdapterOutcome {
        exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
            client: Box::new(Detaching(detached)),
            bound_tier: tier,
            grid: None,
            contract_value: None,
            margin_mode: None,
            leg_grids: vec![],
        }),
        reconcile: Some(Box::new(EmptyReconcile)),
        identity: Some(BookConfirmed { book: book.to_string(), evidence, tier }),
    }
}

static DEFAULT_ACCOUNT: AccountLabel = AccountLabel::Default;

/// `contract_parts`' inputs for a DEFAULT-account start of `venue` at `tier`.
fn call<'a>(
    registry: &'static [VenueAdapterRow],
    venue: &'a str,
    vars: &'a HashMap<String, String>,
    events: &'a vike_execution::EventSender,
    risk: &'a vike_model::ProfileRisk,
    policy: &vike_tradehub_core::AdapterPolicy,
    tier: AccountTier,
) -> crate::trade::adapters::contract::ContractCall<'a> {
    crate::trade::adapters::contract::ContractCall {
        registry,
        venue,
        symbol: "BTCUSDT",
        account: &DEFAULT_ACCOUNT,
        declared_legs: &[],
        vars,
        events,
        reconcile_enabled: false,
        reconcile_trigger: None,
        risk_profile: Some(risk),
        // The call borrows its snapshot for `'a`, and a test's policy is a throw-away value: leak the
        // (tiny) copy rather than thread a second owner through a dozen call sites.
        policy: Some(Box::leak(Box::new(snapshot_of(policy)))),
        tier,
        halt_admit: vike_model::HaltAdmit::Admit,
        market_slippage: None,
        fx_clock: None,
        // a test's throw-away table, leaked like the policy above
        order_sessions: Box::leak(Box::new(std::sync::Arc::new(
            vike_order_sessions::OrderSessions::new(),
        ))),
        grids: None,
    }
}

const RESOLVES_LIVE_RESOURCE: &str = "the resolve-half interlock's resource";
static RESOLVES_LIVE_DETACHED: AtomicBool = AtomicBool::new(false);
static RESOLVES_LIVE: Overreach = Overreach {
    venue: vike_model::Venue::Okx,
    resource: RESOLVES_LIVE_RESOURCE,
    resolution: ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None },
    binds: AccountTier::Live,
    detached: &RESOLVES_LIVE_DETACHED,
    mounts: AtomicUsize::new(0),
};
static RESOLVES_LIVE_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&RESOLVES_LIVE)];

/// The account [`crate::trade::adapters::contract::contract_parts`] reported as NOT RUNNING, or a panic naming
/// what came back instead.
fn parts_stopped(
    result: Result<
        crate::trade::adapters::contract::Bound,
        crate::trade::adapters::contract::VenueAdapterStartRefusal,
    >,
) -> vike_tradehub_core::ArmingNotRunning {
    match result {
        // The lane answers a WORD; the fold wraps it with the venue, account and tier (what
        // `start_one`-driven tests below assert), so only the block is the lane's to state.
        Err(crate::trade::adapters::contract::VenueAdapterStartRefusal { block, .. }) => {
            vike_tradehub_core::ArmingNotRunning {
                venue: String::new(),
                account: AccountLabel::Default,
                tier: None,
                block,
            }
        }
        Ok(bind) => panic!("expected NOT RUNNING, got a bind at {}", bind.started.bound_tier),
    }
}

/// Resolve half: a `resolve` answering LIVE under a `demo` tier does NOT RUN (no session, no
/// claim, `AdapterFailed`) while the arming projection still shows the wrong answer; under `live` it
/// starts live. Before decision 0156 it started PAPER under the demo account's name.
#[test]
fn a_resolve_that_answers_live_under_a_demo_tier_does_not_run_and_opens_no_session() {
    let vars = HashMap::new();
    assert_eq!(
        crate::trade::adapters::arming::venue_arming_under(
            &RESOLVES_LIVE_REG,
            "okx",
            &vars,
            &vike_config::Flags::default(),
            no_credentials(),
            AccountTier::Demo
        ),
        (Some(AccountTier::Live), ArmingBlock::None),
        "the projection is NOT clamped, so `vike-backend venues` shows the bridge's wrong answer"
    );
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let stopped = not_running(start_one(
        &RESOLVES_LIVE_REG,
        "okx",
        "BTC-USDT-SWAP",
        &tx,
        &mut live,
        Some(&budget()),
        Some(&policy("okx", AccountTier::Demo)),
    ));
    assert_eq!(
        (stopped.tier, stopped.block),
        (Some(AccountTier::Demo), ArmingBlock::AdapterFailed)
    );
    assert!(live.is_empty(), "no live entry under a demo tier");
    assert_eq!(
        RESOLVES_LIVE.mounts.load(Ordering::SeqCst),
        0,
        "the bridge is never asked to mount"
    );
    assert!(
        crate::trade::adapters::exclusive::claim(RESOLVES_LIVE_RESOURCE).is_some(),
        "…and its resource was never claimed"
    );

    let (engine, _reconcile) = start_one(
        &RESOLVES_LIVE_REG,
        "okx",
        "BTC-USDT-SWAP",
        &tx,
        &mut live,
        Some(&budget()),
        Some(&policy("okx", AccountTier::Live)),
    )
    .unwrap_or_else(|e| panic!("a live tier mounts: {e}"));
    assert!(
        live.contains(&vike_execution::testing::account_key("okx")),
        "under a live tier the same answer mounts live"
    );
    assert_eq!(engine.tier, AccountTier::Live);
    assert_eq!(RESOLVES_LIVE.mounts.load(Ordering::SeqCst), 1);
}

const BINDS_LIVE_RESOURCE: &str = "the mount-half interlock's resource";
static BINDS_LIVE_DETACHED: AtomicBool = AtomicBool::new(false);
static BINDS_LIVE: Overreach = Overreach {
    venue: vike_model::Venue::Bybit,
    resource: BINDS_LIVE_RESOURCE,
    resolution: ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None },
    binds: AccountTier::Live,
    detached: &BINDS_LIVE_DETACHED,
    mounts: AtomicUsize::new(0),
};
static BINDS_LIVE_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&BINDS_LIVE)];

/// Start half: resolving DEMO but binding LIVE under a `demo` tier is shut down and does NOT RUN
/// (`AdapterFailed`: no live entry, no engine; claim released). Under a `live` tier the same bridge
/// never reaches `start`: its DEMO resolve is the no-downgrade refusal, `LiveCredentialsAbsent`.
#[test]
fn a_start_that_binds_live_under_a_demo_tier_is_shut_down_and_does_not_run() {
    let vars = HashMap::new();
    let (tx, _rx) = vike_execution::event_channel(8);
    let risk = budget();
    let demo = policy("bybit", AccountTier::Demo);

    // (1) The parts: none — the account does not run, and the bridge's client is shut down.
    let stopped = parts_stopped(crate::trade::adapters::contract::contract_parts(
        &BINDS_LIVE,
        call(&BINDS_LIVE_REG, "bybit", &vars, &tx, &risk, &demo, AccountTier::Demo),
    ));
    assert_eq!(stopped.block, ArmingBlock::AdapterFailed);
    assert!(BINDS_LIVE_DETACHED.load(Ordering::SeqCst), "the refused client is shut down");
    assert!(
        crate::trade::adapters::exclusive::claim(BINDS_LIVE_RESOURCE).is_some(),
        "the claim was released"
    );

    // (2) The engine: none, and no live entry.
    let mut live = HashSet::new();
    let stopped = not_running(start_one(
        &BINDS_LIVE_REG,
        "bybit",
        "BTCUSDT",
        &tx,
        &mut live,
        Some(&risk),
        Some(&demo),
    ));
    assert_eq!(stopped.block, ArmingBlock::AdapterFailed);
    assert!(live.is_empty(), "no live entry under a demo tier");

    // (3) Under a `live` tier: a DEMO resolve does not run before `start` is ever called.
    let mounts = BINDS_LIVE.mounts.load(Ordering::SeqCst);
    let stopped = not_running(start_one(
        &BINDS_LIVE_REG,
        "bybit",
        "BTCUSDT",
        &tx,
        &mut live,
        Some(&risk),
        Some(&policy("bybit", AccountTier::Live)),
    ));
    assert_eq!(
        (stopped.tier, stopped.block),
        (Some(AccountTier::Live), ArmingBlock::LiveCredentialsAbsent)
    );
    assert!(live.is_empty(), "a live account never trades what its bridge resolved as demo");
    assert_eq!(BINDS_LIVE.mounts.load(Ordering::SeqCst), mounts, "the bridge is never asked");
}

/// EXEC keeps to the tier, IDENTITY does not: a client bound at `resolves` with recon
/// (`live_execution`) or a paper exec (hyperliquid's `userRole` answer surviving a failed `meta`),
/// each reporting identity at `identity_tier` whatever `AdapterInputs::tier` says.
struct IdentityOverreach {
    venue: vike_model::Venue,
    resolves: AccountTier,
    live_execution: bool,
    identity_tier: AccountTier,
    detached: &'static AtomicBool,
    mounts: AtomicUsize,
}

impl VenueAdapter for IdentityOverreach {
    fn venue(&self) -> vike_model::Venue {
        self.venue
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { addresses_accounts: true, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: self.resolves, held_below_live: None }
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        self.mounts.fetch_add(1, Ordering::SeqCst);
        let (exec, recon) = if self.live_execution {
            let live = VenueAdapterExecutionRunning {
                client: Box::new(Detaching(self.detached)),
                bound_tier: self.resolves,
                grid: None,
                contract_value: None,
                margin_mode: None,
                leg_grids: vec![],
            };
            (
                VenueAdapterExecutionOutcome::Running(live),
                Some(Box::new(EmptyReconcile) as Box<dyn vike_execution::recon::ReconcileClient>),
            )
        } else {
            (VenueAdapterExecutionOutcome::NotRunning, None)
        };
        AdapterOutcome {
            exec,
            reconcile: recon,
            identity: Some(BookConfirmed {
                book: "0xplanted".to_string(),
                evidence: "a planted answer",
                tier: self.identity_tier,
            }),
        }
    }
}

static IDENTITY_LIVE_WITH_CLIENT_DETACHED: AtomicBool = AtomicBool::new(false);
static IDENTITY_LIVE_WITH_CLIENT: IdentityOverreach = IdentityOverreach {
    venue: vike_model::Venue::Binance,
    resolves: AccountTier::Demo,
    live_execution: true,
    identity_tier: AccountTier::Live,
    detached: &IDENTITY_LIVE_WITH_CLIENT_DETACHED,
    mounts: AtomicUsize::new(0),
};
static IDENTITY_LIVE_WITH_CLIENT_REG: [VenueAdapterRow; 1] =
    [VenueAdapterRow::Adapter(&IDENTITY_LIVE_WITH_CLIENT)];

static IDENTITY_LIVE_PAPER_DETACHED: AtomicBool = AtomicBool::new(false);
static IDENTITY_LIVE_PAPER: IdentityOverreach = IdentityOverreach {
    venue: vike_model::Venue::Hyperliquid,
    resolves: AccountTier::Demo,
    live_execution: false,
    identity_tier: AccountTier::Live,
    detached: &IDENTITY_LIVE_PAPER_DETACHED,
    mounts: AtomicUsize::new(0),
};
static IDENTITY_LIVE_PAPER_REG: [VenueAdapterRow; 1] =
    [VenueAdapterRow::Adapter(&IDENTITY_LIVE_PAPER)];

static IDENTITY_DEMO_DETACHED: AtomicBool = AtomicBool::new(false);
static IDENTITY_DEMO: IdentityOverreach = IdentityOverreach {
    venue: vike_model::Venue::Okx,
    resolves: AccountTier::Demo,
    live_execution: true,
    identity_tier: AccountTier::Demo,
    detached: &IDENTITY_DEMO_DETACHED,
    mounts: AtomicUsize::new(0),
};
static IDENTITY_DEMO_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&IDENTITY_DEMO)];

/// The live-tier control: a bridge resolving LIVE whose paper outcome carries a LIVE identity.
static IDENTITY_LIVE_AT_LIVE_DETACHED: AtomicBool = AtomicBool::new(false);
static IDENTITY_LIVE_AT_LIVE: IdentityOverreach = IdentityOverreach {
    venue: vike_model::Venue::Hyperliquid,
    resolves: AccountTier::Live,
    live_execution: false,
    identity_tier: AccountTier::Live,
    detached: &IDENTITY_LIVE_AT_LIVE_DETACHED,
    mounts: AtomicUsize::new(0),
};
static IDENTITY_LIVE_AT_LIVE_REG: [VenueAdapterRow; 1] =
    [VenueAdapterRow::Adapter(&IDENTITY_LIVE_AT_LIVE)];

/// Identity half: a LIVE-tier identity under a `demo` tier is refused whole (NOT RUNNING,
/// `AdapterFailed`, client shut down) even when the exec kept to the tier — otherwise the start
/// records it as a LIVE-tier account. Controls: a DEMO identity under the same tier is kept (the
/// guard is the identity's tier), and a LIVE one under `live` passes the guard (the guard is the
/// account's tier) — though a start that built no client there does not run either.
#[test]
fn an_identity_at_the_live_tier_under_a_demo_tier_is_refused_and_the_account_does_not_run() {
    let vars = HashMap::new();
    let (tx, _rx) = vike_execution::event_channel(8);
    let risk = budget();

    // A live client bound to DEMO beside a LIVE identity.
    let demo = policy("binance", AccountTier::Demo);
    let stopped = parts_stopped(crate::trade::adapters::contract::contract_parts(
        &IDENTITY_LIVE_WITH_CLIENT,
        call(
            &IDENTITY_LIVE_WITH_CLIENT_REG,
            "binance",
            &vars,
            &tx,
            &risk,
            &demo,
            AccountTier::Demo,
        ),
    ));
    assert_eq!(IDENTITY_LIVE_WITH_CLIENT.mounts.load(Ordering::SeqCst), 1, "the bridge was asked");
    assert_eq!(stopped.block, ArmingBlock::AdapterFailed, "the account does not run");
    assert!(
        IDENTITY_LIVE_WITH_CLIENT_DETACHED.load(Ordering::SeqCst),
        "the refused client is shut down"
    );

    // A paper exec beside a LIVE identity — the shape that was never shut down at all.
    let demo = policy("hyperliquid", AccountTier::Demo);
    let stopped = parts_stopped(crate::trade::adapters::contract::contract_parts(
        &IDENTITY_LIVE_PAPER,
        call(&IDENTITY_LIVE_PAPER_REG, "hyperliquid", &vars, &tx, &risk, &demo, AccountTier::Demo),
    ));
    assert_eq!(IDENTITY_LIVE_PAPER.mounts.load(Ordering::SeqCst), 1, "the bridge was asked");
    assert_eq!(stopped.block, ArmingBlock::AdapterFailed);

    // Control 1: a DEMO identity under the same tier is kept, beside its live client.
    let demo = policy("okx", AccountTier::Demo);
    let parts = crate::trade::adapters::contract::contract_parts(
        &IDENTITY_DEMO,
        call(&IDENTITY_DEMO_REG, "okx", &vars, &tx, &risk, &demo, AccountTier::Demo),
    )
    .unwrap_or_else(|e| panic!("a demo identity under a demo tier mounts: {e:?}"));
    assert_eq!(parts.started.bound_tier, AccountTier::Demo, "the demo-bound client is kept");
    assert_eq!(
        parts.confirmed_book,
        Some(vike_bridge_core::venue_adapter::BookConfirmed {
            book: "0xplanted".to_string(),
            evidence: "a planted answer",
            tier: AccountTier::Demo,
        }),
        "…and the DEMO identity is recorded"
    );
    assert!(!IDENTITY_DEMO_DETACHED.load(Ordering::SeqCst), "nothing was shut down");

    // Control 2: under a `live` tier the LIVE identity passes the guard, so the bridge's paper
    // outcome is not refused as beyond the tier — it is a start that built no client, and the
    // account does not run (`AdapterFailed`); its identity is recorded on that path
    // (`crate::trade::adapters::book_identity::record_confirmation`), not dropped.
    let live = policy("hyperliquid", AccountTier::Live);
    let stopped = parts_stopped(crate::trade::adapters::contract::contract_parts(
        &IDENTITY_LIVE_AT_LIVE,
        call(
            &IDENTITY_LIVE_AT_LIVE_REG,
            "hyperliquid",
            &vars,
            &tx,
            &risk,
            &live,
            AccountTier::Live,
        ),
    ));
    assert_eq!(stopped.block, ArmingBlock::AdapterFailed);
    assert_eq!(IDENTITY_LIVE_AT_LIVE.mounts.load(Ordering::SeqCst), 1, "the bridge was asked");
    assert!(!IDENTITY_LIVE_AT_LIVE_DETACHED.load(Ordering::SeqCst), "nothing was refused");
}

// ---- THE NO-DOWNGRADE RULE: a `live` account never trades demo ----

/// A bridge that falls back to its DEMO tier when the account is `live` and only demo keys are
/// stored. Aster's testnet fallback (`ArmingHeldBelowLive::LiveCredentialsAbsent`) and every demo-only
/// arm (`ArmingHeldBelowLive::DemoOnlyArm`) have this shape: `resolve` answers DEMO and `start` binds
/// DEMO whatever `AdapterInputs::tier` says.
struct DemoFallback {
    venue: vike_model::Venue,
    held: ArmingHeldBelowLive,
    detached: &'static AtomicBool,
    mounts: AtomicUsize,
}

impl VenueAdapter for DemoFallback {
    fn venue(&self) -> vike_model::Venue {
        self.venue
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { addresses_accounts: true, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: Some(self.held) }
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        self.mounts.fetch_add(1, Ordering::SeqCst);
        detaching_outcome(self.detached, AccountTier::Demo, "0xdemo", "a planted demo answer")
    }
}

static TESTNET_FALLBACK_DETACHED: AtomicBool = AtomicBool::new(false);
static TESTNET_FALLBACK: DemoFallback = DemoFallback {
    venue: vike_model::Venue::Aster,
    held: ArmingHeldBelowLive::LiveCredentialsAbsent,
    detached: &TESTNET_FALLBACK_DETACHED,
    mounts: AtomicUsize::new(0),
};
static TESTNET_FALLBACK_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&TESTNET_FALLBACK)];

static DEMO_ONLY_DETACHED: AtomicBool = AtomicBool::new(false);
static DEMO_ONLY: DemoFallback = DemoFallback {
    venue: vike_model::Venue::Ibkr,
    held: ArmingHeldBelowLive::DemoOnlyArm,
    detached: &DEMO_ONLY_DETACHED,
    mounts: AtomicUsize::new(0),
};
static DEMO_ONLY_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&DEMO_ONLY)];

/// **A `live` account whose bridge would bind DEMO does NOT RUN, never demo, never paper** — for
/// the testnet fallback and the demo-only arm alike: the projection says it does not run,
/// `LiveCredentialsAbsent`, `contract_parts` never calls the bridge's `start` (no demo session
/// under the live account's name), no live entry. Control: the SAME bridge under a `demo` tier
/// starts demo.
#[test]
fn a_live_account_whose_bridge_would_bind_demo_does_not_run_never_demo() {
    let vars = HashMap::new();
    let (tx, _rx) = vike_execution::event_channel(8);
    let risk = budget();
    let rows: [(&'static DemoFallback, &'static [VenueAdapterRow], &str); 2] =
        [(&TESTNET_FALLBACK, &TESTNET_FALLBACK_REG, "aster"), (&DEMO_ONLY, &DEMO_ONLY_REG, "ibkr")];
    for (row, reg, venue) in rows {
        let live_tier = policy(venue, AccountTier::Live);
        let projected =
            crate::trade::adapters::testutil::rows_of(reg, venue, &vars, Some(&live_tier));
        assert_eq!(
            (projected[0].tier, projected[0].effective, projected[0].block),
            (Some(AccountTier::Live), None, ArmingBlock::LiveCredentialsAbsent),
            "{venue}: the projection says the live account does not run, naming the live key set"
        );
        let stopped = parts_stopped(crate::trade::adapters::contract::contract_parts(
            row,
            call(reg, venue, &vars, &tx, &risk, &live_tier, AccountTier::Live),
        ));
        assert_eq!(stopped.block, ArmingBlock::LiveCredentialsAbsent, "{venue}");
        assert_eq!(row.mounts.load(Ordering::SeqCst), 0, "{venue}: the bridge is never asked");

        let mut live = HashSet::new();
        let stopped = not_running(start_one(
            reg,
            venue,
            "BTCUSDT",
            &tx,
            &mut live,
            Some(&risk),
            Some(&live_tier),
        ));
        assert_eq!(stopped.block, ArmingBlock::LiveCredentialsAbsent, "{venue}");
        assert!(live.is_empty(), "{venue}: no live entry for a live account that does not run");
        assert_eq!(row.mounts.load(Ordering::SeqCst), 0, "{venue}: still never asked");

        // The control: a `demo` account on the same bridge trades demo.
        let demo_tier = policy(venue, AccountTier::Demo);
        let (engine, _reconcile) =
            start_one(reg, venue, "BTCUSDT", &tx, &mut live, Some(&risk), Some(&demo_tier))
                .unwrap_or_else(|e| panic!("{venue}: a demo tier mounts: {e}"));
        assert!(
            live.contains(&vike_execution::testing::account_key(venue)),
            "{venue}: a demo account mounts its demo tier"
        );
        assert_eq!(engine.tier, AccountTier::Demo, "{venue}");
        assert!(!row.detached.load(Ordering::SeqCst), "{venue}: nothing was shut down");
    }
}

static RESOLVES_LIVE_BINDS_DEMO_DETACHED: AtomicBool = AtomicBool::new(false);
static RESOLVES_LIVE_BINDS_DEMO: Overreach = Overreach {
    venue: vike_model::Venue::Okx,
    resource: "the no-downgrade mount half's resource",
    resolution: ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None },
    binds: AccountTier::Demo,
    detached: &RESOLVES_LIVE_BINDS_DEMO_DETACHED,
    mounts: AtomicUsize::new(0),
};
static RESOLVES_LIVE_BINDS_DEMO_REG: [VenueAdapterRow; 1] =
    [VenueAdapterRow::Adapter(&RESOLVES_LIVE_BINDS_DEMO)];

/// The no-downgrade rule's START half: a bridge that resolves LIVE for a `live` account but whose
/// `start` binds DEMO is shut down and the account does NOT RUN (`AdapterFailed`) — no engine, no
/// live entry, no reconcile handle.
#[test]
fn a_start_that_binds_demo_for_a_live_account_is_shut_down_and_does_not_run() {
    let vars = HashMap::new();
    let (tx, _rx) = vike_execution::event_channel(8);
    let risk = budget();
    let live_tier = policy("okx", AccountTier::Live);
    let stopped = parts_stopped(crate::trade::adapters::contract::contract_parts(
        &RESOLVES_LIVE_BINDS_DEMO,
        call(
            &RESOLVES_LIVE_BINDS_DEMO_REG,
            "okx",
            &vars,
            &tx,
            &risk,
            &live_tier,
            AccountTier::Live,
        ),
    ));
    assert_eq!(RESOLVES_LIVE_BINDS_DEMO.mounts.load(Ordering::SeqCst), 1, "the bridge was asked");
    assert_eq!(
        stopped.block,
        ArmingBlock::AdapterFailed,
        "a DEMO bind for a live account does not run"
    );
    assert!(RESOLVES_LIVE_BINDS_DEMO_DETACHED.load(Ordering::SeqCst), "the client is shut down");
}

/// The default account with nothing stored — the planted venues here read no credential.
fn no_credentials() -> vike_secrets::account_credentials::AccountCredentials<'static> {
    vike_secrets::account_credentials::AccountCredentials::none()
}
