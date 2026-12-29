//! GAP 5: a quote is addressed by the id its mount minted, so any lane's dispatch can pull it.
//!
//! It was a TAG registry keyed on the dispatching series (the file keeps its name); tags are gone
//! (decision 0313) and a cancel names the id `place` answered, resolved by the mount's own index.

use vike_model::events::{CancelCause, OrderAccepted, OrderCanceled, OrderSubmitted};

use super::*;

/// One close of a mount trading leg B on venue B: leg B's bar there, then the mount's own (decision 0307 as amended
/// 2026-12-13: a declared mount decides only with every bar of its set).
fn close_hedged(h: &vike_core::CoreHandle, ts: i64) {
    close_bar_on(h, VENUE_B.word(), LEG_B, ts, PRICE_B);
    close_bar(h, LEG_A, ts, PRICE_A);
}

// ---------------------------------------------------------------------------------------------
// GAP 5 — the order's address keyed on the DISPATCHING series (then a tag, now an id)
// ---------------------------------------------------------------------------------------------

/// Place a quote from one series' dispatch and pull it by its id from another's. The mount is
/// always `(binance, LEG_A)`; `place_on`/`cancel_on` name the series whose bar drives each step.
///
/// Returns `(submissions, cancels)` as the CLIENT saw them — a cancel that never resolved shows up
/// as an EMPTY `cancels`, which is precisely the "quote left resting at the venue" failure.
fn run_quote(
    declare: bool,
    place_on: &'static str,
    cancel_on: &'static str,
) -> (Vec<(String, String)>, Vec<String>) {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let symbols = if declare { vec![MountLeg::same_venue(LEG_B)] } else { Vec::new() };
    let script = vec![(60_000, place_on, Act::PlaceQuote), (120_000, cancel_on, Act::CancelQuote)];
    let probe = Probe::new(&looks, script);
    let w = wires();
    let handle = spawn_core(engine(VENUE, LEG_A, w.client), config(mount(symbols, probe)));

    // a declared mount decides only with every bar of its set (decision 0307 as amended 2026-12-13): both legs close
    // at each instant, and the act rides the dispatch of the series it names
    let closing: &[&str] = if declare { &[LEG_B, LEG_A] } else { &[LEG_A] };
    for ts in [60_000, 120_000] {
        for symbol in closing {
            close_bar(&handle, symbol, ts, PRICE_A);
        }
    }
    handle.shutdown_and_join();

    let subs = w.submissions.lock().unwrap().clone();
    let cans = w.cancels.lock().unwrap().clone();
    (subs, cans)
}

fn assert_the_quote_was_pulled(subs: &[(String, String)], cans: &[String], how: &str) {
    assert_eq!(subs.len(), 1, "{how}: exactly one quote must reach the venue: {subs:?}");
    assert_eq!(
        cans,
        &[subs[0].0.clone()],
        "{how}: the quote ({}) must be CANCELED. An EMPTY list is the silent failure this \
         block exists for — the lookup missed, `drain_broker` did nothing, and a real order is \
         still resting at the venue with no error, no event and no ring line",
        subs[0].0
    );
}

/// **THE LOOKUP HALF.** A quote placed from the MOUNT's own series must be cancellable by its id
/// from a DECLARED LEG's dispatch.
///
/// Under tags this FAILED with `cancels == []`: the insert used the drain's `0|binance|BTCUSDT|q`
/// while the cancel, drained on leg B's bar, looked up `0|binance|ETHUSDT|q` — a key nothing ever
/// wrote. An id names one order of the mount whatever series drains the cancel.
#[test]
fn an_id_placed_on_the_mount_series_is_cancellable_from_a_leg_dispatch() {
    let (subs, cans) = run_quote(true, LEG_A, LEG_B);
    assert_the_quote_was_pulled(
        &subs,
        &cans,
        "placed on the mount's series, pulled from the leg's",
    );
}

/// **THE INSERT HALF.** The mirror: a quote placed from a DECLARED LEG's dispatch must be
/// cancellable by its id from the mount's own series.
///
/// Under tags this FAILED with `cancels == []` for the opposite reason — the insert was
/// `0|binance|ETHUSDT|q` (leg B's bar was draining) and the lookup `0|binance|BTCUSDT|q`. Together
/// with the test above, BOTH directions are pinned.
///
/// (The quote itself rests on the MOUNT's own symbol, leg A: it names `""`, and on a mount that
/// declares legs `""` is the mount's own whichever series dispatched — decision 0277's rule 1, one
/// broker plan step 12. It rested on the DRAIN's series, leg B, before that step.)
#[test]
fn an_id_placed_on_a_leg_dispatch_is_cancellable_from_the_mount_series() {
    let (subs, cans) = run_quote(true, LEG_B, LEG_A);
    assert_eq!(subs[0].1, LEG_A, "the quote rests on the MOUNT's own symbol: {subs:?}");
    assert_the_quote_was_pulled(
        &subs,
        &cans,
        "placed on the leg's series, pulled from the mount's",
    );
}

/// ⚠ THE BYTE-IDENTITY GUARD for the id index: a single-symbol mount places and pulls on its own
/// series across two dispatches, exactly as every shipped maker does.
///
/// It is what goes red if the mount's index ever resolves the mount slot wrongly (a lane draining
/// while the slot is taken, say), which would silently take EVERY maker's cancel by id down with it
/// rather than just the multi-symbol ones.
#[test]
fn a_single_symbol_mounts_id_round_trip_is_unchanged() {
    let (subs, cans) = run_quote(false, LEG_A, LEG_A);
    assert_the_quote_was_pulled(&subs, &cans, "single-symbol mount, own series both times");
}

/// ⚠ **`mass_cancel()` pulls the MOUNT's book, not the book the dispatch happened to be about.**
///
/// `LiveBrokerState::mass_cancel` is documented as "cancel ALL of THIS ENGINE's live orders", and
/// `runtime/cold/exit.rs`'s `(Some(v), symbol)` arm makes the VENUE the load-bearing half: it resolves that
/// venue's engine and mass-cancels the whole thing, using the symbol only to scope held exits and
/// conditional books. `drain_broker` stamped its own `venue`/`symbol` arguments onto the intent —
/// the DRAIN SERIES, which its doc explicitly says are not the mount's.
///
/// On the fill lane the drain series is the FILL's. So a maker calling `mass_cancel()` from inside
/// `on_fill` — the canonical use, pulling quotes on adverse selection — pulled the book of whichever
/// venue the fill arrived from. On a cross-venue mount that is routinely the HEDGE venue: its own
/// quotes stayed live at the maker venue while an unrelated book was cleared. The same class as
/// `a_same_venue_leg_reads_and_writes_the_same_book` and the old tag registry's bug — a verb keyed on
/// the drain instead of the mount — and the last verb still keyed that way.
///
/// NON-VACUOUS in both directions, which is why both halves are asserted. The resting quote is
/// placed on the MAKER venue and the fill is delivered on the HEDGE venue precisely so the two
/// candidate venues differ: pre-fix the maker's cancel list is EMPTY (the real order keeps resting,
/// silently — no error, no event) and the hedge's engine is the one pulled. A same-venue fill would
/// make both readings agree by accident and prove nothing.
#[test]
fn mass_cancel_pulls_the_mounts_book_not_the_drains() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe::new(&looks, vec![(60_000, LEG_A, Act::QuoteAndHedge)]).mass_cancelling();
    let maker = wires();
    let hedge = wires();

    let handle = spawn_core_multi(
        engine(VENUE, LEG_A, maker.client),
        vec![(1_000_000.0, engine(VENUE_B, LEG_B, hedge.client))],
        config(mount(vec![MountLeg::at(LEG_B, VENUE_B)], probe)),
    );

    // A resting LIMIT on the mount's OWN venue, then ACCEPT it.
    //
    // ⚠ The accept is load-bearing, and it is the one place this fixture differs from its
    // cancel-by-id siblings above. `Engine::mass_cancel_with_intent` collects
    // `registry.filter(|mo| mo.status.is_live())`, and a SUBMITTED order is not live — so without an
    // accept the engine finds nothing to pull and BOTH venues' cancel lists come back empty, which
    // looks exactly like the bug this test is for. A cancel by id has no such filter, which is why
    // those tests need no accept and this one does.
    close_hedged(&handle, 60_000);
    let maker_order_client_ids = wait_for_submissions(&maker.submissions, 1);
    let hedge_order_client_ids = wait_for_submissions(&hedge.submissions, 1);
    let event = handle.event_sender();
    event
        .blocking_send(Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(
                maker_order_client_ids[0].as_str(),
            ),
            venue_order_id: None,
            timestamp: 1,
        }))
        .unwrap();

    // ...then a fill on the HEDGE venue. This is the dispatch whose drain venue differs from the
    // mount's, and the only place the two spellings could diverge.
    //
    // ⚠ ATTRIBUTED to the hedge order's own order client id, which is required rather than tidy: `Act::SeedLegs`
    // documents why — `dispatch_applied_fills` routes by minted order client id and falls back to a
    // `(venue, symbol)` match that knows nothing about declared legs, so an UNattributed leg-B fill
    // never reaches a mount whose own symbol is leg A. With `fill("")` this test ran to green
    // assertions having never entered `on_fill` at all.
    event
        .blocking_send(Event::Fill(fill(
            &hedge_order_client_ids[0],
            VENUE_B.word(),
            LEG_B,
            -1,
            -POS_B,
            PRICE_B,
        )))
        .unwrap();
    close_hedged(&handle, 120_000);
    handle.shutdown_and_join();

    let maker_submits = maker.submissions.lock().unwrap().clone();
    let maker_cancels = maker.cancels.lock().unwrap().clone();
    let hedge_cancels = hedge.cancels.lock().unwrap().clone();
    // ⚠ The FIRST thing asserted, because everything below is vacuous without it: if `on_fill` never
    // ran, `mass_cancel()` was never called and both cancel lists are empty for a reason that has
    // nothing to do with routing. An earlier draft of this test sat in exactly that state.
    let lanes: Vec<&str> = looks.lock().unwrap().iter().map(|l| l.lane).collect();
    assert!(
        lanes.contains(&"fill"),
        "fixture: the {VENUE_B} fill must reach `on_fill`, or `mass_cancel()` was never called and \
         this test asserts nothing: lanes={lanes:?}"
    );

    // Fixture check first: the quote this test is about must actually have reached the maker venue,
    // or "it got cancelled" and "it was never placed" are the same observation.
    assert!(
        maker_submits.iter().any(|(_, symbol)| symbol == LEG_A),
        "fixture: the quote must rest on {VENUE}: {maker_submits:?}"
    );
    assert!(
        !maker_cancels.is_empty(),
        "mass_cancel() during a {VENUE_B} fill must pull the MOUNT's book on {VENUE} — an empty \
         cancel list is the pre-fix behaviour, where a REAL quote stays resting with no error and \
         no event: maker_submits={maker_submits:?} hedge_cancels={hedge_cancels:?}"
    );
    assert!(
        hedge_cancels.is_empty(),
        "...and NOT the book of the venue the fill happened to arrive on: {hedge_cancels:?}"
    );
}

/// ⚠ **A DECLARED CROSS-VENUE LEG'S FILL MUST REACH `on_fill`.** It did not.
///
/// `runtime/cold/assemble.rs`'s `assemble_core` arms each extra engine's applied-fill capture with
/// `mounts.iter().flatten().any(|m| m.venue == e.venue)` — the mount's OWN series venue, and
/// nothing else. Its own comment says "only when a mount TRADES their venue", which is the right
/// rule; the code implemented a narrower one. A mount that declares `MountLeg::at(symbol, other)` —
/// the shape an xEMM hedge requires by construction — therefore left the hedge engine's capture
/// DISARMED.
///
/// The failure is silent and asymmetric: the hedge engine folds the fill into its account
/// normally, so positions and PnL stay correct, but it records no `AppliedFill`. With nothing
/// buffered, `dispatch_applied_fills` delivers nothing and `Strategy::on_fill` never runs for that
/// leg. A cross-venue maker is never told its hedge filled — no error, no event, no ring line —
/// while its own inventory view silently diverges from the account the venue agrees with.
///
/// ⚠ WHY IT SURVIVED: no test in the workspace paired `spawn_core_multi` with a hook assertion on a
/// SECONDARY engine's venue. Every existing multi-engine test either mounts nothing on the extra
/// venue or never asks whether the hook ran, so the path had never been executed once.
///
/// FAILS ON THE PRE-FIX CODE at the first assertion, with `lanes == ["bar", "bar"]` — the hook
/// simply never runs. The read assertions after it are what prove the delivery is also CORRECT and
/// not merely present.
#[test]
fn a_cross_venue_leg_fill_reaches_on_fill() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe::new(&looks, vec![(60_000, LEG_A, Act::QuoteAndHedge)]);
    let maker = wires();
    let hedge = wires();

    let handle = spawn_core_multi(
        engine(VENUE, LEG_A, maker.client),
        vec![(1_000_000.0, engine(VENUE_B, LEG_B, hedge.client))],
        config(mount(vec![MountLeg::at(LEG_B, VENUE_B)], probe)),
    );

    close_hedged(&handle, 60_000);
    let hedge_order_client_ids = wait_for_submissions(&hedge.submissions, 1);
    // Price leg B in its own band, so a read that answered about leg A is identifiable.
    close_bar_on(&handle, VENUE_B.word(), LEG_B, 90_000, PRICE_B);
    handle
        .event_sender()
        .blocking_send(Event::Fill(fill(
            &hedge_order_client_ids[0],
            VENUE_B.word(),
            LEG_B,
            -1,
            -POS_B,
            PRICE_B,
        )))
        .unwrap();
    close_hedged(&handle, 120_000);
    handle.shutdown_and_join();

    let out = looks.lock().unwrap().clone();
    let lanes: Vec<&str> = out.iter().map(|l| l.lane).collect();
    assert!(
        lanes.contains(&"fill"),
        "a fill on the DECLARED leg's venue ({VENUE_B}) must reach `on_fill`. lanes={lanes:?} — \
         `[\"bar\", \"bar\"]` is the pre-fix signature: the hedge engine's `collect_applied_fills` \
         was never armed, so the fill was folded into the account and never delivered"
    );

    // ...and the delivery is CORRECT, not merely present: the hook's per-symbol reads must answer
    // about the instrument NAMED, which is the law the rest of this file establishes.
    let l = last_of(&out, "fill");
    assert_eq!(l.pos_b, POS_B, "position({LEG_B}) inside the hedge leg's own fill: {l:?}");
    assert!(
        (50.0..100.0).contains(&l.price_b),
        "price({LEG_B}) = {} must sit in leg B's band — outside it means the read answered about \
         leg A: {l:?}",
        l.price_b
    );
}

/// ⚠ **THE ORDER-EVENT HALF of the cross-venue capture flag** — and the reason it looked broken for
/// a while when it is not.
///
/// `crates/vike-execution/src/execution_engine/mod.rs`'s `order_events` is gated by the SAME
/// `collect_applied_fills` flag the fill lane uses, so a declared cross-venue leg's lifecycle events
/// were lost by the identical mechanism and are repaired by the identical one-line arming fix. This
/// asserts that second lane directly, so a future narrowing of that condition cannot silently
/// re-break one of the two.
///
/// ⚠ **`Event::OrderSubmitted` FIRST IS LOAD-BEARING**, and omitting it is why an earlier version of
/// this test failed against a correct runtime. `OrderRecord::new` starts at `Initialized`, and
/// nothing local publishes `OrderSubmitted` — the echo comes FROM THE ADAPTER, and `ProbeClient`
/// implements only `submit`/`cancel`. `order.rs`'s `transition` allows `OrderAccepted` only from
/// `Submitted`, so without the prefix `mo.apply` returns `Err(OrderTransitionError)` and
/// `on_event` takes its `Fold::Dropped` path — which sits ABOVE the capture block, making the flag's
/// value irrelevant and the whole lane untestable. `crates/vike-core/src/runtime/tests/apply.rs`'s
/// `fill_events` carries the same warning for the same reason.
///
/// The drop is also SILENT for the accept hop specifically: `is_kill_terminal(Initialized)` is
/// false, so no counter moves and nothing is logged. Only the cancel bumps
/// `closing_events_dropped_order_still_live`. That asymmetry is what made the earlier failure read as a runtime
/// bug rather than a fixture one.
///
/// ⚠ Note the already-passing `on_order_event_reads_are_symbol_addressed_on_a_declared_mount` proves
/// nothing about this path: it drives a RiskGate/undeclared REFUSAL, i.e. the `Denied` push inside
/// `gate_and_register`, which never touches the FSM at all.
///
/// FAILS with the arming fix reverted, with no `"order_event"` lane at all.
#[test]
fn a_cross_venue_leg_order_event_reaches_on_order_event() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe::new(&looks, vec![(60_000, LEG_A, Act::QuoteAndHedge)]);
    let maker = wires();
    let hedge = wires();

    let handle = spawn_core_multi(
        engine(VENUE, LEG_A, maker.client),
        vec![(1_000_000.0, engine(VENUE_B, LEG_B, hedge.client))],
        config(mount(vec![MountLeg::at(LEG_B, VENUE_B)], probe)),
    );

    close_hedged(&handle, 60_000);
    let hedge_order_client_ids = wait_for_submissions(&hedge.submissions, 1);

    // The full adapter sequence: Initialized -> Submitted -> Accepted -> Canceled. Every real
    // adapter emits `[OrderSubmitted, OrderAccepted|OrderRejected]` synchronously at submit.
    let event = handle.event_sender();
    event
        .blocking_send(Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(
                hedge_order_client_ids[0].as_str(),
            ),
            timestamp: 0,
        }))
        .unwrap();
    event
        .blocking_send(Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(
                hedge_order_client_ids[0].as_str(),
            ),
            venue_order_id: None,
            timestamp: 1,
        }))
        .unwrap();
    event
        .blocking_send(Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(
                hedge_order_client_ids[0].as_str(),
            ),
            timestamp: 2,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }))
        .unwrap();
    close_hedged(&handle, 120_000);
    handle.shutdown_and_join();

    let lanes: Vec<&str> = looks.lock().unwrap().iter().map(|l| l.lane).collect();
    assert!(
        lanes.contains(&"order_event"),
        "a lifecycle event on the DECLARED leg's venue ({VENUE_B}) must reach `on_order_event` — \
         without it a strategy believes a hedge is still resting when the venue has already \
         canceled it. lanes={lanes:?}"
    );
}

/// ⚠ **A `same_venue` DECLARED LEG LIVES ON THE MOUNT'S VENUE — both halves must say so.**
///
/// `hot/views.rs`'s `leg_venue` names this test as its gate. The test did not exist: the doc
/// landed and the test did not, so the rule had no regression protection — and writing it found
/// that the rule itself was wrong.
///
/// The original defect was a DISAGREEMENT: the read side fell back to the mount's venue, the write
/// side to the drain's. `leg_venue` unified both onto the DRAIN's venue, which makes them agree and
/// leaves both WRONG. `MountLeg::same_venue` is documented as "a leg on the mount's OWN venue", so
/// during a foreign-venue fill that leg resolved to a book it was never declared on. Measured, with
/// `LEG_C` seeded to 11.0 on `binance` and the fill arriving on `bybit`:
///
/// ```text
///   read:   position(SOLUSDT) == 0.0      resolved against bybit, which holds none
///   write:  SOLUSDT order      -> bybit   an exchange the mount never named
/// ```
///
/// ⚠ The write half is the serious one: a REAL order routed to the wrong exchange, with no error.
///
/// NON-VACUOUS in both directions, which is why BOTH halves are asserted and why the fill is
/// delivered on `bybit` — that is the only dispatch whose venue differs from the mount's, so a
/// same-venue fill would make every spelling agree by accident. Agreement alone proves nothing
/// here: the pre-fix code already had it, which is exactly how it passed review.
///
/// ⚠ Reachable only because of the cross-venue capture fix — before it, `on_fill` never ran for a
/// declared foreign leg at all, so this gate could not have been written even by someone who tried.
/// That is the likeliest reason it never was.
///
/// The READ half is the mount's share since a strategy sees only its own (the owner's ruling of 2026-12-23): the
/// `binance` seed of `LEG_C` is no order of the mount's, so the leg's share holds none of it and both reads below are
/// `0.0`. `non_dispatch_lanes.rs`'s `a_declared_legs_position_is_its_row_not_the_accounts` reads the same-venue leg's
/// row off `binance` during a `bybit` fill with the mount's own fill in it.
#[test]
fn a_same_venue_leg_reads_and_writes_the_same_book() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe =
        Probe::new(&looks, vec![(60_000, LEG_A, Act::QuoteAndHedge)]).submitting_on_fill(LEG_C);
    let maker = wires();
    let hedge = wires();

    let legs = vec![MountLeg::at(LEG_B, VENUE_B), MountLeg::same_venue(LEG_C)];
    let handle = spawn_core_multi(
        engine(VENUE, LEG_A, maker.client),
        vec![(1_000_000.0, engine(VENUE_B, LEG_B, hedge.client))],
        config(mount(legs, probe)),
    );
    // every bar of the mount's set closes at each instant, the same-venue leg's too (decision 0307 as amended
    // 2026-12-13: a declared mount decides only with all of them)
    let close_all = |ts: i64| {
        close_bar(&handle, LEG_C, ts, PRICE_C);
        close_hedged(&handle, ts);
    };

    // Seed the MOUNT's venue's ACCOUNT with a position in the same-venue leg: no order of the mount's (routed by
    // venue, it needs no attribution and never enters `on_fill`), so the mount's share of the leg holds none of it.
    handle
        .event_sender()
        .blocking_send(Event::Fill(fill("", VENUE.word(), LEG_C, 1, POS_C, PRICE_C)))
        .unwrap();
    close_all(60_000);
    let hedge_order_client_ids = wait_for_submissions(&hedge.submissions, 1);

    // ...then a fill on the HEDGE venue: the one dispatch whose venue differs from the mount's.
    handle
        .event_sender()
        .blocking_send(Event::Fill(fill(
            &hedge_order_client_ids[0],
            VENUE_B.word(),
            LEG_B,
            -1,
            -POS_B,
            PRICE_B,
        )))
        .unwrap();
    close_all(120_000);
    handle.shutdown_and_join();

    let out = looks.lock().unwrap().clone();
    // The outside seed moved the account, never the mount's share: the bar lane and the fill lane read the share.
    let last_bar = last_of(&out, "bar");
    assert_eq!(
        last_bar.pos_c, 0.0,
        "position({LEG_C}) is the mount's share, which the outside {LEG_C} seed does not move; \
         {POS_C} is the account's. looks={out:#?}"
    );

    let l = last_of(&out, "fill");
    assert_eq!(
        l.pos_c, 0.0,
        "position({LEG_C}) read during a {VENUE_B} fill is the mount's share too; {POS_C} is the \
         account's: {l:?}"
    );

    // The WRITE half, and the one that moves real money.
    let maker_sent: Vec<String> =
        maker.submissions.lock().unwrap().iter().map(|(_, s)| s.clone()).collect();
    let hedge_sent: Vec<String> =
        hedge.submissions.lock().unwrap().iter().map(|(_, s)| s.clone()).collect();
    assert!(
        maker_sent.iter().any(|s| s == LEG_C),
        "the {LEG_C} order must route to {VENUE}, the mount's own venue: \
         maker={maker_sent:?} hedge={hedge_sent:?}"
    );
    assert!(
        !hedge_sent.iter().any(|s| s == LEG_C),
        "...and NOT to {VENUE_B} — routing a declared same-venue leg's order to the venue a fill \
         happened to arrive from sends a REAL order to an exchange the mount never named: \
         hedge={hedge_sent:?}"
    );
}

/// ⚠ **AN UNATTRIBUTED EVENT ON A DECLARED CROSS-VENUE LEG REACHES NO STRATEGY** — in BOTH lanes, by
/// decision 0116 (an unattributed fill reaches no strategy).
///
/// This test used to pin the opposite: when no mount minted an order's order client id, `dispatch_applied_fills`
/// and `dispatch_order_events` fell back to a `(venue, symbol)` scan that was taught to read a
/// mount's declared legs (`CoreThread::mount_owning`), so a LIQUIDATION on the hedge venue reached
/// the mount's `on_fill`. The fallback is gone: a liquidation, an operator ticket or a reconcile-
/// adopted order is not an order the strategy caused, and handing it to a strategy made shipped
/// strategies answer it with real orders. The fill still folds into the ACCOUNT, and a strategy's
/// `broker.position(leg)` on the next hook reads its own share, which holds none of it (a strategy sees
/// only its own share, the owner's ruling of 2026-12-23).
///
/// NON-VACUOUS: the fill carries an EMPTY order client id and lands on the DECLARED LEG's venue and symbol,
/// exactly the shape the old fallback delivered. The snapshot wait proves the account really took it
/// before the next bar is read, so the absence of an `on_fill` is not "the fill never happened".
#[test]
fn an_unattributed_fill_on_a_declared_leg_reaches_no_mount() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe::new(&looks, vec![]);
    let maker = wires();
    let hedge = wires();

    let handle = spawn_core_multi(
        engine(VENUE, LEG_A, maker.client),
        vec![(1_000_000.0, engine(VENUE_B, LEG_B, hedge.client))],
        config(mount(vec![MountLeg::at(LEG_B, VENUE_B)], probe)),
    );
    let cell = handle.snapshot_cell();

    close_hedged(&handle, 60_000);
    // A fill on the DECLARED leg's venue that NO mount minted — an empty order client id is the shape a
    // liquidation, an operator ticket or a reconcile-adopted order arrives with.
    handle
        .event_sender()
        .blocking_send(Event::Fill(fill("", VENUE_B.word(), LEG_B, -1, -POS_B, PRICE_B)))
        .unwrap();
    crate::kit::handle::wait_for_snapshot(&cell, 10, "the account to fold the leg fill", |s| {
        s.portfolio
            .venues
            .iter()
            .any(|v| v.positions.iter().any(|p| p.symbol == LEG_B && p.size == POS_B))
    });
    close_hedged(&handle, 120_000);
    handle.shutdown_and_join();

    let out = looks.lock().unwrap().clone();
    let lanes: Vec<&str> = out.iter().map(|l| l.lane).collect();
    assert!(
        !lanes.contains(&"fill"),
        "an unattributed fill on the declared leg ({VENUE_B}/{LEG_B}) must reach NO `on_fill`: \
         the strategy did not cause it. lanes={lanes:?}"
    );
    let l = last_of(&out, "bar");
    assert_eq!(
        l.pos_b, 0.0,
        "...and the account took it (the snapshot wait above), while the strategy's share holds none of \
         it: {l:?}"
    );
}
