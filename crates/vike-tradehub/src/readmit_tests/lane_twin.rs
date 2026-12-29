//! The binance lane twin (`binance#PERP`, mounted on `BTCUSDT.P`): its price lane is opened at the boot,
//! and what it admitted on demand is re-admitted into IT and not into the spot engine

use super::*;

fn running(keys: &[&str]) -> HashSet<vike_model::accounts::account_keys::AccountRef> {
    keys.iter().map(|key| vike_execution::testing::account_key(key)).collect()
}

fn twin_target() -> ReadmitTarget {
    ReadmitTarget {
        route_key: vike_execution::testing::account_key("binance#PERP"),
        symbol: "BTCUSDT.P".into(),
        flat: false,
    }
}

/// **A derived twin that came up is priced once at the boot**: it is the only target, it is announced as ONE
/// `pricing binance 1/1` step on the real `starting` reporter, and its lane is opened once, on a short-lived
/// thread of its own.
#[test]
fn a_running_derived_twin_is_announced_and_warmed_once() {
    let wanted = twin_targets(&account_three(Some(5.0)), &running(&["binance", "binance#PERP"]));
    assert_eq!(wanted, vec![twin_target()]);

    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = std::sync::Arc::clone(&lines);
    let progress = crate::server::starting::StartProgress::new()
        .with_reporter(move |text| sink.lock().unwrap().push(text.to_string()));
    let report = |text: &str| progress.phase(text);
    let pace = ReadmitPace::new(Duration::from_secs(3600), &report);

    let (tx, rx) = std::sync::mpsc::channel::<(ReadmitTarget, Option<String>)>();
    let tx = std::sync::Mutex::new(tx);
    let handles = warm_twins(&wanted, &pace, move |t| {
        let thread = std::thread::current().name().map(str::to_string);
        tx.lock().unwrap().send((t.clone(), thread)).unwrap();
    });
    assert_eq!(handles.len(), 1);
    for handle in handles {
        handle.join().expect("the warm-up ends quietly");
    }
    assert_eq!(
        rx.try_iter().collect::<Vec<_>>(),
        [(twin_target(), Some("twin-price-warm".to_string()))],
        "one warm-up, on the twin's own symbol"
    );
    assert_eq!(*lines.lock().unwrap(), ["pricing binance 1/1"]);
}

/// **Nothing is priced for a spot-only account**: an account that states no leverage derives no twin, a twin
/// whose engine did not come up has no lease to price over, an unread table derives nothing and a real account
/// that merely spells `PERP` is not the twin. And a boot with no twin starts no thread.
#[test]
fn a_spot_only_account_and_a_twin_that_did_not_start_have_nothing_to_warm() {
    let both = running(&["binance", "binance#PERP"]);
    assert!(twin_targets(&account_three(None), &both).is_empty(), "no leverage stated: no twin");
    assert!(
        twin_targets(&account_three(Some(5.0)), &running(&["binance"])).is_empty(),
        "derived, but its engine did not come up"
    );
    assert!(twin_targets(&AccountDirectory::unread(), &both).is_empty(), "an unread table");
    let perp = AccountLabel::parse("PERP").expect("a legal label");
    let real = vike_tradehub_core::AdapterPolicy::default()
        .with_account("binance", &AccountLabel::Default, vike_model::AccountTier::Demo)
        .with_account("binance", &perp, vike_model::AccountTier::Demo)
        .accounts;
    assert!(twin_targets(&real, &both).is_empty(), "a real PERP account is not a derived twin");

    let none = warm_twins(&[], &ReadmitPace::default(), |_| panic!("no twin, no warm-up"));
    assert!(none.is_empty());
}

/// **A warm-up that never returns holds nothing**: `warm_twins` has returned while the warm-up is still
/// parked inside its closure, so a lease or a datahub that never answers cannot hold `ready`.
#[test]
fn a_warm_up_that_never_returns_holds_nothing() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;

    let (entered_tx, entered_rx) = channel::<()>();
    let (release_tx, release_rx) = channel::<()>();
    let (entered_tx, release_rx) = (Mutex::new(entered_tx), Mutex::new(release_rx));
    let finished = std::sync::Arc::new(AtomicBool::new(false));
    let done = std::sync::Arc::clone(&finished);
    let handles = warm_twins(&[twin_target()], &ReadmitPace::default(), move |_| {
        entered_tx.lock().unwrap().send(()).unwrap();
        // Parked until the test lets go (bounded, so a failed assertion cannot hang the run).
        let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(30));
        done.store(true, SeqCst);
    });
    entered_rx.recv_timeout(Duration::from_secs(10)).expect("the warm-up started");
    assert!(!finished.load(SeqCst), "the boot is past the step while the warm-up still runs");
    release_tx.send(()).unwrap();
    for handle in handles {
        handle.join().expect("the warm-up ends quietly");
    }
    assert!(finished.load(SeqCst));
}

/// **A warm-up that fails is a warning and nothing more**: the production closure (`TradeLeaseRegistry::warm_price`)
/// over a registry that has no price feed for the venue cannot open the lane; the thread ends without a
/// panic, and the door's own ask at the first order stands.
#[test]
fn a_warm_up_that_fails_is_a_warning_and_the_boot_goes_on() {
    let facts = std::sync::Arc::new(
        crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry::default(),
    );
    let handles = warm_twins(&[twin_target()], &ReadmitPace::default(), {
        let facts = std::sync::Arc::clone(&facts);
        move |t: &ReadmitTarget| facts.warm_price(t.route_key, &t.symbol)
    });
    for handle in handles {
        handle.join().expect("a failed warm-up ends its thread quietly");
    }
}

/// **A `.P` symbol the twin admitted on demand is re-admitted into the TWIN.** The REAL core journals a spot
/// engine that admitted `ETHUSDT` and the twin `binance#PERP` that admitted `ETHUSDT.P`; the boot restore
/// hands both snapshots back, [`targets`] keys each by its own route key, and the pass looks the symbol up,
/// sends its `AdmitSymbol` and subscribes its price under `binance#PERP`, never under the spot key.
#[test]
fn a_perp_symbol_the_twin_admitted_is_readmitted_under_the_twins_route_key() {
    use vike_core::replay::restore_for_boot;
    use vike_core::{CoreConfig, JournalConfig, spawn_core_multi};
    use vike_journal::JournalFileConfig;

    let engine = |route_key: &str, mounted: &str, admitted: &str| {
        let mut engine = Engine::new(
            Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            RecordingClient::<vike_order_sessions::OrderSessions>::default(),
            Venue::Binance,
            mounted,
        );
        let key = vike_execution::testing::account_key(route_key);
        engine.route_key = key;
        engine.admit_symbol(&admission(key, admitted));
        engine
    };
    let dir = tempfile::tempdir().expect("a journal dir");
    let journal = JournalConfig {
        dir: dir.path().join("journal"),
        file: JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 },
        snapshot_every: 1_000,
    };
    let handle = spawn_core_multi(
        engine("binance", "BTCUSDT", "ETHUSDT"),
        vec![(500.0, engine("binance#PERP", "BTCUSDT.P", "ETHUSDT.P"))],
        CoreConfig {
            seed_cash: 1_000.0,
            journal: Some(journal.clone()),
            journal_fence_waits_out_stalls: true, // a CI journal stall is not this test's subject
            ..CoreConfig::default()
        },
    );
    handle.shutdown_and_join();

    let scratch = tempfile::tempdir().expect("restore scratch");
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal),
        scratch.path(),
        vike_model::now_ms(),
        &[],
    )
    .expect("the journal reads");
    let on_binance = |route_key: &str, symbol: &str| ReadmitTarget {
        route_key: vike_execution::testing::account_key(route_key),
        symbol: symbol.into(),
        flat: true,
    };
    let mut wanted = targets(restore.restored_engines());
    wanted.sort_by_key(|t| t.route_key);
    assert_eq!(
        wanted,
        vec![on_binance("binance", "ETHUSDT"), on_binance("binance#PERP", "ETHUSDT.P")]
    );

    let facts = Asked::default();
    let mut sent = Vec::new();
    let (done, missed) =
        readmit_and_price(&wanted, &facts, &ReadmitPace::default(), |c| sent.push(c));
    assert_eq!((done.sent, missed.len()), (2, 0), "{:?}", done.failed);
    let twin = ("binance#PERP".to_string(), "ETHUSDT.P".to_string());
    let spot_by_mistake = ("binance".to_string(), "ETHUSDT.P".to_string());
    let landed: Vec<(String, String)> = sent
        .iter()
        .map(|command| {
            let Command::AdmitSymbol(a) = command else { unreachable!() };
            (a.route_key.word(), a.symbol.clone())
        })
        .collect();
    for seen in [&landed, &*facts.looked.lock().unwrap(), &*facts.priced.lock().unwrap()] {
        assert!(seen.contains(&twin), "{seen:?}");
        assert!(!seen.contains(&spot_by_mistake), "never into the spot engine: {seen:?}");
    }
}
