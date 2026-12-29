//! GAPS 3 and 4: non-dispatch lanes read declared legs, and a cross-venue leg reads its own engine.

use vike_execution::StreamStatusUpdate;

use super::*;

// ---------------------------------------------------------------------------------------------
// GAP 3 — the non-dispatch lanes carried EMPTY per-symbol tables
// ---------------------------------------------------------------------------------------------

/// Open both legs on ONE venue, then poke the three lanes that carry no series of their own.
///
/// `declare` is the knob the byte-identity guard flips: with an empty declaration this is an
/// ordinary single-symbol mount and every table must stay empty. Everything else — the bars, the
/// fills, the status poke — is identical between the two runs on purpose, so the guard compares
/// like with like.
fn run_same_venue(declare: bool) -> Vec<Look> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let symbols = if declare { vec![MountLeg::same_venue(LEG_B)] } else { Vec::new() };
    // Undeclared, the seed sends both orders on the mount's own symbol, which the drain used to make
    // of `SeedLegs` itself before it refused another symbol: the same two order client ids, the same fills.
    let seed = if declare { Act::SeedLegs } else { Act::SeedOwn };
    let probe = Probe::new(
        &looks,
        vec![
            (60_000, LEG_A, seed),
            (120_000, LEG_A, Act::Nothing),
            (180_000, LEG_A, Act::SubmitUndeclared),
        ],
    );
    let w = wires();
    let handle = spawn_core(engine(VENUE, LEG_A, w.client), config(mount(symbols, probe)));

    // Bar 1 prices leg A and buffers both legs' orders (leg A first, leg B second, in push order). Leg B's bar of the
    // same close comes with it: a declared mount decides only with every bar of its set (decision 0307 as amended
    // 2026-12-13), and an undeclared one never hears it.
    close_bar(&handle, LEG_B, 60_000, PRICE_B);
    close_bar(&handle, LEG_A, 60_000, PRICE_A);
    // Leg B's own bar prices it in its own band. A declared mount also RECEIVES this one (scripted
    // to do nothing); an undeclared mount does not — but the mark/price-board write happens either
    // way, which is what keeps the two runs comparable.
    close_bar(&handle, LEG_B, 120_000, PRICE_B);
    // …and leg A's bar closing with it, which its moment waits for (decision 0307): the two fold as one, so leg B's
    // price is on the board before the hooks below read it. The bar is scripted to do nothing.
    close_bar(&handle, LEG_A, 120_000, PRICE_A);

    let order_client_ids = wait_for_submissions(&w.submissions, 2);

    // The venue reports both orders filled — ATTRIBUTED, by the order client ids just observed. Leg B's fill is
    // what makes the mount's own symbol a NON-dispatching one on the fill lane.
    let event = handle.event_sender();
    event
        .blocking_send(Event::Fill(fill(
            &order_client_ids[0],
            VENUE.word(),
            LEG_A,
            1,
            POS_A,
            PRICE_A,
        )))
        .unwrap();
    event
        .blocking_send(Event::Fill(fill(
            &order_client_ids[1],
            VENUE.word(),
            LEG_B,
            -1,
            -POS_B,
            PRICE_B,
        )))
        .unwrap();

    // A feed-health transition on the mount's OWN pair — no series, no price, just the hook.
    handle
        .tick_sender()
        .stream_status(StreamStatusUpdate {
            venue: VENUE,
            symbol: LEG_A.into(),
            stream: vike_model::StreamWord::Lane(vike_model::StreamLabel::Trades),
            status: FeedStatus::Disconnected,
        })
        .unwrap();

    // Bar 3 asks for an UNDECLARED symbol: refused, and the refusal comes back as a `Denied` order
    // event whose dispatch symbol is neither leg (leg B's bar of that close with it, as at bar 1).
    close_bar(&handle, LEG_B, 180_000, PRICE_B);
    close_bar(&handle, LEG_A, 180_000, PRICE_A + 1.0);
    handle.shutdown_and_join();

    looks.lock().unwrap().clone()
}

/// **THE `on_fill` GATE.** A declared mount's `position`/`price` inside `on_fill` must answer about
/// the symbol NAMED, not about the symbol that filled.
///
/// FAILS ON THE PRE-CHANGE CODE: `dispatch_applied_fills` built its `LiveBroker` with
/// `positions: Vec::new(), prices: Vec::new()`, so on leg B's fill `position(LEG_A)` fell through to
/// the `af.position_after` scalar and returned **leg B's** signed size (`POS_B` — opposite sign AND
/// a different magnitude), while `price(LEG_A)` returned leg B's price, outside leg A's band.
///
/// `on_fill` is where a hedging strategy decides how much of the other leg it still owes, so this
/// was the wrong number arriving in the one hook whose entire job is inventory.
#[test]
fn on_fill_reads_are_symbol_addressed_on_a_declared_mount() {
    let looks = run_same_venue(true);
    let fills: Vec<&Look> = looks.iter().filter(|l| l.lane == "fill").collect();
    assert_eq!(fills.len(), 2, "both legs' fills must reach the mount: {looks:#?}");
    // The SECOND fill is leg B's — the dispatch whose scalar describes the OTHER instrument.
    let l = fills[1];
    assert_eq!(
        l.pos_a, POS_A,
        "position({LEG_A}) during leg B's fill must be leg A's own ({POS_A}); {} is leg B's, i.e. \
         the answer came from the dispatching scalar: {l:?}",
        l.pos_a
    );
    assert_eq!(l.pos_b, POS_B, "position({LEG_B}) is the filling leg's own: {l:?}");
    assert!(
        (100.0..200.0).contains(&l.price_a),
        "price({LEG_A}) = {} is outside leg A's band — a price answered about leg B: {l:?}",
        l.price_a
    );
    assert!((50.0..100.0).contains(&l.price_b), "price({LEG_B}) stays in leg B's band: {l:?}");
}

/// **THE `on_order_event` GATE**, and the sharpest one: here the dispatching symbol is NEITHER leg
/// (it is the undeclared symbol the order path refused), so the scalar fallback describes an
/// instrument the account holds nothing in.
///
/// FAILS ON THE PRE-CHANGE CODE with `position(LEG_A) == 0.0` and `position(LEG_B) == 0.0`: the
/// tables were empty and the scalar was `position_size_of(SOLUSDT)`. A position manager reacting to
/// a rejection by re-reading its inventory would have seen a FLAT book and re-entered.
#[test]
fn on_order_event_reads_are_symbol_addressed_on_a_declared_mount() {
    let looks = run_same_venue(true);
    let l = last_of(&looks, "order_event");
    assert_eq!(l.pos_a, POS_A, "position({LEG_A}) inside on_order_event: {l:?}");
    assert_eq!(l.pos_b, POS_B, "position({LEG_B}) inside on_order_event: {l:?}");
    assert!((100.0..200.0).contains(&l.price_a), "price({LEG_A}) inside on_order_event: {l:?}");
    assert!((50.0..100.0).contains(&l.price_b), "price({LEG_B}) inside on_order_event: {l:?}");
}

/// **THE `on_feed_status` GATE.** A feed death is precisely when a two-leg strategy asks what it is
/// still holding on the OTHER leg — and that read was the dispatching leg's.
///
/// FAILS ON THE PRE-CHANGE CODE with `position(LEG_B) == POS_A`: the status update names the mount's
/// OWN pair, so the empty table sent `position(ETHUSDT)` to leg A's scalar — a strategy pulling
/// quotes on a disconnect saw itself LONG 3 of a leg it is SHORT 7 of.
#[test]
fn on_feed_status_reads_are_symbol_addressed_on_a_declared_mount() {
    let looks = run_same_venue(true);
    let l = last_of(&looks, "feed_status");
    assert_eq!(
        l.pos_b, POS_B,
        "position({LEG_B}) inside on_feed_status must be leg B's ({POS_B}); {} is leg A's: {l:?}",
        l.pos_b
    );
    assert_eq!(l.pos_a, POS_A, "position({LEG_A}) inside on_feed_status: {l:?}");
    assert!((50.0..100.0).contains(&l.price_b), "price({LEG_B}) inside on_feed_status: {l:?}");
}

/// ⚠ THE BYTE-IDENTITY GUARD for every lane above: a mount that declared NOTHING names no leg. Its universe is its
/// own symbol alone, so leg B has no id (`OrderBroker::symbol`) and the probe names it by the first id past the
/// universe, which every lane answers EMPTY — even though the ENGINE genuinely holds a position in leg B.
///
/// It FAILS on the tempting over-reach — building the universe or the tables from the ENGINE's symbols instead of
/// from `Mount::symbols` — because the account here really does hold leg B (the second injected fill names it), so
/// leg B would get an id and its read would start returning `POS_B`. (Before ids every name read the dispatch scalar
/// on such a mount, so this guard compared two names' reads; an id past the universe names nothing.)
#[test]
fn an_undeclared_mount_names_no_leg_and_reads_none() {
    let looks = run_same_venue(false);
    for l in &looks {
        assert_eq!(
            (l.pos_b, l.price_b),
            (0.0, 0.0),
            "an undeclared mount names no leg B, so its read is past the universe and empty: {l:?}"
        );
    }
    assert!(
        looks.iter().any(|l| l.lane == "fill"),
        "the sweep must observe a NON-bar lane, else it holds vacuously over the one lane that \
         always had tables: {looks:#?}"
    );
    assert!(
        looks.iter().any(|l| l.lane == "feed_status"),
        "...and the feed-status lane too: {looks:#?}"
    );
}

// ---------------------------------------------------------------------------------------------
// GAP 4 — a declared leg resolved against the DISPATCHING venue's engine
// ---------------------------------------------------------------------------------------------

/// **THE CROSS-VENUE GATE.** A leg declared with `MountLeg::at(symbol, other_venue)` must report THAT
/// venue's book.
///
/// FAILS ON THE PRE-CHANGE CODE: `push_view` read every leg out of `self.engine(engine_index)` — the
/// DISPATCHING venue's engine, i.e. the maker's — so `position(LEG_B)` was `0.0` (the maker engine
/// holds no hedge position) and `price(LEG_B)` was leg A's bar close (the maker engine cannot price
/// the hedge symbol at all, so no price row was written and the read fell through to the dispatch
/// scalar). An xEMM maker reading its hedge inventory through the `OrderBroker` seam therefore saw itself
/// permanently unhedged; the cross-exchange maker works around it by folding the hedge leg from its
/// own `on_fill` stream, which is why the defect survived this long.
///
/// It is also the byte-identity companion for the SAME-venue case: a `MountLeg::same_venue` leg
/// still resolves the mount's own engine, which the `on_fill`/`on_feed_status` gates above exercise
/// (they read a same-venue leg and expect the mount engine's numbers).
///
/// The POSITION half is the mount's share since a strategy sees only its own (the owner's ruling of 2026-12-23): the
/// hedge venue's fill here is no order of the mount's, so its share of leg B holds none of it and reads `0.0`.
/// [`a_declared_legs_position_is_its_row_not_the_accounts`] pins the leg's row on its own venue with the mount's own
/// fill there.
#[test]
fn a_cross_venue_leg_reads_its_own_venues_engine() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe::new(&looks, Vec::new());
    let maker = wires();
    let hedge = wires();

    let handle = spawn_core_multi(
        engine(VENUE, LEG_A, maker.client),
        vec![(1_000_000.0, engine(VENUE_B, LEG_B, hedge.client))],
        config(mount(vec![MountLeg::at(LEG_B, VENUE_B)], probe)),
    );

    // The hedge venue's book: a position and a price, BOTH only on venue B's engine. The maker
    // engine is left holding nothing in leg B and pricing nothing in it, so an answer of `0.0` or of
    // leg A's price is unambiguously the maker engine's.
    handle
        .event_sender()
        .blocking_send(Event::Fill(fill("", VENUE_B.word(), LEG_B, -1, -POS_B, PRICE_B)))
        .unwrap();
    close_bar_on(&handle, VENUE_B.word(), LEG_B, 60_000, PRICE_B);
    // Now the MAKER venue's own bar — the dispatch the probe reads from.
    close_bar(&handle, LEG_A, 60_000, PRICE_A);
    handle.shutdown_and_join();

    let out = looks.lock().unwrap().clone();
    let l = last_of(&out, "bar");
    assert_eq!(
        l.pos_b, 0.0,
        "position({LEG_B}) is the mount's share of it, which an outside fill on {VENUE_B} does not \
         move; {POS_B} is the account's: {l:?}"
    );
    assert!(
        (50.0..100.0).contains(&l.price_b),
        "price({LEG_B}) = {} must come from {VENUE_B}'s price board; leg A's band means the maker \
         engine answered — or could not, and the dispatch scalar did: {l:?}",
        l.price_b
    );
    // The mount's own leg is untouched by any of this.
    assert_eq!(l.pos_a, 0.0, "the maker leg was never filled: {l:?}");
    assert!((100.0..200.0).contains(&l.price_a), "price({LEG_A}) is the maker bar's close: {l:?}");
}

/// **A DECLARED LEG'S POSITION IS ITS ROW OF THE MOUNT'S LEDGER, NOT THE ACCOUNT'S** (the strategy-sees-own-share
/// spec's §1, its declared-leg row): a mount on `binance` with a leg on `bybit` and a same-venue leg buys and sells
/// one order per row and each fills; then an outside fill on each instrument moves the account and no share. Every
/// lane reads the mount's own rows, each on the venue its orders go to: on the next bar, and inside the `bybit` leg's
/// own fill, where the same-venue leg is still read off `binance`'s row and the filling leg off the row the fill folded.
///
/// FAILS ON THE PRE-CHANGE CODE: every read was the account's (`Engine::position_size_of_key` through `push_view` and
/// `StepLegQuotes`, `AppliedFill::position_after` on the fill lane): 2, -5 and 7 where the shares are 3, -7 and 11.
#[test]
fn a_declared_legs_position_is_its_row_not_the_accounts() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe::new(&looks, vec![(60_000, LEG_A, Act::SeedThree)]);
    let maker = wires();
    let hedge = wires();
    let legs = vec![MountLeg::at(LEG_B, VENUE_B), MountLeg::same_venue(LEG_C)];
    let handle = spawn_core_multi(
        engine(VENUE, LEG_A, maker.client),
        vec![(1_000_000.0, engine(VENUE_B, LEG_B, hedge.client))],
        config(mount(legs, probe)),
    );
    let close_all = |ts: i64| {
        close_bar(&handle, LEG_C, ts, PRICE_C);
        close_bar_on(&handle, VENUE_B.word(), LEG_B, ts, PRICE_B);
        close_bar(&handle, LEG_A, ts, PRICE_A);
    };
    close_all(60_000);
    let own = wait_for_submissions(&maker.submissions, 2);
    let hedged = wait_for_submissions(&hedge.submissions, 1);

    let event = handle.event_sender();
    let send = |f: FillEvent| event.blocking_send(Event::Fill(f)).unwrap();
    // the mount's own fills, one per row
    send(fill(&own[0], VENUE.word(), LEG_A, 1, POS_A, PRICE_A));
    send(fill(&own[1], VENUE.word(), LEG_C, 1, POS_C, PRICE_C));
    // the outside fills: no order of the mount's, so its shares hold none of them (each its own trade id, its side
    // the other way)
    send(fill("", VENUE.word(), LEG_A, -1, 1.0, PRICE_A));
    send(fill("", VENUE.word(), LEG_C, -1, 4.0, PRICE_C));
    send(fill("", VENUE_B.word(), LEG_B, 1, 2.0, PRICE_B));
    // ...and last the cross-venue leg's own fill: the one dispatch on `bybit`
    send(fill(&hedged[0], VENUE_B.word(), LEG_B, -1, -POS_B, PRICE_B));
    close_all(120_000);
    handle.shutdown_and_join();

    let out = looks.lock().unwrap().clone();
    let shares = (POS_A, POS_B, POS_C);
    let l = last_of(&out, "bar");
    assert_eq!((l.pos_a, l.pos_b, l.pos_c), shares, "the next bar reads the shares: {out:#?}");
    let l = last_of(&out, "fill");
    assert_eq!(
        (l.pos_a, l.pos_b, l.pos_c),
        shares,
        "inside the {VENUE_B} leg's fill: the own and the same-venue legs off {VENUE}'s rows, the \
         filling leg off the row it folded: {out:#?}"
    );
}
