//! A shared close waits for its input's bar or its timeout, an input's calendar and a lost bar, and the main series.

use super::*;
use vike_order_sessions::OrderSessions;

/// The `sim` moment closing at `close` went ahead without `missing`, for the reason `id` names (its timeout of
/// 2000 ms, or a later bar of the venue).
fn timed_out(id: NoteCoreDataId, close: i64, missing: &str) -> vike_errors::ErrorCode {
    let item = crate::NoteCoreItem::Named { name: missing.to_string() };
    let (venue, missing) = (vike_model::Venue::Sim, vike_errors::List::of([item]));
    match id {
        NoteCoreDataId::MomentDeadline => {
            NoteCoreData::MomentDeadline { venue, close, missing, timeout_ms: 2000 }.error_code()
        }
        _ => NoteCoreData::MomentSuperseded { venue, close, missing }.error_code(),
    }
}

/// A rig of two mounts on the traded series: `reads` reads the 4h input, `plain` reads none. What each decision
/// of `plain` read is in the second `Seen`.
fn shared_rig() -> (Rig, Seen) {
    let (seen, orders, asked) = (Seen::default(), Arc::default(), Arc::default());
    let plain_seen = Seen::default();
    let strategy = reader(&[HIGHER, LANE], &seen, &orders);
    let denied = Arc::clone(&strategy.denied);
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(strategy), "reads")),
        extra_mounts: vec![mount(Box::new(reader(&[], &plain_seen, &Arc::default())), "plain")],
        input_opener: Some(opener(&asked, stored_higher())),
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    (Rig { core, seen, orders, denied, asked }, plain_seen)
}

/// **A decision at a close it SHARES with an input bar waits for that bar** (decision 0271's limit (a), closed by the
/// live moment, decision 0307): at 12:00 the 4h bar closing then has not arrived, so the whole moment waits, its
/// fills, mark and every mount's step, while nothing else of it moves; the input bar arriving releases it, and the
/// reading mount reads that bar where it would have read the one before (the backtest reads the new one). Nothing is
/// said.
#[test]
fn a_decision_at_a_shared_close_waits_for_the_input_bar_closing_then() {
    let (Rig { mut core, seen, orders, .. }, plain_seen) = shared_rig();
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(11 * H, 100.0));
    assert!(seen.lock().unwrap().is_empty(), "the reading mount's step waits");
    assert!(plain_seen.lock().unwrap().is_empty(), "and so does the moment's other mount");
    assert_eq!(core.cold.open_moments.len(), 1);
    assert!(
        !core.hot.bars[&own_key()].closed.iter().any(|b| b.timestamp == 11 * H),
        "the bar waits with its moment"
    );
    assert!(core.hot.engine.client.submissions.is_empty(), "the moment placed nothing yet");

    close(&mut core, higher_key(), bar(2 * H4, 30.0));
    assert_eq!(
        *seen.lock().unwrap(),
        vec![(11 * H, Some(30.0), None)],
        "it read the bar closing then"
    );
    assert_eq!(plain_seen.lock().unwrap().len(), 1, "the other mount stepped in the same moment");
    assert!(core.cold.open_moments.is_empty());
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "its order went out at the release");
    assert_eq!(said_notes(&core, &MOMENT_TIMEOUT_NOTES).len(), 0, "an arrival is not said");

    // The next decisions share no close with the input: nothing waits.
    close(&mut core, own_key(), bar(12 * H, 101.0));
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert!(core.cold.open_moments.is_empty());
}

/// **An input bar that does not come within the timeout**: the moment goes ahead at the boundary once
/// `MOMENT_TIMEOUT_DEFAULT_MS` passed (not a millisecond before), on the input bar before it, said ONCE on the ring;
/// the late input bar then steps nothing again.
#[test]
fn a_shared_close_whose_input_bar_does_not_come_goes_ahead_after_the_timeout_and_says_so() {
    let (Rig { mut core, seen, orders, .. }, _) = shared_rig();
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(11 * H, 100.0));
    core.release_due_moments(crate::MOMENT_TIMEOUT_DEFAULT_MS - 1);
    assert!(seen.lock().unwrap().is_empty(), "still waiting a millisecond before the timeout");

    core.release_due_moments(crate::MOMENT_TIMEOUT_DEFAULT_MS);
    assert_eq!(*seen.lock().unwrap(), vec![(11 * H, Some(20.0), None)], "it read the bar before");
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "its order went out at the timeout");
    assert_eq!(said_times(&core, timed_out(NoteCoreDataId::MomentDeadline, 43_200_000, HIGHER)), 1);

    close(&mut core, higher_key(), bar(2 * H4, 30.0));
    core.release_due_moments(10 * crate::MOMENT_TIMEOUT_DEFAULT_MS);
    assert_eq!(seen.lock().unwrap().len(), 1, "the late bar steps nothing again");
    assert_eq!(said_notes(&core, &MOMENT_TIMEOUT_NOTES).len(), 1, "said once");
}

/// **The venue's next bar arriving before the input's** releases the waiting moment FIRST (a bar shorter than the
/// timeout): the two decisions run in order, and the first one is said as a timeout.
#[test]
fn a_waiting_moment_goes_before_the_venues_next_bar() {
    let (Rig { mut core, seen, .. }, _) = shared_rig();
    close(&mut core, own_key(), bar(11 * H, 100.0));
    close(&mut core, own_key(), bar(12 * H, 101.0));
    assert_eq!(
        *seen.lock().unwrap(),
        vec![(11 * H, Some(20.0), None), (12 * H, Some(20.0), None)],
        "the waiting decision first, then the next"
    );
    assert!(core.cold.open_moments.is_empty());
    assert_eq!(
        said_times(&core, timed_out(NoteCoreDataId::MomentSuperseded, 43_200_000, HIGHER)),
        1
    );
}

/// A core mounting one reader of `name` (the FX inputs), its strategy's denials in the rig.
fn fx_rig(name: &str) -> Rig {
    let (seen, orders, asked) = (Seen::default(), Arc::default(), Arc::default());
    let strategy = reader(&[name], &seen, &orders);
    let denied = Arc::clone(&strategy.denied);
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(strategy), "fx")),
        input_opener: Some(opener(&asked, stored_higher())),
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    Rig { core, seen, orders, denied, asked }
}

/// **A market's CLOSED time is not a missing bar** (an input with a trading calendar): over the FX weekend the
/// input's newest bar closed at Friday's close, far more than two of its bars before a Saturday decision, and
/// still holds nothing (the plain rule would hold the buy). The week's first hour, late at the shared close it
/// was due at (23:00 Sunday), holds nothing either: only two of its bars of OPEN market (Monday 00:00) make it
/// missing, and the next buy after that is held by name.
#[test]
fn an_input_with_a_calendar_is_not_stale_over_its_markets_closed_time() {
    let Rig { mut core, orders, denied, .. } = fx_rig(FX);
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI + DAY + 11 * H, 100.0)); // decides Saturday 12:00
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "closed time holds nothing");
    assert_eq!(said_notes(&core, &INPUT_STALE_NOTES).len(), 0);

    // Sunday 23:00: the hour that opened at the week's open (22:00) closed, and no bar of it came.
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI + 2 * DAY + 22 * H, 101.0));
    assert_eq!(core.cold.open_moments.len(), 1, "the moment at 23:00 waits for it");
    core.release_due_moments(i64::MAX); // its timeout passes
    assert_eq!(core.hot.engine.client.submissions.len(), 2, "a late bar holds nothing");
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI + 2 * DAY + 23 * H, 102.0)); // Monday 00:00: two open hours
    assert_eq!(core.hot.engine.client.submissions.len(), 3, "not more than two of its bars yet");
    assert_eq!(said_notes(&core, &INPUT_STALE_NOTES).len(), 0);

    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI + 3 * DAY, 103.0)); // Monday 01:00
    core.dispatch_applied_fills(); // the refusal's `Denied` reaches the strategy
    assert_eq!(core.hot.engine.client.submissions.len(), 3, "the missing bar holds the buy");
    assert_eq!(denied.lock().unwrap().first().map(String::as_str), Some("input-stale"));
    let held = listed(&core);
    assert!(
        held[0].starts_with(&format!(
            "input-stale: the input `fxcm:EURUSD:1h` is missing its bar closing at {} ms",
            FRI + 2 * DAY + 23 * H
        )),
        "{held:?}"
    );
    assert_eq!(said_input(&core, NoteCoreDataId::InputMissing.word(), "fx", FX), 1);
}

/// **A bar that is only LATE holds nothing; a MISSING one holds, by name** (an input with a calendar, its market
/// open): on a Thursday the hour closing at 12:00 has not come by a decision at 13:00, which buys (the plain rule's
/// two bars); at 14:00 two of its bars of open market passed, and the buy is held. The hour after it then arrives
/// past the hole, which is said once, and the input is fresh again.
#[test]
fn a_lost_bar_of_an_input_with_a_calendar_holds_once_it_is_missing_and_its_hole_is_said() {
    let Rig { mut core, orders, denied, .. } = fx_rig(FX_THU);
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI - DAY + 12 * H, 100.0)); // decides Thursday 13:00
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "a late bar holds nothing");
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI - DAY + 13 * H, 101.0)); // decides 14:00
    core.dispatch_applied_fills();
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the missing bar holds the buy");
    assert_eq!(denied.lock().unwrap().first().map(String::as_str), Some("input-stale"));
    let held = listed(&core);
    assert!(held[0].contains("is missing its bar closing at"), "{held:?}");

    close(&mut core, fx_key("GBPUSD"), bar(FRI - DAY + 12 * H, 1.3)); // the hour 12:00-13:00, past the hole
    assert_eq!(said_input(&core, NoteCoreDataId::InputGap.word(), "fx", FX_THU), 1);
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI - DAY + 14 * H, 102.0)); // decides 15:00, its input fresh
    assert_eq!(core.hot.engine.client.submissions.len(), 2, "fresh again, the buy goes");
    assert_eq!(said_note(&core, NoteCoreDataId::InputGap.word()).len(), 1, "said once");
}

/// **A decision BEHIND its input's feed** (the input's next hour already filed, the hour before it never): the bar
/// the decision reads as its newest is missing, because a later one came, so its buy is held at once; the decision
/// that reads the later bar is fresh.
#[test]
fn a_bar_a_later_one_came_past_holds_the_decision_that_should_read_it() {
    let Rig { mut core, orders, denied, .. } = fx_rig(FX_THU);
    close(&mut core, fx_key("GBPUSD"), bar(FRI - DAY + 12 * H, 1.3)); // 12:00-13:00; 11:00-12:00 never came
    assert_eq!(said_note(&core, NoteCoreDataId::InputGap.word()).len(), 1);
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI - DAY + 11 * H, 100.0)); // decides 12:00
    core.dispatch_applied_fills();
    assert!(core.hot.engine.client.submissions.is_empty(), "the bar it should read is missing");
    assert_eq!(denied.lock().unwrap().first().map(String::as_str), Some("input-stale"));
    let held = listed(&core);
    assert!(
        held[0].contains(&format!("is missing its bar closing at {} ms", FRI - DAY + 12 * H)),
        "{held:?}"
    );

    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(FRI - DAY + 12 * H, 101.0)); // decides 13:00, reads 12:00-13:00
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "fresh, the buy goes");
}

/// Arms a sell stop at 95 on its first bar, and reads [`SHORTER`].
struct StopReadingShorter(bool);

impl Strategy<LiveBroker<'_>> for StopReadingShorter {
    fn inputs(&self) -> Vec<String> {
        vec![SHORTER.to_string()]
    }
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            b.submit_stop(-1, 1.0, 95.0);
        }
    }
}

/// **A SHORTER input of the traded symbol is its MAIN series** (the owner's ruling of 2026-12-09, "main is always
/// smaller tf; bigger tf is only as data"; decision 0271 as amended): a mount trading BTCUSDT 4h reads the 1h series as
/// an input, whose feed sends forming bars and closes. The 1h closes are filed and folded: they fill the paper book and
/// judge the arms, while the 4h bars are data and the mount's step clock. The stop armed at the 00–04 4h bar's close
/// fires on the 05–06 1h bar (low 94), before the 04–08 4h bar (low 90) closes, which reaches no book. A forming bar
/// files no series before the input's first close.
#[test]
fn a_shorter_input_of_the_traded_symbol_is_its_main_series() {
    let asked = Arc::default();
    let trader =
        Mount { interval: "4h".into(), ..mount(Box::new(StopReadingShorter(false)), "trader") };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(trader),
        input_opener: Some(opener(&asked, stored_higher())),
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts[0].is_some(), "mounted: {:?}", core.hot.recent);
    let forming = |core: &mut CoreThread<RecordingClient<OrderSessions>>, k: i64| {
        core.hot.market.state.lock().unwrap().forming.insert(own_key(), bar(k * H, 100.0));
        core.drain_market();
    };
    forming(&mut core, 0);
    let filed_by_forming = core.hot.bars.contains_key(&own_key());
    let mut fired = Vec::new();
    for k in 0..8 {
        forming(&mut core, k);
        let low = if k == 5 { 94.0 } else { 98.0 };
        close(&mut core, own_key(), Bar::ohlcv(k * H, 100.0, 101.0, low, 100.0, 1.0));
        if k % 4 == 3 {
            close(&mut core, higher_key(), Bar::ohlcv((k - 3) * H, 100.0, 101.0, 90.0, 100.0, 1.0));
        }
        fired.push(core.hot.engine.client.submissions.len());
    }
    assert_eq!(fired, [0, 0, 0, 0, 0, 1, 1, 1], "the stop fires on the 05–06 1h bar");
    let handed: Vec<i64> = core.hot.engine.client.bars.iter().map(|b| b.timestamp).collect();
    assert_eq!(
        handed,
        (0..8).map(|k| k * H).collect::<Vec<_>>(),
        "the 1h bars alone reach the paper book"
    );
    assert!(!filed_by_forming, "a forming bar filed no series before the input's first close");
}

/// **A main series gone silent with nothing to take over is said once** (decision 0307 item 9, amended 2026-12-09): the
/// mount trades BTCUSDT 1h and reads its 4h series as data, which takes no book. The 1h's last bar closes at 11:00: the
/// 4h input's bar closing at 12:00 says nothing (the 1h one close behind), the one closing at 16:00 (five behind) says
/// `main 1h silent, no fallback`, and the one at 20:00 nothing more.
#[test]
fn a_silent_main_with_no_fallback_is_said_once() {
    let Rig { mut core, .. } = rig(stored_higher());
    close(&mut core, own_key(), bar(9 * H, 100.0));
    close(&mut core, own_key(), bar(10 * H, 101.0));
    close(&mut core, higher_key(), bar(2 * H4, 30.0));
    let silent = |core: &CoreThread<RecordingClient<OrderSessions>>| {
        said_note(core, NoteCoreDataId::BookSilent.word())
    };
    assert_eq!(
        silent(&core).len(),
        0,
        "the 1h one close behind: {:?}",
        said_notes(&core, &BOOK_NOTES)
    );
    close(&mut core, higher_key(), bar(3 * H4, 31.0));
    close(&mut core, higher_key(), bar(4 * H4, 32.0));
    let books = said_notes(&core, &BOOK_NOTES);
    let series = |code: &vike_errors::ErrorCode| params_of(code, &["venue", "symbol", "main"]);
    assert_eq!(
        silent(&core).iter().map(series).collect::<Vec<_>>(),
        [["sim", "BTCUSDT", "1h"]],
        "{books:?}"
    );
    assert_eq!(books.len(), 1, "nothing else said: {books:?}");
}
