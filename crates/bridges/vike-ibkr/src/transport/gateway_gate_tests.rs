//! The rebuild schedule, the operator line and the connect turn, on a FAKE clock (`Instant` plus an offset: the
//! pure halves take `now`) and, for the turn, real threads over a short gap.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::*;

fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Both callers of the data lane: the yield and refusal rules hold for each.
const LANES: [DataDialLane; 2] = [DataDialLane::Lookup, DataDialLane::Redial];

/// What a refusal says only when the ceiling on answered lookups is what brought it about.
const CEILING_WORDS: &str = "lookups the gateway answered at once went uncounted";

/// A schedule armed at `t` (the loss), no jitter.
fn armed(t: Instant) -> Heal {
    let mut h = Heal::default();
    h.lost(t, t, 0);
    h
}

#[test]
fn an_unarmed_gate_lets_every_attempt_through() {
    let t = Instant::now();
    let mut h = Heal::default();
    assert!(!h.is_armed());
    for n in 0..20 {
        assert_eq!(h.permit(t + s(n)), Ok(()), "a rebuild after a daily logoff is not spaced");
    }
}

/// THE SCHEDULE: the first rebuild no sooner than 60 s after the loss, then 2 and 5 minutes (the cap).
#[test]
fn the_first_rebuild_waits_a_minute_and_the_waits_grow_to_the_cap() {
    let t = Instant::now();
    let mut h = armed(t);
    assert_eq!(h.permit(t), Err(GatewayGateRefusal::Spaced { left: s(60) }), "not at once");
    assert_eq!(h.permit(t + s(59)), Err(GatewayGateRefusal::Spaced { left: s(1) }));
    assert_eq!(h.permit(t + s(60)), Ok(()));
    let mut now = t + s(60);
    // Six attempts in all (60, 180, 480, 780, 1080, 1380 s after the loss).
    for wait in [120, 300, 300, 300, 300] {
        h.attempt_failed(now, false, 0);
        assert!(
            matches!(h.permit(now + s(wait - 1)), Err(GatewayGateRefusal::Spaced { .. })),
            "one second early, wait {wait}"
        );
        now += s(wait);
        assert_eq!(h.permit(now), Ok(()), "wait {wait}");
    }
    // The seventh would be on the schedule (another 300 s) but is the hour's seventh: the hard cap holds.
    h.attempt_failed(now, false, 0);
    assert_eq!(
        h.permit(now + s(300)),
        Err(GatewayGateRefusal::Capped { left: s(3600 + 60 - 1680) })
    );
}

#[test]
fn the_jitter_spreads_a_wait_by_a_tenth_at_most() {
    assert_eq!(Heal::wait_for(1, 0), s(60));
    assert_eq!(Heal::wait_for(1, 100), Duration::from_millis(66_000));
    assert_eq!(Heal::wait_for(1, -100), Duration::from_millis(54_000));
    assert_eq!(Heal::wait_for(1, 5_000), Duration::from_millis(66_000), "clamped");
    assert_eq!(Heal::wait_for(40, 0), s(300), "the cap");
}

/// The hard cap: six admitted attempts in an hour, whatever the schedule says (sessions that connect and
/// die again do not back the schedule off, the cap is what holds them).
#[test]
fn at_most_six_attempts_an_hour_whatever_the_schedule() {
    let t = Instant::now();
    let mut h = armed(t);
    let first = t + s(60);
    for i in 0..MAX_ATTEMPTS_PER_HOUR as u64 {
        assert_eq!(h.permit(first + s(i * 10)), Ok(()), "attempt {i}");
    }
    let seventh = first + s(60);
    assert_eq!(h.permit(seventh), Err(GatewayGateRefusal::Capped { left: s(3600 - 60) }));
    assert_eq!(h.permit(first + s(3600)), Ok(()), "the oldest left the hour");
}

#[test]
fn a_second_loss_inside_the_same_wait_is_the_same_outage() {
    let t = Instant::now();
    let mut h = armed(t);
    h.lost(t, t + s(5), 0);
    assert_eq!(h.failures(), 1, "two accounts on one gateway lose the link once");
    h.lost(t, t + s(61), 0);
    assert_eq!(h.failures(), 2, "a loss after the wait is a failed rebuild");
}

#[test]
fn only_a_timeout_arms_the_schedule_a_refusal_does_not() {
    let t = Instant::now();
    let mut h = Heal::default();
    h.attempt_failed(t, false, 0);
    assert!(!h.is_armed(), "a closed port is a restart, not a lost link");
    h.attempt_failed(t, true, 0);
    assert!(h.is_armed(), "a gateway that took the connection and never answered has no link");
    assert_eq!(h.failures(), 1);
    assert_eq!(h.permit(t + s(1)), Err(GatewayGateRefusal::Spaced { left: s(59) }));
}

#[test]
fn a_healthy_link_forgets_the_outage() {
    let t = Instant::now();
    let mut h = armed(t);
    h.attempt_failed(t + s(60), false, 0);
    h.healthy();
    assert!(!h.is_armed());
    assert_eq!(h.failures(), 0);
    assert_eq!(h.permit(t + s(61)), Ok(()));
}

/// THE OPERATOR LINE: loud, only after N failed rebuilds, never from the code restarting anything, and at
/// most once per 30 minutes.
#[test]
fn the_operator_is_asked_after_three_failures_and_at_most_every_half_hour() {
    let t = Instant::now();
    let mut h = armed(t);
    assert_eq!(h.operator_note(t), None, "a first loss alone is not the operator's yet");
    let mut now = t + s(60);
    h.attempt_failed(now, false, 0);
    assert_eq!(h.operator_note(now), None);
    now += s(120);
    h.attempt_failed(now, false, 0);
    assert_eq!(h.failures(), OPERATOR_AFTER_FAILURES);
    let said = h.operator_note(now).expect("three failures ask the operator");
    assert!(said.contains("IB Gateway has no link to IBKR for 3 min"), "{said}");
    assert!(said.contains("restart vike-ibkr-gateway (operator)"), "{said}");
    assert!(said.contains("never restarts the gateway itself"), "{said}");
    assert_eq!(h.operator_note(now + s(1)), None, "said once");
    assert_eq!(h.operator_note(now + OPERATOR_REPEAT - s(1)), None);
    let again = h.operator_note(now + OPERATOR_REPEAT).expect("said again after 30 minutes");
    assert!(again.contains("for 33 min"), "{again}");
    let mut quiet = Heal::default();
    assert_eq!(quiet.operator_note(now), None, "an unarmed gate has nothing to say");
}

#[test]
fn a_gateway_restart_is_a_port_that_closed_and_opened_again() {
    let mut w = PortWatch::default();
    assert!(!w.observe(true), "never closed");
    assert!(!w.observe(false));
    assert!(!w.observe(false));
    assert!(w.observe(true), "open again after two closed samples: the gateway restarted");
    assert!(!w.observe(true), "said once");
}

/// A single refused sample is a busy gateway, not a restart.
#[test]
fn one_closed_sample_is_not_a_restart() {
    let mut w = PortWatch::default();
    assert!(!w.observe(false));
    assert!(!w.observe(true), "closed once, then open: a blink");
    assert!(!w.observe(false));
    assert!(!w.observe(true), "the run of closed samples restarted from zero");
    assert!(!w.observe(false) && !w.observe(false));
    assert!(w.observe(true));
}

fn test_gate(gap_ms: u64) -> GatewayGate {
    GatewayGate::new("127.0.0.1:9", Duration::from_millis(gap_ms), false)
}

/// An armed gate dials NOTHING and says why, in words an operator reads in the not-running reason.
#[test]
fn an_armed_gate_refuses_an_execution_connect_without_dialling() {
    let gate = test_gate(10);
    assert!(gate.permit_execution().is_ok());
    let t = Instant::now();
    gate.heal().lost(t, t, 0);
    let Err(IbkrError::Connect(words)) = gate.permit_execution() else { panic!("armed: refused") };
    assert!(words.contains("link watchdog"), "{words}");
    assert!(words.contains("nothing was dialled"), "{words}");
    assert!(words.contains("allowed in"), "{words}");
}

/// The data lane is refused while the schedule is armed, dials nothing, and spends none of the exec's hourly attempts.
#[test]
fn an_armed_gate_refuses_a_data_connect_and_counts_no_attempt() {
    let gate = test_gate(10);
    assert!(gate.permit_data().is_ok(), "unarmed: the data lane dials");
    let t = Instant::now();
    gate.heal().lost(t, t, 0);
    for _ in 0..(MAX_ATTEMPTS_PER_HOUR + 2) {
        let Err(IbkrError::Connect(words)) = gate.permit_data() else { panic!("armed: refused") };
        assert!(
            words.contains("link watchdog") && words.contains("nothing was dialled"),
            "{words}"
        );
    }
    assert!(gate.heal().attempts.is_empty(), "a data refusal is not an exec attempt");
}

/// ONE DIAL AT A TIME, SPACED: four threads on one gateway never overlap, and each starts at least the gap after
/// the previous one ended.
#[test]
fn dials_on_one_gateway_never_overlap_and_are_spaced() {
    let gap = Duration::from_millis(40);
    let gate = Arc::new(test_gate(40));
    let spans = Arc::new(Mutex::new(Vec::<(Instant, Instant)>::new()));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let (gate, spans) = (Arc::clone(&gate), Arc::clone(&spans));
            thread::spawn(move || {
                let log = Arc::clone(&spans);
                let (done, timed_out) = gate.dial("step", s(5), move || {
                    let began = Instant::now();
                    thread::sleep(Duration::from_millis(30));
                    log.lock().unwrap().push((began, Instant::now()));
                    Ok(())
                });
                assert!(done.is_ok() && !timed_out);
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let mut spans = spans.lock().unwrap().clone();
    spans.sort();
    assert_eq!(spans.len(), 4);
    for pair in spans.windows(2) {
        assert!(pair[1].0 >= pair[0].1 + gap, "overlap or no gap: {pair:?}");
    }
}

#[test]
fn a_dial_that_fails_is_not_a_timeout() {
    let gate = test_gate(0);
    let (done, timed_out) =
        gate.dial::<()>("step", s(5), || Err(IbkrError::Connect("refused".into())));
    assert!(matches!(done, Err(IbkrError::Connect(_))));
    assert!(!timed_out, "the gateway answered, with a refusal");
}

/// An open the deadline abandoned still holds its client id until it returns: the NEXT dial on that gateway
/// waits for it (error 326 otherwise), and a timeout is flagged as one.
#[test]
fn the_next_dial_waits_for_an_abandoned_open_to_return() {
    // Deterministic: the abandoned open blocks on a channel the test controls, and the order of events is what is
    // asserted, never a wall-clock margin.
    let gate = Arc::new(test_gate(5));
    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let (release, released) = std::sync::mpsc::channel::<()>();
    let abandoned_log = Arc::clone(&events);
    let (done, timed_out) = gate.dial::<()>("slow", Duration::from_millis(50), move || {
        let _ = released.recv();
        abandoned_log.lock().unwrap().push("abandoned open returned");
        Ok(())
    });
    assert!(done.is_err() && timed_out, "the deadline won");
    assert_eq!(gate.settling_now(), 1, "the abandoned thread is still out");

    let next_log = Arc::clone(&events);
    let next_gate = Arc::clone(&gate);
    let next = thread::spawn(move || {
        next_gate.dial("next", s(30), move || {
            next_log.lock().unwrap().push("next dial ran");
            Ok(7)
        })
    });
    // The next dial must not run while the abandoned open is out. (This wait can only miss a bug, never invent one.)
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        *events.lock().unwrap(),
        Vec::<&str>::new(),
        "the next dial ran before the abandoned open returned"
    );

    release.send(()).unwrap();
    let (next, _) = next.join().unwrap();
    assert_eq!(next, Ok(7));
    assert_eq!(*events.lock().unwrap(), ["abandoned open returned", "next dial ran"]);
    // The dial returns when its result is RECEIVED; its worker lets go of the count a moment later.
    let deadline = Instant::now() + s(30);
    while gate.settling_now() != 0 {
        assert!(Instant::now() < deadline, "the count never went back to zero");
        thread::sleep(Duration::from_millis(5));
    }
}

// --- the data lane never delays the order lane ----------------------------------------------------------------

/// The data lane's backoff on a fake clock: a dial the deadline won spaces the next one 60 s, 2 and 5 min; an answer
/// clears it.
#[test]
fn a_data_dial_the_deadline_won_backs_the_next_off_and_an_answer_clears_it() {
    let t = Instant::now();
    let mut d = DataDials::default();
    assert_eq!(d.check(t, DataDialLane::Lookup), Ok(()));
    d.admit(t, DataDialLane::Lookup);
    d.timed_out(t, 0);
    assert_eq!(
        d.check(t + s(59), DataDialLane::Lookup),
        Err(GatewayGateRefusal::Spaced { left: s(1) })
    );
    assert_eq!(d.check(t + s(60), DataDialLane::Lookup), Ok(()));
    d.timed_out(t + s(60), 0);
    let early = d.check(t + s(179), DataDialLane::Redial);
    assert_eq!(
        early,
        Err(GatewayGateRefusal::Spaced { left: s(1) }),
        "the 2 minute wait, whichever lane asks"
    );
    d.timed_out(t + s(180), 0);
    assert_eq!(
        d.check(t + s(479), DataDialLane::Lookup),
        Err(GatewayGateRefusal::Spaced { left: s(1) }),
        "5 min"
    );
    d.timed_out(t + s(480), 0);
    let capped = d.check(t + s(779), DataDialLane::Lookup);
    assert_eq!(capped, Err(GatewayGateRefusal::Spaced { left: s(1) }), "the cap repeats");
    d.answered();
    assert_eq!(
        d.check(t + s(481), DataDialLane::Lookup),
        Ok(()),
        "an answered dial ends the backoff"
    );
}

/// The data lanes spend ONE hourly budget of six: a refused check counts nothing, and `answered` only ends the backoff
/// (what gives a place back is `settle`, the gate's call).
#[test]
fn data_dials_are_counted_against_an_hourly_budget() {
    let t = Instant::now();
    let mut d = DataDials::default();
    // Four lookups and two re-dials fill the six without either lane passing its own cap.
    let (l, r) = (DataDialLane::Lookup, DataDialLane::Redial);
    for (i, lane) in [l, r, l, r, l, l].into_iter().enumerate() {
        let at = t + s(i as u64);
        assert_eq!(d.check(at, lane), Ok(()), "attempt {i}");
        d.admit(at, lane);
    }
    d.answered();
    let seventh = t + s(60);
    for lane in [DataDialLane::Lookup, DataDialLane::Redial] {
        assert_eq!(
            d.check(seventh, lane),
            Err(GatewayGateRefusal::Capped { left: s(3600 - 60) }),
            "an answer refunds nothing, and a refusal counts nothing"
        );
    }
    assert_eq!(d.check(t + s(3600), DataDialLane::Lookup), Ok(()), "the oldest left the hour");
}

/// **The policy that shares the budget**: neither lane can take the last `LANE_RESERVE` from the other. Lookups
/// alone stop at four of the six, so a re-dial still has two; re-dials alone stop at four, so a lookup still has two;
/// a lane that is capped waits for ITS OWN oldest attempt to leave the hour, not for the other lane's.
#[test]
fn neither_data_lane_can_starve_the_other() {
    let own = MAX_ATTEMPTS_PER_HOUR - LANE_RESERVE;
    assert_eq!(own, 4, "the policy in numbers: four of six each, two kept for the other");
    for (hog, victim) in
        [(DataDialLane::Lookup, DataDialLane::Redial), (DataDialLane::Redial, DataDialLane::Lookup)]
    {
        let t = Instant::now();
        let mut d = DataDials::default();
        for i in 0..own as u64 {
            assert_eq!(d.check(t + s(i), hog), Ok(()), "{hog:?} attempt {i}");
            d.admit(t + s(i), hog);
        }
        let now = t + s(10);
        assert_eq!(
            d.check(now, hog),
            Err(GatewayGateRefusal::Capped { left: s(3600 - 10) }),
            "{hog:?} is held to its four; it frees when ITS oldest leaves the hour"
        );
        for i in 0..LANE_RESERVE as u64 {
            assert_eq!(d.check(now + s(i), victim), Ok(()), "{victim:?} keeps its reserve {i}");
            d.admit(now + s(i), victim);
        }
        let later = now + s(LANE_RESERVE as u64);
        assert!(d.check(later, victim).is_err(), "all six are spent");
        // The hog's oldest leaves the hour: a slot is free for the lane whose attempt it was.
        assert_eq!(d.check(t + s(3600), hog), Ok(()), "{hog:?} gets its oldest slot back");
    }
}

/// The lane a dial names is the share it spends: four re-dials spend the re-dial lane's share, the fifth is refused
/// without dialling and says the cap, and a lookup still dials.
#[test]
fn a_data_dial_spends_the_share_of_the_lane_it_names() {
    let gate = test_gate(0);
    for n in 0..(MAX_ATTEMPTS_PER_HOUR - LANE_RESERVE) {
        assert_eq!(gate.dial_data(DataDialLane::Redial, "data", s(5), move || Ok(n)), Ok(n));
    }
    let ran = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ran);
    let Err(IbkrError::Connect(words)) =
        gate.dial_data(DataDialLane::Redial, "data", s(5), move || {
            seen.store(true, Ordering::SeqCst);
            Ok(())
        })
    else {
        panic!("the lane's share is spent")
    };
    assert!(words.contains("hourly cap") && words.contains("nothing was dialled"), "{words}");
    assert!(!ran.load(Ordering::SeqCst), "the refused dial never opened");
    let lookup = gate.dial_data(DataDialLane::Lookup, "data", s(5), || Ok(1));
    assert_eq!(lookup, Ok(1), "a lookup still has its reserve");
    let spent: Vec<_> = gate.data.lock().unwrap().attempts.iter().map(|(_, l)| *l).collect();
    assert_eq!(spent[..4], [DataDialLane::Redial; 4], "the re-dial lane's four stay spent");
}

/// **A deploy's normal restart leaves the stocks' price stream its dial**: the order of the deploy of 2026-11-06
/// (v0.1.100, the CI box's journal; the module doc has the reading), every dial answered at once. The stream's first dial
/// was the fifth of the lookup lane: refused for 68 minutes, with the stocks unpriced, by a budget nothing had
/// threatened. Each order-lane dial is here because it is in the order, and spends nothing of the data lane either way.
/// Four such restarts in one hour still fit under the ceiling on refunds.
#[test]
fn a_deploys_normal_restart_leaves_the_stock_stream_its_dial() {
    let gate = test_gate(0);
    let lookup = |what: &str| gate.dial_data(DataDialLane::Lookup, what, s(5), || Ok(()));
    let adapter_start = || {
        for what in ["exec connect", "contract pre-fetch", "reconcile connect"] {
            assert!(gate.dial(what, s(5), || Ok(())).0.is_ok(), "{what}");
        }
    };
    for restart in 0..4 {
        // 02:08:08 the old datahub replays its three keys into the new gatewayhub, and stops 3 s later.
        assert_eq!(lookup("market_data connect"), Ok(()));
        // 02:08:10 to 14 the old tradehub re-teaches its lease: the adapter's three connects...
        adapter_start();
        // 02:08:16 ...and the account's base currency, this process's first read of it.
        assert_eq!(lookup("account summary read"), Ok(()));
        // 02:08:40 to 45 the new tradehub's adapter start (the base currency is kept now: no dial).
        adapter_start();
        // 02:08:55, 02:08:57 the boot re-admits MSFT and NVDA: one facts ask each, closed at its answer.
        assert_eq!(lookup("any-symbol lookup"), Ok(()));
        assert_eq!(lookup("any-symbol lookup"), Ok(()));
        // 02:09:09 the boot prices them: the one dial that stays open.
        assert_eq!(
            lookup("market_data connect"),
            Ok(()),
            "restart {restart}: the stream is not refused"
        );
        assert_eq!(gate.data_dials_spent(), 0, "none of them did what the budget guards against");
    }
}

/// **A loop of answered lookups is bounded**: every one of them is a session opened and closed on the gateway that
/// places the orders, and nobody has measured how much of that it takes. The first [`MAX_REFUNDS_PER_HOUR`] of an hour
/// give their place back, the next four spend the lane's share as a dial always did, and the one after that dials
/// nothing and says why.
#[test]
fn a_loop_of_answered_lookups_spends_again_past_the_ceiling() {
    let gate = test_gate(0);
    let answered = || gate.dial_data(DataDialLane::Lookup, "data", s(5), || Ok(()));
    for n in 0..MAX_REFUNDS_PER_HOUR {
        assert_eq!(answered(), Ok(()), "refund {n}");
    }
    assert_eq!(gate.data_dials_spent(), 0, "a deploy makes about five of these: several fit");
    for n in 1..=MAX_ATTEMPTS_PER_HOUR - LANE_RESERVE {
        assert_eq!(answered(), Ok(()), "past the ceiling {n}");
        assert_eq!(gate.data_dials_spent(), n, "past the ceiling it spends as before");
    }
    let Err(IbkrError::Connect(words)) = answered() else {
        panic!("the ceiling and then the lane's four are spent")
    };
    assert!(words.contains(CEILING_WORDS), "the refusal names the ceiling: {words}");
    assert!(words.contains("hourly cap") && words.contains("nothing was dialled"), "{words}");
    // The re-dial lane did not spend this ceiling, and its refusal does not blame it.
    let mut d = gate.data.lock().unwrap();
    d.admit(Instant::now(), DataDialLane::Redial);
    d.admit(Instant::now(), DataDialLane::Redial);
    drop(d);
    let Err(IbkrError::Connect(words)) =
        gate.dial_data(DataDialLane::Redial, "data", s(5), || Ok(()))
    else {
        panic!("all six are spent")
    };
    assert!(!words.contains(CEILING_WORDS), "{words}");
}

/// The ceiling is an hour wide on a fake clock: past it a prompt lookup stays spent, and when the oldest refund leaves
/// the hour the next one gives its place back again.
#[test]
fn the_ceiling_on_refunds_is_an_hour_wide() {
    let t = Instant::now();
    let mut d = DataDials::default();
    let answered = |d: &mut DataDials, at: Instant| {
        d.admit(at, DataDialLane::Lookup);
        d.settle(DataDialLane::Lookup, true, at, at);
    };
    for i in 0..MAX_REFUNDS_PER_HOUR as u64 {
        answered(&mut d, t + s(i));
    }
    assert!(d.attempts.is_empty(), "every one of them gave its place back");
    let past = t + s(MAX_REFUNDS_PER_HOUR as u64);
    answered(&mut d, past);
    assert_eq!(d.attempts.len(), 1, "past the ceiling it stays spent");
    answered(&mut d, t + s(3600));
    assert_eq!(
        d.attempts.len(),
        1,
        "the oldest refund left the hour: this one gave its place back"
    );
}

/// **The protection is what it was for a dial that did not get a prompt connection**: a lookup the gateway refused
/// (a closed port, error 326) and one it answered only slowly stay spent, so four of them stop the lane, and the
/// fifth dials nothing. The third way (the deadline won) is `a_timed_out_data_dial_arms_a_data_backoff_and_nothing_else`.
#[test]
fn a_lookup_refused_or_answered_slowly_stays_spent() {
    let gate = test_gate(0);
    for _ in 0..3 {
        let refused = || Err::<(), _>(IbkrError::Connect("refused".into()));
        assert!(gate.dial_data(DataDialLane::Lookup, "data", s(5), refused).is_err());
    }
    assert_eq!(gate.data_dials_spent(), 3, "an answer that is a refusal is spent");
    let slow = ANSWERED_PROMPTLY + Duration::from_millis(50);
    let answered = gate.dial_data(DataDialLane::Lookup, "data", slow + s(5), move || {
        thread::sleep(slow);
        Ok(())
    });
    assert_eq!(answered, Ok(()), "a slow answer is still an answer");
    assert_eq!(gate.data_dials_spent(), 4, "...and is spent");
    let ran = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ran);
    let Err(IbkrError::Connect(words)) =
        gate.dial_data(DataDialLane::Lookup, "data", s(5), move || {
            seen.store(true, Ordering::SeqCst);
            Ok(())
        })
    else {
        panic!("the lane's four are spent")
    };
    assert!(words.contains("hourly cap") && words.contains("nothing was dialled"), "{words}");
    assert!(!words.contains(CEILING_WORDS), "the ceiling is not what refused it: {words}");
    assert!(!ran.load(Ordering::SeqCst), "the fifth never opened");
}

/// `data_ready` is the answer a retrying caller asks BEFORE it dials, and spends nothing: ready on a quiet gateway,
/// not while the rebuild schedule is armed, an order-lane dial waits, a dial holds the turn, or the lane's budget is
/// spent (and then it says how long).
#[test]
fn data_ready_answers_without_spending_anything() {
    let gate = Arc::new(test_gate(10));
    for _ in 0..3 {
        assert_eq!(gate.data_ready(DataDialLane::Redial), Ok(()), "asking is free, however often");
    }
    assert!(gate.data.lock().unwrap().attempts.is_empty(), "nothing was spent by asking");

    // A lane's budget: the reply carries the wait.
    {
        let mut d = gate.data.lock().unwrap();
        for _ in 0..(MAX_ATTEMPTS_PER_HOUR - LANE_RESERVE) {
            d.admit(Instant::now(), DataDialLane::Redial);
        }
    }
    let Err(left) = gate.data_ready(DataDialLane::Redial) else {
        panic!("the lane's four are spent")
    };
    assert!(left > s(3500) && left <= s(3600), "{left:?}");
    assert_eq!(
        gate.data_ready(DataDialLane::Lookup),
        Ok(()),
        "the other lane still has its reserve"
    );

    // The armed schedule refuses the data lane outright.
    let armed = test_gate(10);
    let t = Instant::now();
    armed.heal().lost(t, t, 0);
    assert!(armed.data_ready(DataDialLane::Redial).is_err());
}

/// While an order-lane dial holds the turn, a data dial is not READY: the caller waits instead of being refused.
#[test]
fn data_is_not_ready_while_an_order_dial_holds_the_turn() {
    let gate = Arc::new(test_gate(10));
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
    let order_gate = Arc::clone(&gate);
    let order = thread::spawn(move || {
        order_gate.dial("order", s(30), move || {
            entered_tx.send(()).unwrap();
            let _ = released.recv();
            Ok(())
        })
    });
    entered.recv().unwrap();
    assert_eq!(gate.data_ready(DataDialLane::Redial), Err(RECHECK));
    release.send(()).unwrap();
    assert!(order.join().unwrap().0.is_ok());
}

/// An order-lane dial that arrives while a data open holds the turn is NOT delayed by it: the data dial gives way
/// at once, the order dial runs while the abandoned data open is still blocked (it is counted apart, so the order
/// lane never waits for it) and owes no gap after it, and the data lane is not backed off for having yielded. For BOTH
/// data lanes: the supervised re-dial (`DataDialLane::Redial`) never delays the order lane's reconnect either.
#[test]
fn an_order_lane_dial_never_waits_for_a_data_dial() {
    for lane in LANES {
        an_order_lane_dial_never_waits_for(lane);
    }
}

fn an_order_lane_dial_never_waits_for(lane: DataDialLane) {
    let gate = Arc::new(test_gate(5_000));
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
    let data_gate = Arc::clone(&gate);
    let data = thread::spawn(move || {
        data_gate.dial_data::<()>(lane, "data", s(30), move || {
            entered_tx.send(()).unwrap();
            let _ = released.recv();
            Ok(())
        })
    });
    entered.recv().unwrap(); // the data open is in flight and holds the turn

    let began = Instant::now();
    let (order, timed_out) = gate.dial("order", s(5), || Ok(7));
    assert_eq!(order, Ok(7));
    assert!(!timed_out);
    assert!(
        began.elapsed() < s(3),
        "the order dial waited {:?} (the data open's bound is 30 s, the gap 5 s)",
        began.elapsed()
    );

    let Err(IbkrError::Connect(words)) = data.join().unwrap() else {
        panic!("the data dial yielded")
    };
    assert!(words.contains("gave way to an order-lane connect"), "{words}");
    assert_eq!(
        gate.data_settling.load(Ordering::SeqCst),
        1,
        "the abandoned data open is still out, counted apart"
    );
    // The order dial returns when its result is RECEIVED; its worker lets go of the order lane's count a moment later.
    let deadline = Instant::now() + s(30);
    while gate.settling_now() != 0 {
        assert!(Instant::now() < deadline, "...the order lane's own count never went back to zero");
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        gate.data_settling.load(Ordering::SeqCst),
        1,
        "...and the order lane's count never touched the data open's"
    );
    assert_eq!(
        gate.data.lock().unwrap().check(Instant::now(), lane),
        Ok(()),
        "yielding is not a failure"
    );
    assert_eq!(gate.data_dials_spent(), 1, "the open it abandoned is still out, and is spent");
    release.send(()).unwrap();
}

/// A data dial never QUEUES for the turn: while an order-lane dial holds it, the data dial is refused at once and its
/// open is never started (either data lane).
#[test]
fn a_data_dial_is_refused_while_an_order_dial_holds_the_turn() {
    for lane in LANES {
        a_data_dial_is_refused_while_an_order_dial_holds_the(lane);
    }
}

fn a_data_dial_is_refused_while_an_order_dial_holds_the(lane: DataDialLane) {
    let gate = Arc::new(test_gate(10));
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
    let order_gate = Arc::clone(&gate);
    let order = thread::spawn(move || {
        order_gate.dial("order", s(30), move || {
            entered_tx.send(()).unwrap();
            let _ = released.recv();
            Ok(())
        })
    });
    entered.recv().unwrap();

    let ran = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ran);
    let began = Instant::now();
    let Err(IbkrError::Connect(words)) = gate.dial_data(lane, "data", s(30), move || {
        seen.store(true, Ordering::SeqCst);
        Ok(())
    }) else {
        panic!("the turn is held")
    };
    assert!(
        words.contains("another connect holds the gateway's turn")
            && words.contains("nothing was dialled"),
        "{words}"
    );
    assert!(!ran.load(Ordering::SeqCst), "the data open never started");
    assert!(began.elapsed() < s(3), "refused at once, not queued: {:?}", began.elapsed());
    release.send(()).unwrap();
    assert!(order.join().unwrap().0.is_ok());
}

/// A data dial still waiting out the gap after the previous dial gives way to an order-lane dial that arrives: its
/// open never starts (either data lane).
#[test]
fn a_data_dial_waiting_out_the_gap_gives_way_to_an_order_dial() {
    for lane in LANES {
        a_data_dial_waiting_out_the_gap_gives_way(lane);
    }
}

fn a_data_dial_waiting_out_the_gap_gives_way(lane: DataDialLane) {
    let gate = Arc::new(test_gate(1_000));
    assert!(gate.dial("first", s(5), || Ok(())).0.is_ok());
    let ran = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ran);
    let data_gate = Arc::clone(&gate);
    let data = thread::spawn(move || {
        data_gate.dial_data(lane, "data", s(30), move || {
            seen.store(true, Ordering::SeqCst);
            Ok(())
        })
    });
    // Whichever of the two reaches the turn first, the data dial ends in a refusal and its open never runs.
    assert!(gate.dial("second", s(5), || Ok(())).0.is_ok());
    assert!(matches!(data.join().unwrap(), Err(IbkrError::Connect(_))));
    assert!(!ran.load(Ordering::SeqCst), "the data open never started");
}

/// A data dial the deadline won arms the DATA backoff (not the order lane's schedule): the next data dial is refused
/// without dialling, and the order lane is unaffected.
#[test]
fn a_timed_out_data_dial_arms_a_data_backoff_and_nothing_else() {
    let gate = test_gate(0);
    let (release, released) = std::sync::mpsc::channel::<()>();
    let Err(IbkrError::Connect(words)) =
        gate.dial_data::<()>(DataDialLane::Lookup, "data", Duration::from_millis(60), move || {
            let _ = released.recv();
            Ok(())
        })
    else {
        panic!("the deadline won")
    };
    assert!(words.contains("did not answer"), "{words}");
    assert_eq!(gate.data_dials_spent(), 1, "what the budget is for: a socket that never answered");
    let ran = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ran);
    let Err(IbkrError::Connect(words)) =
        gate.dial_data(DataDialLane::Lookup, "data", s(5), move || {
            seen.store(true, Ordering::SeqCst);
            Ok(())
        })
    else {
        panic!("backed off")
    };
    assert!(
        words.contains("data connects")
            && words.contains("allowed in")
            && words.contains("nothing was dialled"),
        "{words}"
    );
    assert!(!ran.load(Ordering::SeqCst));
    assert!(!gate.is_armed(), "the order lane's schedule is not armed by a data timeout");
    assert!(gate.permit_execution().is_ok());
    assert_eq!(gate.dial("order", s(5), || Ok(1)).0, Ok(1), "the order lane dials at once");
    release.send(()).unwrap();
}

/// What a data dial under an ask's deadline reported: whether its open ran, how many hourly dials it spent, how long
/// it took and the words of the refusal (if it was one).
struct Tried {
    ran: bool,
    spent: usize,
    took: Duration,
    refusal: Option<String>,
}

/// A data dial of `lane` on `gate`, `within` for the open step, under `ask`.
fn try_under(gate: &GatewayGate, lane: DataDialLane, within: Duration, ask: AskDeadline) -> Tried {
    let ran = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ran);
    let began = Instant::now();
    let got = gate.dial_data_by(lane, "data", within, Some(ask), move || {
        seen.store(true, Ordering::SeqCst);
        Ok(())
    });
    Tried {
        ran: ran.load(Ordering::SeqCst),
        spent: gate.data_dials_spent(),
        took: began.elapsed(),
        refusal: got.err().map(|e| e.to_string()),
    }
}

/// **An ask's deadline is TOTAL** (finding 4 of the second IBKR currency review): the connect gap that follows the
/// previous dial is waited out only while the ask has the time. A gap longer than the ask ends the wait AT the
/// ask's deadline, with nothing dialled and none of the lane's hourly dials spent (either data lane); without a
/// deadline the same dial waits the gap out and dials, as it always did.
#[test]
fn an_ask_does_not_wait_out_a_connect_gap_longer_than_its_time() {
    for lane in LANES {
        // A gap of a minute: a wait that went past the ask's 400 ms to the gap's end cannot pass for a slow box.
        let gate = test_gate(60_000);
        assert!(gate.dial("first", s(5), || Ok(())).0.is_ok());
        let tried = try_under(&gate, lane, s(5), AskDeadline::within(Duration::from_millis(400)));
        assert!(!tried.ran, "{lane:?}: the open never started");
        assert_eq!(tried.spent, 0, "{lane:?}: no hourly dial was spent");
        let words = tried.refusal.expect("refused");
        assert!(words.contains("ran out") && words.contains("nothing was dialled"), "{words}");
        assert!(
            tried.took < s(10),
            "{lane:?}: the wait ended at the ask's deadline, not at the gap's: {:?}",
            tried.took
        );
    }
    let gate = test_gate(300);
    assert!(gate.dial("first", s(5), || Ok(())).0.is_ok());
    assert_eq!(
        gate.dial_data(DataDialLane::Lookup, "data", s(5), || Ok(7)),
        Ok(7),
        "no deadline: it waits"
    );
}

/// **A dial that would leave the ask less than a quarter of its time is not made**: the gap ate the time, so the
/// connect and the read after it could not finish, and the dial would spend one of the six hourly ones for
/// nothing. With more than the quarter left the dial is admitted and its open step is held to what is left.
#[test]
fn a_dial_that_leaves_the_ask_too_little_time_is_not_spent() {
    let gate = test_gate(700);
    // 800 ms in all, 700 ms of gap ending 100 ms before the ask's time is up, whenever this test runs (the previous
    // dial's end is stamped off the ask itself): under the 200 ms (a quarter) a dial is worth.
    let ask = AskDeadline::within(Duration::from_millis(800));
    *gate.last_dial.lock().unwrap() = Some(ask.by() - Duration::from_millis(800));
    let tried = try_under(&gate, DataDialLane::Lookup, s(5), ask);
    assert!(!tried.ran && tried.spent == 0, "refused before it was admitted");
    // (Either refusal: a box so loaded that the gap overshot the whole 800 ms says "ran out" instead.)
    let words = tried.refusal.expect("refused");
    assert!(words.contains("nothing was dialled"), "{words}");

    // The same gap with room to spare: admitted, spent, and bounded by the ask (not by the 30 s asked for). An ask of
    // 3 s leaves a quarter of it after a gap of 100 ms unless the box held this thread for more than two seconds.
    let gate = test_gate(100);
    assert!(gate.dial("first", s(5), || Ok(())).0.is_ok());
    let (release, released) = std::sync::mpsc::channel::<()>();
    let began = Instant::now();
    let got = gate.dial_data_by::<()>(
        DataDialLane::Lookup,
        "data",
        s(30),
        Some(AskDeadline::within(s(3))),
        move || {
            let _ = released.recv();
            Ok(())
        },
    );
    assert!(got.is_err(), "the open step was bounded by the ask's time, not by its own 30 s");
    assert!(began.elapsed() < s(10), "{:?}", began.elapsed());
    assert_eq!(gate.data_dials_spent(), 1, "that dial was worth it and was spent");
    release.send(()).unwrap();
}
