//! The gate, the profile, the read-back and the handover to the bridge.

use super::*;

// ---- the gate --------------------------------------------------------------------------------------

#[test]
fn only_a_start_that_asks_and_whose_row_agrees_reaches_a_venue() {
    let default = AccountLabel::Default;
    let demo_bybit = accounts_of(&[row(1, "bybit", AccountTier::Demo, &default, Some(10.0))]);
    let t = account_key("bybit");
    let ask = |dir: &AccountDirectory, t: AccountRef, tier: AccountTier, s: &AdapterStart| {
        asked_figure(dir, t, tier, s)
    };

    assert_eq!(ask(&demo_bybit, t, AccountTier::Demo, &start(Some(10.0), None)), Some(10.0));
    assert_eq!(
        ask(&demo_bybit, t, AccountTier::Demo, &start(Some(4.0), None)),
        Some(4.0),
        "a ceiling lowered the ask below the stated figure: the lane asks the lower"
    );
    assert_eq!(
        ask(&demo_bybit, t, AccountTier::Demo, &start(None, Some(2.0))),
        None,
        "an older tradehub"
    );
    assert_eq!(
        ask(&demo_bybit, t, AccountTier::Demo, &start(Some(12.0), None)),
        None,
        "the row states 10 and the start asks 12: the lane's reading wins"
    );
    assert_eq!(ask(&demo_bybit, t, AccountTier::Demo, &start(Some(2.5), None)), None, "not whole");
    assert_eq!(ask(&demo_bybit, t, AccountTier::Demo, &start(Some(0.0), None)), None);
    assert_eq!(ask(&demo_bybit, t, AccountTier::Demo, &start(Some(f64::NAN), None)), None);

    // A withheld (data-only) start is not to use the account's credentials, even to read.
    let mut withheld = start(Some(10.0), None);
    withheld.withhold = Some(Withhold::DataOnly);
    assert_eq!(ask(&demo_bybit, t, AccountTier::Demo, &withheld), None);

    // The row cleared since the node read it.
    let cleared = accounts_of(&[row(1, "bybit", AccountTier::Demo, &default, None)]);
    assert_eq!(ask(&cleared, t, AccountTier::Demo, &start(Some(10.0), None)), None);

    // Another account of the venue states nothing.
    let two = accounts_of(&[
        row(1, "bybit", AccountTier::Demo, &default, Some(10.0)),
        row(2, "bybit", AccountTier::Demo, &alt(), None),
    ]);
    assert_eq!(
        ask(&two, account_key("bybit#ALT"), AccountTier::Demo, &start(Some(10.0), None)),
        None
    );

    // The three listed venues are asked at demo; the table decides, not this file.
    for venue in ["okx", "binance"] {
        let dir = accounts_of(&[row(1, venue, AccountTier::Demo, &default, Some(10.0))]);
        let t = account_key(venue);
        assert_eq!(
            ask(&dir, t, AccountTier::Demo, &start(Some(10.0), None)),
            Some(10.0),
            "{venue}"
        );
    }
}

#[test]
fn a_closed_row_makes_no_reader_call_at_all() {
    let default = AccountLabel::Default;
    let script = Script::holding(10.0);
    let (reads, waits) = reads_over(&script);
    let cases = [
        // (venue, tier): a live row of a demo-only venue (binance is not one any more: the owner opened
        // its `live` tier, 2026-10-19), aster (closed), deribit (no number), hyperliquid (a different
        // mechanism, its own path).
        ("bybit", AccountTier::Live),
        ("okx", AccountTier::Live),
        ("aster", AccountTier::Demo),
        ("deribit", AccountTier::Demo),
        ("hyperliquid", AccountTier::Demo),
    ];
    for (venue, tier) in cases {
        let lane = lane(&[row(1, venue, tier, &default, Some(10.0))], reads.clone());
        let got = lane.leverage_cap(account_key(venue), tier, &start(Some(10.0), None));
        // hyperliquid answers by its own rule (a public read this test cannot reach: it has no key
        // set, so it is an error); every other row is silence.
        if venue == "hyperliquid" {
            assert!(matches!(got, Some(Err(_))), "{venue}: its own path, not the posting reader");
        } else {
            assert_eq!(got, None, "{venue} at {tier:?}");
        }
    }
    assert_eq!(script.built.load(Ordering::SeqCst), 0, "no reader was ever built");
    assert!(waits.lock().expect("waits").is_empty());
}

// ---- the profile -----------------------------------------------------------------------------------

#[test]
fn the_profile_carries_the_figure_and_keeps_everything_else() {
    let bare = profile_with(None, 10.0);
    assert_eq!(bare.leverage_max, Some(10.0));
    assert_eq!(bare, ProfileRisk { leverage_max: Some(10.0), ..Default::default() });
    let had =
        ProfileRisk { leverage_max: Some(3.0), order_value_max: Some(5.0), ..Default::default() };
    let with = profile_with(Some(had), 10.0);
    assert_eq!(with.leverage_max, Some(10.0), "the account's figure replaces the global number");
    assert_eq!(with.order_value_max, Some(5.0));
}

// ---- the read-back ---------------------------------------------------------------------------------

#[test]
fn the_venue_is_seen_holding_the_figure_or_the_answer_is_an_error() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let t = account_key("bybit");

    // Nothing asked: no answer, no reader.
    let script = Script::holding(10.0);
    let (reads, _) = reads_over(&script);
    assert_eq!(lane(&rows, reads).leverage_cap(t, AccountTier::Demo, &start(None, None)), None);
    assert_eq!(script.built.load(Ordering::SeqCst), 0);

    // The venue holds the ask at once: Ok, no wait. (Stated equals current: no write is sent by anyone
    // here, so there is nothing to wait for.)
    let script = Script::holding(10.0);
    let (reads, waits) = reads_over(&script);
    assert_eq!(
        lane_handed(&rows, reads, 10.0).leverage_cap(
            t,
            AccountTier::Demo,
            &start(Some(10.0), None)
        ),
        Some(Ok(10.0))
    );
    assert!(waits.lock().expect("waits").is_empty());

    // The bridge's write lands on the third look.
    let script = Script::holding(2.0).then_holding(2.0).then_holding(2.0).then_holding(10.0);
    let (reads, waits) = reads_over(&script);
    assert_eq!(
        lane_handed(&rows, reads, 10.0).leverage_cap(
            t,
            AccountTier::Demo,
            &start(Some(10.0), None)
        ),
        Some(Ok(10.0))
    );
    assert_eq!(waits.lock().expect("waits").len(), 2, "it waited between looks and stopped");

    // The write never lands (a read-only key): an error after the whole bounded schedule, never Ok.
    let script = Script::holding(2.0);
    let (reads, waits) = reads_over(&script);
    let got = lane_handed(&rows, reads, 10.0).leverage_cap(
        t,
        AccountTier::Demo,
        &start(Some(10.0), None),
    );
    let Some(Err(why)) = got else { panic!("never held must be an error: {got:?}") };
    assert!(why.contains("still holds 2x"), "{why}");
    let total: Duration = waits.lock().expect("waits").iter().sum();
    assert_eq!(total, Duration::from_millis(5000));

    // A refused account says why and waits for nothing.
    let mut isolated = Script::holding(10.0);
    isolated.account = Err("the account is in isolated margin".to_string());
    let (reads, waits) = reads_over(&isolated);
    assert_eq!(
        lane_handed(&rows, reads, 10.0).leverage_cap(
            t,
            AccountTier::Demo,
            &start(Some(10.0), None)
        ),
        Some(Err("the account is in isolated margin".to_string()))
    );
    assert!(waits.lock().expect("waits").is_empty());

    // A figure above the symbol's maximum.
    let mut low = Script::holding(2.0);
    low.max = Some(5.0);
    let (reads, _) = reads_over(&low);
    let Some(Err(why)) = lane_handed(&rows, reads, 10.0).leverage_cap(
        t,
        AccountTier::Demo,
        &start(Some(10.0), None),
    ) else {
        panic!("above the maximum must be refused");
    };
    assert!(why.contains("above the venue's maximum of 5x"), "{why}");
}

#[test]
fn a_leverage_changed_on_the_venue_under_a_running_engine_is_seen_at_the_next_ask() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let t = account_key("bybit");
    let script = Script::holding(10.0);
    let (reads, _) = reads_over(&script);
    let lane = lane_handed(&rows, reads, 10.0);
    let same = start(Some(10.0), None);
    assert_eq!(lane.leverage_cap(t, AccountTier::Demo, &same), Some(Ok(10.0)), "the first ask");
    // The operator lowers the leverage on the exchange; the tradehub reconnects and the daemon
    // answers the SAME start from the running adapter: the venue is read again, not replayed.
    script.now_holding(5.0);
    let again = lane.leverage_cap(t, AccountTier::Demo, &same);
    assert!(matches!(again, Some(Err(_))), "a stale Ok must not survive: {again:?}");
    // …and raising it above the ask is not trusted either (the engine would be tighter than the venue,
    // but the confirmation is "exactly this figure").
    script.now_holding(20.0);
    assert!(matches!(lane.leverage_cap(t, AccountTier::Demo, &same), Some(Err(_))));
}

/// **The read-back confirms only what THIS start handed the bridge to write.** The venue holds 10x from an
/// earlier run, this start's first read times out (so the probe refuses and the bridge is started with the
/// profile untouched: it will write 3x), and the read-back's own probe then passes and sees the old 10x.
/// Without the hand-over record that is "confirmed" while the venue is about to be written 3x.
#[test]
fn a_figure_an_earlier_run_left_on_the_venue_confirms_nothing_the_start_did_not_write() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let t = account_key("bybit");
    let ask = start(Some(10.0), Some(3.0));
    let seen = || std::mem::take(&mut *CAPTURE_B.seen.lock().expect("seen"));
    let begin = |lane: &TradeLaneBridge| {
        let (tx, _rx) = vike_execution::event_channel(8);
        drop(
            lane.start_adapter(t, AccountTier::Demo, &ask, tx, None)
                .expect("the planted bridge comes up"),
        );
        seen()
    };
    let lane_b = |reads: PostedReads| {
        let mut policy = vike_tradehub_core::AdapterPolicy::default();
        for r in &rows {
            policy = policy.with_account_row(r.clone());
        }
        TradeLaneBridge::with_snapshot(&CAPTURE_B_REG, HashMap::new(), snapshot_of(&policy))
            .with_posted_reads(reads)
    };
    seen();

    // The refused start: the bridge keeps the profile's 3x, and nothing is confirmed afterwards.
    let script = Script::holding(10.0).timing_out_first(1);
    let (reads, waits) = reads_over(&script);
    let l = lane_b(reads);
    assert_eq!(begin(&l), [Some(3.0)], "the probe refused: the profile went through untouched");
    let got = l.leverage_cap(t, AccountTier::Demo, &ask);
    let Some(Err(why)) = got else { panic!("a venue that merely happens to hold it: {got:?}") };
    assert!(why.contains("did not write it"), "{why}");
    assert!(waits.lock().expect("waits").is_empty(), "no poll for a figure nobody wrote");

    // A start that passes records the hand-over, and the same read-back then confirms.
    let script = Script::holding(10.0);
    let (reads, _) = reads_over(&script);
    let l = lane_b(reads);
    assert_eq!(begin(&l), [Some(10.0)], "the probe passed: the bridge is handed the figure");
    assert_eq!(l.leverage_cap(t, AccountTier::Demo, &ask), Some(Ok(10.0)));

    // A lane that never started the account confirms nothing, and a different figure than the one
    // handed over confirms nothing either.
    let (reads, _) = reads_over(&Script::holding(10.0));
    let never_started = lane_b(reads);
    let got = never_started.leverage_cap(t, AccountTier::Demo, &ask);
    assert!(matches!(&got, Some(Err(why)) if why.contains("no record")), "{got:?}");
    let (reads, _) = reads_over(&Script::holding(10.0));
    let other = lane_b(reads);
    other.handed_over_for_test(t, Ok(4.0));
    let got = other.leverage_cap(t, AccountTier::Demo, &ask);
    assert!(matches!(&got, Some(Err(why)) if why.contains("handed the bridge 4x")), "{got:?}");
}

// ---- the handover to the bridge --------------------------------------------------------------------

#[test]
fn the_bridge_is_handed_the_figure_only_when_the_probe_says_yes() {
    let default = AccountLabel::Default;
    let rows = [
        row(1, "bybit", AccountTier::Demo, &default, Some(10.0)),
        row(2, "bybit", AccountTier::Demo, &alt(), None),
    ];
    let seen = || std::mem::take(&mut *CAPTURE.seen.lock().expect("seen"));
    let begin = |lane: &TradeLaneBridge, t: AccountRef, tier: AccountTier, s: &AdapterStart| {
        let (tx, _rx) = vike_execution::event_channel(8);
        drop(lane.start_adapter(t, tier, s, tx, None).expect("the planted bridge comes up"));
        seen()
    };
    seen();

    // A clean venue: the bridge's profile carries the account's figure (over the profile's own 3x).
    let script = Script::holding(2.0);
    let (reads, _) = reads_over(&script);
    let l = lane(&rows, reads);
    let t = account_key("bybit");
    assert_eq!(begin(&l, t, AccountTier::Demo, &start(Some(10.0), Some(3.0))), [Some(10.0)]);
    // …also when the start carried no profile at all.
    assert_eq!(begin(&l, t, AccountTier::Demo, &start(Some(10.0), None)), [Some(10.0)]);

    // A refused probe: the profile goes through UNTOUCHED (3x here; none on the other), which is
    // today's start including the default write.
    let mut isolated = Script::holding(2.0);
    isolated.account = Err("the account is in isolated margin".to_string());
    let (reads, _) = reads_over(&isolated);
    let l = lane(&rows, reads);
    assert_eq!(begin(&l, t, AccountTier::Demo, &start(Some(10.0), Some(3.0))), [Some(3.0)]);
    assert_eq!(begin(&l, t, AccountTier::Demo, &start(Some(10.0), None)), [None]);

    // No ask: nothing changes, and no reader is built.
    let script = Script::holding(2.0);
    let (reads, _) = reads_over(&script);
    let l = lane(&rows, reads);
    assert_eq!(begin(&l, t, AccountTier::Demo, &start(None, Some(3.0))), [Some(3.0)]);
    assert_eq!(script.built.load(Ordering::SeqCst), 0);

    // Account A states and B of the same venue does not: B's bridge gets the profile untouched.
    let b = account_key("bybit#ALT");
    let script = Script::holding(2.0);
    let (reads, _) = reads_over(&script);
    let l = lane(&rows, reads);
    assert_eq!(begin(&l, b, AccountTier::Demo, &start(Some(10.0), Some(3.0))), [Some(3.0)]);
    assert_eq!(script.built.load(Ordering::SeqCst), 0, "B asked nothing of the venue");
}
