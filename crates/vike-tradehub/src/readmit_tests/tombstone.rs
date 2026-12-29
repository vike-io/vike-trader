//! a STOPPED engine's tombstone in the journal is no engine to re-admit into (v0.1.77 boot on the CI box)

use super::*;

/// A lease registry as `TradeLeaseRegistry` answers it: a route key in `leased` has an open lease and is
/// answered, any other has none (the daemon's own wording). Records every route key it was asked.
struct Leases {
    leased: &'static [&'static str],
    asked: std::sync::Mutex<Vec<String>>,
}

impl Leases {
    fn of(leased: &'static [&'static str]) -> Self {
        Leases { leased, asked: std::sync::Mutex::new(Vec::new()) }
    }
}

impl SymbolAdmitter for Leases {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let venue = route_key.venue.word();
        self.asked.lock().unwrap().push(route_key.to_string());
        if self.leased.contains(&route_key.word().as_str()) {
            Ok(admission(route_key, symbol))
        } else {
            Err(SymbolPropertiesRequestError::Unavailable(format!(
                "`{route_key}` has no open trade lease at the gatewayhub on this node, so {venue} \
                 cannot be asked about `{symbol}`"
            )))
        }
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(100.0))
    }
}

impl AccountReadiness for Leases {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

/// The journal of an account cycled `active` off and on: the stopped PRIMARY's tombstone first (still
/// listing the symbol it had admitted), then the engine that replaced it, which admitted the same one.
fn cycled_journal() -> Vec<vike_execution::EngineSnapshot> {
    let mut tombstone = restored();
    (tombstone.route_key, tombstone.stand_in) =
        (Some(vike_execution::testing::account_key("bybit")), true);
    vec![tombstone, restored()]
}

/// **The retired engine is skipped quietly; the engine beside it is re-admitted as before.** The tombstone
/// holds an admitted symbol and no lease exists for its key, yet it is no target: not asked, not told, no
/// failure to retry, nothing above `info` (one line), while the running engine's symbol is sent.
#[test]
fn a_stopped_engines_tombstone_is_not_asked_not_told_and_not_an_error() {
    let facts = Leases::of(&["bybit"]);
    let mut sent = Vec::new();
    let ((wanted, (done, left)), events) = vike_log::capture::captured(|| {
        let wanted = targets(&cycled_journal());
        let pass = readmit_and_price(&wanted, &facts, &ReadmitPace::default(), |c| sent.push(c));
        (wanted, pass)
    });
    assert_eq!(wanted, vec![target("bybit", "ETHUSDT")], "only the running engine is a target");
    assert_eq!((done.sent, done.failed.len(), left.len()), (1, 0, 0), "{done:?} {left:?}");
    assert!(
        matches!(&sent[..], [Command::AdmitSymbol(a)] if a.route_key == vike_execution::testing::account_key("bybit"))
    );
    assert_eq!(*facts.asked.lock().unwrap(), ["bybit"], "the tombstone's key is never asked");
    assert!(at(&events, Level::ERROR).is_empty(), "{events:?}");
    assert!(at(&events, Level::WARN).is_empty(), "{events:?}");
    let said = at(&events, Level::INFO);
    assert_eq!(said.len(), 1, "one line for the tombstone: {events:?}");
    assert!(said[0].message.contains("bybit#stopped"), "{:?}", said[0].message);
}

/// **A running engine whose lease is missing is still an error, said as before, and still retried**:
/// the boot's own line per symbol, `say_missed`, then a line per symbol per retry round and the closing
/// "STILL not re-admitted". The quiet above is for the tombstone's key alone.
#[test]
fn a_running_engine_without_a_lease_still_errors_and_is_retried() {
    let facts = Leases::of(&[]);
    let ((done, left_at_boot), boot) = vike_log::capture::captured(|| {
        readmit_and_price(&targets(&[restored()]), &facts, &ReadmitPace::default(), |_| {})
    });
    assert_eq!((done.sent, done.failed.len()), (0, 1), "{done:?}");
    assert_eq!(left_at_boot, vec![missed("ETHUSDT", false, 0)]);
    let errors = at(&boot, Level::ERROR);
    assert_eq!(errors.len(), 1, "{boot:?}");
    assert!(
        errors[0].message.contains("could not refresh `ETHUSDT` in `bybit`'s engine")
            && errors[0].message.contains("no open trade lease"),
        "{:?}",
        errors[0].message
    );

    let (left, retry) = vike_log::capture::captured(|| {
        say_missed(&left_at_boot);
        retry_missed(
            left_at_boot.clone(),
            &[Duration::ZERO; 2],
            far(),
            |_| true,
            |round| Some(retry_round(round, &facts, |_| {})),
        )
    });
    assert_eq!(left, left_at_boot, "no lease appeared: still missing after every round");
    let said =
        |what: &str| at(&retry, Level::ERROR).iter().filter(|e| e.message.contains(what)).count();
    assert_eq!(said("these symbols were NOT re-admitted"), 1, "{retry:?}");
    assert_eq!(said("boot retry: could not refresh"), 2, "one line per retry round: {retry:?}");
    assert_eq!(said("STILL not re-admitted"), 1, "{retry:?}");
    assert_eq!(facts.asked.lock().unwrap().len(), 3, "the boot's ask and one per round");
}

/// A journal before format 40 told the tombstone apart by its suffix (`EngineSnapshot::read_route_word` still reads
/// it so), which is safe only because no running engine can carry it: an account label is `[A-Z0-9]+`, so neither
/// `venue#stopped` nor `venue#LABEL#stopped` names an account.
#[test]
fn no_running_engines_route_key_can_end_in_the_retired_suffix() {
    use vike_model::accounts::account_keys::AccountRef;
    for key in ["bybit#stopped", "bybit#ALT#stopped"] {
        assert!(key.ends_with(RETIRED_ROUTE_KEY_SUFFIX), "{key}");
        assert!(AccountRef::from_word(key).is_err(), "{key} names an account");
    }
    for key in ["bybit", "bybit#ALT", "bybit#STOPPED"] {
        assert!(!key.ends_with(RETIRED_ROUTE_KEY_SUFFIX), "{key} is a real account's key");
        assert!(AccountRef::from_word(key).is_ok(), "{key}");
    }
}

/// **The tombstone is the one the REAL core writes** (`vike_core`'s `CoreThread::write_snap`): a core that
/// stops its primary and appends a new engine under the same key journals the stopped one as a stand-in,
/// its word `<key>#stopped` (`EngineSnapshot::route_word`), the boot restore hands that snapshot back, and
/// [`targets`] finds nothing to re-admit in it though it lists an admitted symbol. If the core ever
/// tombstones under a different shape, this fails here instead of the boot going back to seven error
/// lines.
#[test]
fn the_real_cores_tombstone_of_a_replaced_primary_is_no_target() {
    use vike_core::replay::restore_for_boot;
    use vike_core::{CoreConfig, JournalConfig, spawn_core_multi};
    use vike_journal::JournalFileConfig;

    let engine = || {
        Engine::new(
            Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            RecordingClient::<vike_order_sessions::OrderSessions>::default(),
            Venue::Bybit,
            "BTCUSDT",
        )
    };
    let dir = tempfile::tempdir().expect("a journal dir");
    let journal = JournalConfig {
        dir: dir.path().join("journal"),
        file: JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 },
        snapshot_every: 1_000,
    };
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    // The primary has admitted ETHUSDT (as `restored()` does), then its account is stopped and started again.
    let mut primary = engine();
    primary.admit_symbol(&admission(vike_execution::testing::account_key("bybit"), "ETHUSDT"));
    let handle = spawn_core_multi(
        primary,
        Vec::new(),
        CoreConfig {
            seed_cash: 1_000.0,
            journal: Some(journal.clone()),
            journal_fence_waits_out_stalls: true, // a CI journal stall is not this test's subject
            ..CoreConfig::default()
        },
    );
    let events = handle.event_sender();
    events
        .stop_account_engine(vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                "bybit",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: None,
            reason: "account inactive".into(),
            block: Some(vike_model::ArmingBlock::AccountInactive),
            refusal_id: None,
        })
        .expect("the core takes the stop");
    wait("the stop", &|| {
        !vike_execution::testing::said_notes_in(
            &handle.snapshot(),
            &[
                vike_core::NoteCoreAccountId::Stopped,
                vike_core::NoteCoreAccountId::StoppedReconcileDropped,
            ]
            .map(|id| id.word()),
        )
        .is_empty()
    });
    events.add_account_engine(500.0, engine()).expect("the core takes the new engine");
    wait("the new engine", &|| handle.snapshot().portfolio.venues.len() == 2);
    handle.shutdown_and_join();

    let scratch = tempfile::tempdir().expect("restore scratch");
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal),
        scratch.path(),
        vike_model::now_ms(),
        &[],
    )
    .expect("the journal reads");
    let tombstone = format!("bybit{RETIRED_ROUTE_KEY_SUFFIX}");
    let held: Vec<&vike_execution::EngineSnapshot> = restore
        .restored_engines()
        .iter()
        .filter(|s| s.route_word().as_deref() == Some(tombstone.as_str()))
        .collect();
    assert_eq!(held.len(), 1, "the journal holds the stopped primary as `{tombstone}`");
    assert_eq!(held[0].extra_symbols, ["ETHUSDT"], "and it still lists the admitted symbol");
    assert!(targets(restore.restored_engines()).is_empty(), "nothing to re-admit in a tombstone");
}
