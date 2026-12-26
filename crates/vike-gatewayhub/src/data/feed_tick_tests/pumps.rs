//! The shared hub over a scripted pump: one pump per key, its cap, its death and the real table.

use super::*;
use crate::data::venues::MarketDataEngines;

/// **Two sessions of one symbol share ONE venue pump**; another symbol is another pump.
#[test]
fn sessions_naming_the_same_key_share_one_pump_and_others_start_their_own() {
    let (hub, script) = scripted_hub(8);
    let (a, b) = (sink(), sink());
    let _la = hub.join("binance", "BTCUSDT", a.clone()).expect("first");
    let _lb = hub.join("binance", "BTCUSDT", b.clone()).expect("second");
    assert_eq!(spawned(&script), 1, "the second session joined the running pump");
    assert_eq!(hub.running(), 1);

    sender(&script, 0)
        .quote(QuoteUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            quote: quote_tick("BTCUSDT", 1.0),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("the pump's channel is open");
    wait_for(WAIT_FOR, "both sessions to hear the quote", || {
        a.recorded().len() == 2 && b.recorded().len() == 2
    });

    let _other_symbol = hub.join("binance", "ETHUSDT", sink()).expect("symbol");
    assert_eq!(spawned(&script), 2);
    assert_eq!(hub.running(), 2);
}

/// A cell of `tick` (a perpetual's grid as the venue's list states it).
fn cell(tick: f64) -> GridCell {
    GridCell::new(vike_model::SymbolProperties {
        tick_size: tick,
        step_size: 0.001,
        ..Default::default()
    })
}

/// **A pump's book is started on its symbol's grid cell, and the sessions of the symbol share it** (G4-b): no session
/// names a grid; the hub asks its lender for the cell of `(venue, symbol)` and the venue pump is held on that tick.
#[test]
fn a_pumps_book_is_started_on_its_symbols_grid_cell() {
    let lent = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::clone(&lent);
    let (hub, script) = lending_hub(move |venue, symbol| {
        asked.lock().unwrap_or_else(PoisonError::into_inner).push(format!("{venue} {symbol}"));
        Ok(cell(0.25))
    });
    let _la = hub.join("binance", "BTCUSDT", sink()).expect("first");
    let _lb = hub.join("binance", "BTCUSDT", sink()).expect("second");
    assert_eq!(spawned(&script), 1, "one pump for the symbol");
    assert_eq!(
        script.pumps.lock().unwrap()[0].2,
        Some(0.25),
        "the cell's tick, not a subscriber's"
    );
    assert_eq!(lent.lock().unwrap()[0], "binance BTCUSDT");
    let (bare, bare_script) = scripted_hub(4);
    let _lc = bare.join("binance", "BTCUSDT", sink()).expect("a hub that lends none");
    assert_eq!(bare_script.pumps.lock().unwrap()[0].2, None, "the grid its seed infers");
}

/// **A cell change re-grids the pump's book, and its sessions are re-anchored on the new grid**: the venue moves the
/// symbol's grid (the cell's generation moves), the anchor timer moves the pump's book onto it once, and the pump's
/// next book reaches a session as a SNAPSHOT on the new tick (a delta across two grids could not be applied).
#[test]
fn a_cell_change_re_grids_the_pumps_book_and_re_anchors_its_sessions() {
    let held = cell(0.5);
    let lend = held.clone();
    let (hub, script) = lending_hub(move |_, _| Ok(lend.clone()));
    let heard = sink();
    let _lease = hub.join("binance", "BTCUSDT", heard.clone()).expect("join");
    let ticks = sender(&script, 0);
    let send = |tick: f64, seq: u64, qty: f64| {
        ticks
            .book(vike_execution::BookUpdate {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                book: Arc::new(book(tick, seq, &[(100.0, qty)], &[(101.0, 1.0)])),
                lane: vike_execution::TickLaneNo::NONE,
            })
            .expect("send")
    };
    let books = || -> Vec<(L2BookUpdateKind, f64)> {
        heard
            .recorded()
            .iter()
            .filter_map(|c| match c {
                SinkCall::BookUpdate { update, .. } => Some((update.kind, update.tick_size)),
                _ => None,
            })
            .collect()
    };
    send(0.5, 1, 1.0);
    send(0.5, 2, 2.0);
    wait_for(WAIT_FOR, "the books on 0.5", || books().len() >= 2);
    assert!(script.regrids.lock().unwrap().is_empty(), "an unmoved cell moves nothing");

    held.store(vike_model::SymbolProperties {
        tick_size: 0.1,
        step_size: 0.001,
        ..Default::default()
    });
    wait_for(WAIT_FOR, "the pump's book moved onto the new grid", || {
        *script.regrids.lock().unwrap() == [0.1]
    });
    send(0.1, 3, 3.0);
    wait_for(WAIT_FOR, "the book on the new grid", || books().iter().any(|b| b.1 == 0.1));
    let seen = books();
    let at = seen.iter().position(|b| b.1 == 0.1).expect("a book on 0.1");
    assert_eq!(
        seen[at].0,
        L2BookUpdateKind::Snapshot,
        "the new grid's first book is an anchor: {seen:?}"
    );
    assert!(seen[..at].iter().all(|b| b.1 == 0.5), "the old grid's books before it: {seen:?}");
    assert_eq!(*script.regrids.lock().unwrap(), [0.1], "once per move");
}

/// **A cell that cannot be lent refuses the pump in the lender's words, its class kept, and starts nothing**: a list
/// the venue could not answer now is NOT NOW (the tradehub's late arm asks again), never a book on a guessed grid.
#[test]
fn a_cell_that_cannot_be_lent_refuses_the_pump_and_keeps_its_class() {
    let (hub, script) = lending_hub(|venue, _| {
        Err(DataClientError::NotNow(format!("{venue}: the instrument list is unavailable").into()))
    });
    let err = hub.join("binance", "BTCUSDT", sink()).expect_err("no cell");
    assert!(
        matches!(&err, DataClientError::NotNow(text) if text.text().contains("instrument list")),
        "{err:?}"
    );
    assert_eq!((spawned(&script), hub.running()), (0, 0), "nothing started");
}

#[test]
fn the_last_session_out_stops_the_pump_and_the_first_one_out_does_not() {
    let (hub, script) = scripted_hub(8);
    let la = hub.join("binance", "BTCUSDT", sink()).expect("first");
    let lb = hub.join("binance", "BTCUSDT", sink()).expect("second");
    drop(la);
    assert_eq!(hub.running(), 1);
    assert!(!script.stops.lock().unwrap()[0].load(Ordering::SeqCst), "one holder is left");
    drop(lb);
    assert_eq!(hub.running(), 0, "the entry goes at once");
    assert!(script.stops.lock().unwrap()[0].load(Ordering::SeqCst), "the stop flag is up");
    // The join happens off the caller's thread, and happens.
    wait_for(WAIT_FOR, "the pump's handle to be dropped", || {
        script.dropped.load(Ordering::SeqCst) == 1
    });
    // A subscriber after that starts a fresh pump.
    let _again = hub.join("binance", "BTCUSDT", sink()).expect("restart");
    assert_eq!(spawned(&script), 2);
}

/// A pump thread can take seconds to join; the session reader drops a lease on an `Unsubscribe`, so the drop
/// must return at once.
#[test]
fn dropping_the_last_lease_never_waits_for_the_pump_to_join() {
    let (hub, script) = scripted_hub(8);
    *script.drop_takes.lock().unwrap() = Duration::from_millis(600);
    let lease = hub.join("binance", "BTCUSDT", sink()).expect("join");
    let started = Instant::now();
    drop(lease);
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "the drop blocked {:?}",
        started.elapsed()
    );
    wait_for(WAIT_FOR, "the slow join to finish on its own thread", || {
        script.dropped.load(Ordering::SeqCst) == 1
    });
}

#[test]
fn the_pump_cap_and_a_failed_spawn_refuse_the_join_and_leave_nothing_running() {
    let (hub, script) = scripted_hub(1);
    let _held = hub.join("binance", "BTCUSDT", sink()).expect("within the cap");
    let err = hub.join("binance", "ETHUSDT", sink()).expect_err("past the cap");
    // A hub full of RUNNING pumps is a cap, not a not-now, by its variant.
    let DataClientError::Cap(text) = err else { panic!("a cap: {err:?}") };
    assert!(text.text().contains("already hosting 1 tick pumps"), "{text}");
    // The same key is not a new pump, so the cap does not apply to it.
    hub.join("binance", "BTCUSDT", sink()).expect("a joiner of a running pump");

    let (hub, script2) = scripted_hub(4);
    *script2.fail.lock().unwrap() = Some("the venue refused".into());
    let err = hub.join("okx", "BTC-USDT-SWAP", sink()).expect_err("spawn failed");
    assert!(
        matches!(&err, DataClientError::Subscribe(text) if text.text() == "the venue refused"),
        "{err:?}"
    );
    assert_eq!(hub.running(), 0);
    assert_eq!(spawned(&script), 1);
}

/// A subscriber that joins late is told where the pump stands: the current book as an anchor, or that
/// the link is down. (A pump that has not spoken has nothing to restate.)
#[test]
fn a_late_joiner_is_told_the_current_book_and_a_standing_disconnect() {
    let (hub, script) = scripted_hub(4);
    let first = sink();
    let _l1 = hub.join("binance", "BTCUSDT", first.clone()).expect("first");
    let ticks = sender(&script, 0);
    ticks
        .book(vike_execution::BookUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            book: Arc::new(book(0.5, 9, &[(100.0, 1.0)], &[(100.5, 2.0)])),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("send");
    wait_for(WAIT_FOR, "the first session's anchor", || first.recorded().len() == 2);

    let late = sink();
    let _l2 = hub.join("binance", "BTCUSDT", late.clone()).expect("late");
    let calls = late.recorded();
    assert_eq!(calls.len(), 2, "the link word, then the anchor: {calls:?}");
    assert!(
        matches!(
            &calls[0],
            SinkCall::StreamStatus { status: StreamStatus::Live { gap_started_timestamp_ms: None }, stream, .. }
                if stream == "ticks"
        ),
        "a joiner onto a pump that has spoken is told the link is up first: {calls:?}"
    );
    let SinkCall::BookUpdate { update, .. } = &calls[1] else { panic!("{:?}", calls[1]) };
    assert_eq!(update.kind, L2BookUpdateKind::Snapshot, "a joiner starts from an anchor");
    assert_eq!((update.bids.len(), update.asks.len()), (1, 1));

    ticks
        .stream_status(StreamStatusUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            stream: StreamWord::TickLink,
            status: FeedStatus::Disconnected,
        })
        .expect("send");
    wait_for(WAIT_FOR, "the disconnect to reach both", || first.recorded().len() == 3);
    let later = sink();
    let _l3 = hub.join("binance", "BTCUSDT", later.clone()).expect("later");
    let calls = later.recorded();
    assert!(
        matches!(
            &calls[..],
            [SinkCall::StreamStatus { status: StreamStatus::GapStart { .. }, .. }]
        ),
        "a joiner onto a disconnected pump hears the disconnect, not a stale book: {calls:?}"
    );
}

/// A pump that ends WITHOUT being stopped is a crash: its subscribers are told the link is down (the
/// signal that arms the dead-man), and the next subscriber starts a fresh pump.
#[test]
fn a_pump_that_dies_on_its_own_is_disclosed_as_a_disconnect_and_replaced_on_the_next_join() {
    let (hub, script) = scripted_hub(4);
    let heard = sink();
    let _lease = hub.join("binance", "BTCUSDT", heard.clone()).expect("join");
    // The pump thread ends: every sender is dropped (the test holds the only one).
    script.pumps.lock().unwrap().clear();
    wait_for(WAIT_FOR, "the disconnect", || !heard.recorded().is_empty());
    assert!(matches!(
        &heard.recorded()[0],
        SinkCall::StreamStatus { status: StreamStatus::GapStart { .. }, stream, .. } if stream == "ticks"
    ));
    wait_for(WAIT_FOR, "the dead pump's entry to go", || hub.running() == 0);
    let _again = hub.join("binance", "BTCUSDT", sink()).expect("a fresh pump");
    assert_eq!(spawned(&script), 1, "the replacement was spawned");
}

#[test]
fn the_real_table_has_one_arm_per_registry_pump_venue() {
    // A built pump shows nothing of how it was configured, so the pin reads the table's own text: one arm
    // per roster venue and no other.
    let src = include_str!("../feed_tick.rs");
    let body = &src[src.find("pub fn feed_tick_table").expect("the fn")..];
    let body =
        &body[..body.find("// ---- The book: anchor plus deltas").expect("the next section")];
    let mut arms: Vec<&str> =
        body.lines().filter_map(|l| l.strip_prefix("        \"")?.split('"').next()).collect();
    arms.sort_unstable();
    let mut want = crate::registry::roster(RosterLane::Pump).to_vec();
    want.sort_unstable();
    assert_eq!(arms, want, "the arms and the registry's pump roster must be the same set");
    let table = feed_tick_table(Arc::new(MarketDataEngines::new(
        vike_secrets::venue_setting::seeded_venue_settings(),
    )));
    let (events, _rx) = vike_execution::event_channel(1);
    let ticks = TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    let err = table("polymarket", "X", None, ticks).err().expect("polymarket has no pump");
    assert!(err.contains("no tick pump") && err.contains("binance, bybit, okx, aster"), "{err}");
}

/// **The aster pump dials the MAINNET futures hosts**: the arm holds aster's ONE engine, which the engines build at
/// the tier constant, and that tier's `data` rows are mainnet's, byte for byte (an engine keeps its hosts private, so
/// the arm's and the engine's own text is read).
#[test]
fn the_aster_pump_is_built_on_the_mainnet_hosts() {
    let src = include_str!("../feed_tick.rs");
    let body = &src[src.find("pub fn feed_tick_table").expect("the fn")..];
    let arm = &body[body.find("\n        \"aster\" =>").expect("the aster arm")..];
    let arm = &arm[..arm.find("\n        other =>").expect("the fallback")];
    assert!(arm.contains("engines.aster()"), "the aster pump holds aster's engine:\n{arm}");
    let venues = include_str!("../venues.rs");
    let engine = &venues[venues.find("pub fn aster(&self)").expect("the aster engine")..];
    let engine = &engine[..engine.find("\n    }\n").expect("its end")];
    assert!(engine.contains("vike_aster::feed::FEED_TIER"), "the aster engine's tier:\n{engine}");
    let seed = vike_venues::venue_urls::VenueUrls::seed("aster");
    let urls = vike_aster::transport::urls::AsterUrls::data(&seed, vike_aster::feed::FEED_TIER)
        .expect("the seed");
    assert_eq!(urls.fapi_rest, "https://fapi.asterdex.com");
    assert_eq!(urls.fapi_websocket, "wss://fstream.asterdex.com");
}
