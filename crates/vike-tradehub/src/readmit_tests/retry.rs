//! a transient miss at boot heals without a restart

use super::*;
use vike_order_sessions::OrderSessions;

/// A lease that stalls its first `look_misses` facts looks and refuses its first `price_misses` price
/// asks (a gatewayhub that was slow once), then answers; it records what it was told and priced, and
/// keeps the engine generation the test moves (`stop`/`start` of the account's engine).
#[derive(Default)]
struct Stalls {
    look_misses: AtomicUsize,
    price_misses: AtomicUsize,
    /// The first `commit_misses` calls of `tell_daemon` fail (a stalled commit); `commits` counts them all.
    commit_misses: AtomicUsize,
    commits: AtomicUsize,
    generation: AtomicUsize,
    /// A start or stop of the engine that lands while the look is in flight.
    bump_during_look: std::sync::atomic::AtomicBool,
    told: std::sync::Mutex<Vec<String>>,
    priced: std::sync::Mutex<Vec<String>>,
}

fn spend(counter: &AtomicUsize) -> bool {
    counter.load(SeqCst) > 0 && counter.fetch_sub(1, SeqCst) > 0
}

impl SymbolAdmitter for Stalls {
    fn admission(
        &self,
        rk: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        if self.bump_during_look.load(SeqCst) {
            self.generation.fetch_add(1, SeqCst);
        }
        if spend(&self.look_misses) {
            Err(SymbolPropertiesRequestError::Unavailable(format!(
                "gatewayhub: no answer within 60s for `{symbol}` of {rk}"
            )))
        } else {
            Ok(admission(rk, symbol))
        }
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        if spend(&self.price_misses) {
            return Err("boot: the lease did not answer".into());
        }
        self.priced.lock().unwrap().push(symbol.to_string());
        Ok(Some(100.0))
    }
    fn admitted(&self, _: vike_model::accounts::account_keys::AccountRef, symbol: &str) {
        self.told.lock().unwrap().push(symbol.to_string());
    }
    fn tell_daemon(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Result<(), String> {
        self.commits.fetch_add(1, SeqCst);
        if spend(&self.commit_misses) {
            Err("gatewayhub: the commit did not answer".into())
        } else {
            Ok(())
        }
    }
}

impl AccountReadiness for Stalls {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        self.generation.load(SeqCst) as u64
    }
}

/// **A stalled look at boot is retried, and the restored symbol is neither dropped nor left untold.**
/// The boot's pass misses ETHUSDT (its restored resting order is HELD by the core's restore planner
/// while the daemon was not told the symbol); the engine keeps the admission and the grid the journal
/// restored, and the retry, at the runtime bound, sends the `AdmitSymbol`, tells the daemon and opens
/// the price pump: nothing waits for a restart.
#[test]
fn a_stalled_look_at_boot_is_retried_and_the_symbol_is_admitted_told_and_priced() {
    let snap = restored();
    let mut rebuilt = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    rebuilt.restore_runtime_state(&snap);
    let facts = Stalls { look_misses: AtomicUsize::new(1), ..Stalls::default() };
    let mut sent = Vec::new();

    let (done, left_at_boot) = readmit_and_price(
        &targets(std::slice::from_ref(&snap)),
        &facts,
        &ReadmitPace::default(),
        |c| {
            sent.push(c);
        },
    );
    assert_eq!(done.sent, 0);
    assert_eq!(left_at_boot, vec![missed("ETHUSDT", false, 0)]);
    assert!(
        sent.is_empty() && facts.told.lock().unwrap().is_empty(),
        "nothing admitted, nothing told"
    );
    assert!(
        rebuilt.accepts_symbol_key("ETHUSDT".into()),
        "the restored admission stays while the symbol is missed"
    );

    let mut waits = Vec::new();
    let left = retry_missed(
        left_at_boot,
        &[Duration::from_secs(5), Duration::from_secs(15)],
        far(),
        |pause| {
            waits.push(pause);
            true
        },
        |round| Some(retry_round(round, &facts, |c| sent.push(c))),
    );
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(waits, [Duration::from_secs(5)], "healed on the first retry, no more asked");
    assert!(matches!(&sent[..], [Command::AdmitSymbol(a)] if a.symbol == "ETHUSDT"));
    assert_eq!(*facts.told.lock().unwrap(), ["ETHUSDT"], "the daemon was told");
    assert_eq!(*facts.priced.lock().unwrap(), ["ETHUSDT"], "the pump was opened");
}

/// An admitted symbol whose price feed failed is missing as well, and the retry sends NO second
/// `AdmitSymbol`; but it RE-COMMITS to the daemon (a stalled commit is exactly how the price failed),
/// and the symbol counts as healed only once the commit took AND the price came: a probe lookup alone
/// would have left the reconcile client untold and the restored orders HELD, with nothing said.
#[test]
fn an_admitted_symbol_with_no_price_feed_is_retried_for_its_commit_and_its_price_alone() {
    let facts = Stalls {
        price_misses: AtomicUsize::new(1),
        commit_misses: AtomicUsize::new(1),
        ..Stalls::default()
    };
    let wanted = [target("bybit", "ETHUSDT")];
    let mut sent = Vec::new();
    let (done, left_at_boot) =
        readmit_and_price(&wanted, &facts, &ReadmitPace::default(), |c| sent.push(c));
    assert_eq!((done.sent, left_at_boot.clone()), (1, vec![missed("ETHUSDT", true, 0)]));
    assert_eq!(facts.commits.load(SeqCst), 0, "the boot's commit is `admitted`'s, swallowed");

    let round_one = retry_round(&left_at_boot, &facts, |c| sent.push(c));
    assert_eq!(round_one, left_at_boot, "the commit stalled again: still missing, still HELD");
    assert_eq!(facts.commits.load(SeqCst), 1, "the retry commits again");
    assert!(facts.priced.lock().unwrap().is_empty(), "no price counted before the commit took");

    let round_two = retry_round(&round_one, &facts, |c| sent.push(c));
    assert!(round_two.is_empty(), "{round_two:?}");
    assert_eq!(facts.commits.load(SeqCst), 2);
    assert_eq!(*facts.priced.lock().unwrap(), ["ETHUSDT"]);
    assert_eq!(sent.len(), 1, "the boot's admission is the only one: the retry sends none");
}

/// The retry is bounded: it asks once per pause, gives up with what is still missing, and ends at once
/// when the process is stopping, the facts source is gone, or the schedule's deadline has passed.
#[test]
fn the_retry_is_bounded_and_ends_with_the_process() {
    let pauses = [Duration::ZERO; 3];
    let missing = vec![missed("ETHUSDT", false, 0)];

    let mut asked = 0;
    let left = retry_missed(
        missing.clone(),
        &pauses,
        far(),
        |_| true,
        |round| {
            asked += 1;
            Some(round.to_vec())
        },
    );
    assert_eq!((asked, left), (3, missing.clone()), "one ask per pause, then it gives up");

    let mut asked = 0;
    let left = retry_missed(
        missing.clone(),
        &pauses,
        far(),
        |_| false,
        |_| {
            asked += 1;
            None
        },
    );
    assert_eq!((asked, left), (0, missing.clone()), "a stopping process asks nothing");

    let left = retry_missed(missing.clone(), &pauses, far(), |_| true, |_| None);
    assert_eq!(left, missing, "a gone facts source ends it");

    let past = Instant::now();
    let left = retry_missed(missing.clone(), &pauses, past, |_| true, |_| panic!("past deadline"));
    assert_eq!(left, missing, "the deadline ends the schedule");
    assert!(
        retry_missed(Vec::new(), &pauses, far(), |_| panic!("nothing to wait for"), |_| None)
            .is_empty()
    );
}

/// **A retry that fires after the account's engine was stopped, or stopped and started anew, touches
/// nothing**: no `AdmitSymbol` (the new engine, a paper one or a live one without a ceiling, would take a
/// symbol nobody asked it for, past the door's gates), nobody told (no `admitted` entry to leak a
/// pump), no price subscription. Both the look-first and the price-only shapes.
#[test]
fn a_retry_after_the_engine_changed_sends_nothing_tells_nothing_and_opens_no_pump() {
    for (told, bumps) in [(false, 1), (false, 2), (true, 1), (true, 2)] {
        let facts = Stalls::default();
        let work = [missed("ETHUSDT", told, 0)];
        facts.generation.fetch_add(bumps, SeqCst); // stop (1), then start anew (2)
        let mut sent = Vec::new();
        let left = retry_round(&work, &facts, |c| sent.push(c));
        assert!(left.is_empty(), "the symbol is dropped, not retried: {left:?}");
        assert!(sent.is_empty(), "told={told} bumps={bumps}: nothing sent");
        assert!(facts.told.lock().unwrap().is_empty(), "nobody told");
        assert!(facts.priced.lock().unwrap().is_empty(), "no pump");
    }
}

/// The engine changes while the look is in flight (the check immediately before the send): the look's
/// answer is thrown away.
#[test]
fn an_engine_change_during_the_look_cancels_the_send() {
    let facts = Stalls { bump_during_look: true.into(), ..Stalls::default() };
    let mut sent = Vec::new();
    let left = retry_round(&[missed("ETHUSDT", false, 0)], &facts, |c| sent.push(c));
    assert!(left.is_empty() && sent.is_empty());
    assert!(facts.told.lock().unwrap().is_empty() && facts.priced.lock().unwrap().is_empty());
}

/// A `drive` round that finds the symbol still missing, notes whether it was asked LOUD in `asked`, and
/// raises `stop` once `stop_at` rounds have run (the tail has no end of its own, so a test ends it).
fn still_missing<'a>(
    asked: &'a std::cell::RefCell<Vec<bool>>,
    stop: &'a std::sync::atomic::AtomicBool,
    stop_at: usize,
) -> impl FnMut(
    &crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry,
    &[ReadmitMiss],
    bool,
) -> (Vec<ReadmitMiss>, Option<String>)
+ 'a {
    move |_, round, loud| {
        asked.borrow_mut().push(loud);
        if asked.borrow().len() >= stop_at {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        (round.to_vec(), None)
    }
}

/// **The retry loop runs no round when the process is stopping or the registry is gone** (`drive`, the
/// thread's body, driven here on the test thread: no spawn, no race). The rounds are COUNTED, so a loop
/// that ignored the stop flag or the `Weak` would fail: with the registry alive and the flag down, the
/// same call runs a round per pause, the three fast ones LOUD and then the slow tail's, QUIET, until the
/// test raises the flag (the tail has no end of its own).
#[test]
fn the_retry_loop_runs_no_round_when_stopping_or_when_the_registry_is_gone() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let pauses = [Duration::ZERO; 3];
    let work = || vec![missed("ETHUSDT", false, 0)];
    let asked = std::cell::RefCell::new(Vec::new());

    let facts = Arc::new(TradeLeaseRegistry::default());
    let stop = AtomicBool::new(false);
    let left = drive(
        work(),
        &Arc::downgrade(&facts),
        &stop,
        &pauses,
        Duration::ZERO,
        far(),
        still_missing(&asked, &stop, 5),
    );
    assert_eq!(left, work());
    assert_eq!(
        *asked.borrow(),
        [true, true, true, false, false],
        "control: a live registry and a quiet process run every fast round loud, then the tail's \
         rounds quiet, until the flag goes up"
    );

    asked.borrow_mut().clear();
    let stop = AtomicBool::new(true);
    let left = drive(
        work(),
        &Arc::downgrade(&facts),
        &stop,
        &pauses,
        Duration::ZERO,
        far(),
        still_missing(&asked, &stop, usize::MAX),
    );
    assert_eq!((asked.borrow().len(), left), (0, work()), "the stop flag is up: not one round");

    let gone = Arc::new(TradeLeaseRegistry::default());
    let weak = Arc::downgrade(&gone);
    drop(gone);
    // A tail pause of an hour: a loop that waited it out before noticing the dropped registry would still
    // be in that wait when the helper thread raises the flag, thirty seconds on (and `drive` then ends on it): far
    // enough past the bound below that a loaded box's pace cannot carry the right loop across it.
    let (stop, done) = (AtomicBool::new(false), AtomicBool::new(false));
    let (left, took) = std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..600 {
                if done.load(Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            stop.store(true, Relaxed);
        });
        let began = Instant::now();
        let left = drive(
            work(),
            &weak,
            &stop,
            &pauses,
            Duration::from_secs(3600),
            far(),
            still_missing(&asked, &stop, usize::MAX),
        );
        let took = began.elapsed();
        done.store(true, Relaxed);
        (left, took)
    });
    assert_eq!((asked.borrow().len(), left), (0, work()), "the registry is dropped: not one round");
    assert!(
        took < Duration::from_secs(10),
        "a dropped registry ends it at once, not after the tail's pause: {took:?}"
    );
}

/// **The slow tail** (`retry_tail`), driven with a fake wait that records the pauses it was asked for (the
/// clock: 14 pauses of ten minutes is two hours twenty of simulated time, in no real time) and a fake
/// attempt that counts rounds. The symbol stays missing for 13 rounds (a closed market) and heals on the
/// 14th: every round was asked after the SLOW pause, the log has NO error (the one ERROR belongs to the end
/// of the fast schedule), exactly one WARN per hour of rounds (the 6th and the 12th) naming the symbol and
/// the reason, and the heal's own line.
#[test]
fn the_slow_tail_asks_every_ten_minutes_says_one_warn_an_hour_and_stops_when_healed() {
    let mut waits = Vec::new();
    let mut asked = 0;
    let (left, events) = vike_log::capture::captured(|| {
        retry_tail(
            vec![missed("ETHUSDT", false, 0)],
            TAIL_PAUSE,
            |pause| {
                waits.push(pause);
                true
            },
            |round| {
                asked += 1;
                Some(if asked < 14 {
                    (round.to_vec(), Some("the market is closed".to_string()))
                } else {
                    (Vec::new(), None)
                })
            },
        )
    });
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(
        waits, [TAIL_PAUSE; 14],
        "one slow wait before each of the 14 rounds, none after the heal"
    );
    assert!(waits.iter().sum::<Duration>() >= Duration::from_secs(2 * 3600), "simulated two hours");
    assert!(at(&events, Level::ERROR).is_empty(), "a quiet tail: {events:?}");
    let warns = at(&events, Level::WARN);
    let hourly: Vec<_> =
        warns.iter().filter(|e| e.message.contains("still not re-admitted after")).collect();
    assert_eq!(hourly.len(), 2, "at most one line an hour (rounds 6 and 12): {events:?}");
    assert!(
        hourly[0].message.contains("after 6 slow retries")
            && hourly[1].message.contains("after 12 slow retries")
            && hourly.iter().all(|e| e.message.contains("bybit ETHUSDT")
                && e.message.contains("the market is closed")),
        "{hourly:?}"
    );
    assert_eq!(
        warns
            .iter()
            .filter(|e| e.message.contains("re-admitted symbols the boot had missed"))
            .count(),
        1,
        "the heal is said once: {events:?}"
    );
}

/// The tail ends with the process, with the facts source and with the work: a stop in its wait, an attempt
/// that answers `None` (the registry is gone) and nothing missing at the start each end it without another
/// round, and it returns what was left.
#[test]
fn the_slow_tail_ends_on_stop_on_a_gone_registry_and_when_nothing_is_missing() {
    let missing = vec![missed("ETHUSDT", false, 0)];

    let (mut waits, mut asked) = (0, 0);
    let left = retry_tail(
        missing.clone(),
        TAIL_PAUSE,
        |_| {
            waits += 1;
            waits <= 3 // the process stops during the fourth wait
        },
        |round| {
            asked += 1;
            Some((round.to_vec(), None))
        },
    );
    assert_eq!((waits, asked, left), (4, 3, missing.clone()), "a stop in the wait ends it");

    let mut asked = 0;
    let left = retry_tail(
        missing.clone(),
        TAIL_PAUSE,
        |_| true,
        |_| {
            asked += 1;
            None
        },
    );
    assert_eq!((asked, left), (1, missing), "a gone facts source ends it");

    assert!(
        retry_tail(
            Vec::new(),
            TAIL_PAUSE,
            |_| panic!("nothing to wait for"),
            |_| panic!("no round")
        )
        .is_empty()
    );
}

/// **The drive carries the one ERROR through to the tail and keeps the tail quiet**: two fast rounds, then
/// six tail rounds with the test's stop going up in the sixth. Exactly one ERROR in the whole run ("STILL not
/// re-admitted", at the end of the fast schedule), one hourly WARN after the sixth slow round, and the
/// rounds' own per-symbol lines are the round function's business (a quiet round says them at debug).
#[test]
fn the_drive_says_one_error_at_the_end_of_the_fast_schedule_and_one_warn_after_six_tail_rounds() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let facts = Arc::new(TradeLeaseRegistry::default());
    let stop = AtomicBool::new(false);
    let mut rounds = 0;
    let (left, events) = vike_log::capture::captured(|| {
        drive(
            vec![missed("ETHUSDT", false, 0)],
            &Arc::downgrade(&facts),
            &stop,
            &[Duration::ZERO; 2],
            Duration::ZERO,
            far(),
            |_, round, _| {
                rounds += 1;
                if rounds == 8 {
                    stop.store(true, Relaxed);
                }
                (round.to_vec(), Some("no price yet".to_string()))
            },
        )
    });
    assert_eq!((rounds, left), (8, vec![missed("ETHUSDT", false, 0)]));
    let said = |level: Level, what: &str| {
        at(&events, level).iter().filter(|e| e.message.contains(what)).count()
    };
    assert_eq!(at(&events, Level::ERROR).len(), 1, "{events:?}");
    assert_eq!(said(Level::ERROR, "STILL not re-admitted"), 1, "{events:?}");
    assert_eq!(said(Level::WARN, "still not re-admitted after 6 slow retries"), 1, "{events:?}");
    assert_eq!(at(&events, Level::WARN).len(), 1, "{events:?}");
}

/// **The real thread outlives the fast schedule and ends promptly on the process's stop.** `spawn_retry` on
/// the real registry with no lease for the symbol: it stays missing through the one fast round, and the
/// thread must still be there afterwards, in the tail's ten-minute wait (before the tail it had returned and
/// said "STILL not re-admitted" for good); raising the stop flag ends it within the wait's 250 ms slice and it
/// hands back what is still missing.
#[test]
fn the_retry_thread_outlives_the_fast_schedule_and_ends_promptly_on_stop() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let facts = Arc::new(TradeLeaseRegistry::default());
    let stop = Arc::new(AtomicBool::new(false));
    let handle = spawn_retry(
        vec![missed("ETHUSDT", false, 0)],
        &facts,
        Arc::clone(&stop),
        vec![Duration::ZERO],
        |_| {},
    )
    .expect("spawn");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!handle.is_finished(), "the tail keeps the thread alive after the fast round");
    let began = Instant::now();
    stop.store(true, Relaxed);
    let left = handle.join().expect("the thread");
    assert_eq!(left, vec![missed("ETHUSDT", false, 0)], "nothing healed: no lease exists");
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "ended on the stop flag: {:?}",
        began.elapsed()
    );
}

/// **The thread** (`spawn_retry`) on the REAL registry: an account whose engine was stopped before the
/// retry fired has its symbol dropped and nothing goes through the command door; the thread is joined.
#[test]
fn the_retry_thread_drops_a_symbol_whose_engine_generation_moved_and_sends_nothing() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    let (tx, rx) = std::sync::mpsc::channel::<Command>();
    let facts = Arc::new(TradeLeaseRegistry::default());
    facts.engine_stopped(vike_execution::testing::account_key("bybit"));
    let left = spawn_retry(
        vec![missed("ETHUSDT", false, 0)],
        &facts,
        Arc::new(AtomicBool::new(false)),
        vec![Duration::ZERO],
        move |c| drop(tx.send(c)),
    )
    .expect("spawn")
    .join()
    .expect("the thread");
    assert!(left.is_empty(), "{left:?}");
    assert!(rx.try_recv().is_err(), "nothing went through the command door");
}
