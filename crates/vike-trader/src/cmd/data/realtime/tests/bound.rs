//! The events bound, the tally and the exit rule, over a counted frame and a scripted stream.

use super::*;

// ── the bound, the tally and the exit rule ───────────────────────────────────────────────

/// Only the three DATA variants are events. A heartbeat is what the wire says ABOUT the stream,
/// and counting it would let a dead-quiet key satisfy `--events 500` by saying nothing.
#[test]
fn only_data_frames_count_towards_the_events_bound() {
    let mut tally = Tally::default();
    for frame in [
        MarketDataFrame::Depth(snapshot()),
        MarketDataFrame::Book(snapshot()),
        MarketDataFrame::Heartbeat,
        MarketDataFrame::Heartbeat,
        MarketDataFrame::Status {
            venue: "b".into(),
            symbol: "S".into(),
            lane: StreamLabel::Depth,
            status: StreamStatus::Live { gap_started_timestamp_ms: None },
        },
        MarketDataFrame::TapeGap {
            venue: "b".into(),
            symbol: "S".into(),
            dropped: 12,
            from_sequence: 1,
            to_sequence: 4,
        },
        MarketDataFrame::Bye(MarketDataBye::ServerStopping),
    ] {
        count_frame(&mut tally, &frame);
    }
    assert_eq!(
        tally,
        Tally { events: 2, statuses: 1, gaps: 1, heartbeats: 2, dropped: 12 },
        "each class counts in its own column"
    );
}

/// The EXIT rule: under a bound, only that bound is a success; under `--unbounded`, every
/// clean ENDING is the end — but a FAULT is a failure under both. A reader that closed the pipe
/// is always a success — `| head -3` is a legitimate way to use a stream.
///
/// ⚠ **This test PINNED the defect it now guards against.** It asserted
/// `early.was_asked_for(Bound::Unbounded)` for all five non-bound ends, `Desync` and `Fault`
/// included — so a transport failure and a protocol desync exited 0 under `--unbounded`, in the
/// one channel a pipeline reads, and a wrapper piping `--out tape.jsonl` could not tell a
/// finished capture from a broken one. The split is [`End::is_fault`], and
/// `a_faulting_stream_is_never_asked_for_however_it_is_bounded` drives a real socket into both
/// halves of it rather than only asserting the helper.
#[test]
fn a_bound_that_was_not_reached_is_a_failure_and_unbounded_has_none_to_miss() {
    let bounded = Bound::First { events: Some(5), duration: None };
    assert!(End::Events(5).was_asked_for(bounded));
    assert!(End::Elapsed.was_asked_for(bounded));
    assert!(End::ReaderGone.was_asked_for(bounded), "`| head -3` is not a failure");
    // The ENDINGS: not the bound that was named, but nothing broke — so `--unbounded`, which
    // named no bound, is satisfied by them.
    for early in [End::Bye(MarketDataBye::ServerStopping), End::Closed] {
        assert!(!early.was_asked_for(bounded), "{early:?} did not deliver the bound");
        assert!(early.was_asked_for(Bound::Unbounded), "{early:?} has no bound to miss");
        assert!(!early.is_fault(), "{early:?} is an ending rather than a break");
        assert!(!early.sentence().is_empty(), "{early:?} must say what happened");
    }
    // The FAULTS: a failure under EVERY bound, `--unbounded` included.
    for broken in [End::Silent, End::Desync("x".into()), End::Fault("x".into())] {
        assert!(broken.is_fault(), "{broken:?} is something breaking, not a stream ending");
        assert!(!broken.was_asked_for(bounded), "{broken:?} did not deliver the bound");
        assert!(
            !broken.was_asked_for(Bound::Unbounded),
            "{broken:?} exits 0 under --unbounded — a wrapper cannot tell it from a clean stop"
        );
        assert!(!broken.sentence().is_empty(), "{broken:?} must say what happened");
    }
    // ...and the two ends that ARE the bound name it, so a summary reads as an answer.
    assert!(End::Events(5).sentence().contains("--events"));
    assert!(End::Elapsed.sentence().contains("--for"));
    // A dead link is not a quiet market, and the sentence is what stops it being read as one.
    assert!(End::Silent.sentence().contains("dead link"));
}

/// One scripted server socket: a loopback listener that runs `script` against the accepted
/// connection and then hangs up.
///
/// ⚠ A REAL `TcpStream` rather than an in-memory double, and that is what earns the test below:
/// the classification under test is made from `io::ErrorKind`s, and the only thing that produces
/// the real ones is a socket. A double would be asserting the classifier against itself.
fn scripted_stream(script: fn(&mut TcpStream)) -> TcpStream {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral loopback port");
    let addr = listener.local_addr().expect("the assigned port");
    std::thread::spawn(move || {
        let (mut server, _) = listener.accept().expect("the client below dials at once");
        script(&mut server);
    });
    TcpStream::connect(addr).expect("dial the scripted server")
}

/// Drain a scripted socket the way `watch` does — through the real [`stream_frames`], into a
/// throwaway tape rather than this test binary's stdout.
fn drained(dir: &std::path::Path, name: &str, script: fn(&mut TcpStream)) -> (End, Tally) {
    let path = dir.join(name).to_string_lossy().into_owned();
    let mut sink = Sink::open(Some(path.as_str())).expect("a writable tape");
    let out = stream_frames(scripted_stream(script), Bound::Unbounded, Render::Jsonl, &mut sink);
    sink.finish().expect("the tape flushes");
    out
}

/// **A STREAM THAT BREAKS IS NEVER THE END THAT WAS ASKED FOR**, `--unbounded` included — and
/// this drives a real socket into each way of breaking rather than asserting the classifier
/// against itself.
///
/// ⚠ The two faults below are the ones that used to exit 0 under `--unbounded`: the socket
/// carries a valid response that is not a `MarketData` frame (the wire's own §0 invariant broken after
/// `MarketDataSubscribed` — a protocol desync) or a body that does not decode (a transport fault). Both
/// were folded in with a clean stop, in the ONE channel a pipeline reads, so a wrapper running
/// `… --unbounded --out tape.jsonl` under `set -e` took a half-written tape for a complete one.
#[test]
fn a_faulting_stream_is_never_asked_for_however_it_is_bounded() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bounded = Bound::First { events: Some(5), duration: None };

    // A DESYNC. `Pong` stands for every non-`MarketData` variant: what makes it a desync is the KIND of
    // frame, not which one.
    let (end, tally) = drained(dir.path(), "desync.jsonl", |s| {
        write_frame(s, &Response::Pong).expect("the scripted frame is written");
    });
    assert_matches!(end, End::Desync(_), "a non-market-data response is a desync: {end:?}");
    assert!(end.is_fault(), "{end:?} is something breaking, not a stream ending");
    assert!(
        !end.was_asked_for(Bound::Unbounded),
        "a desync exits 0 under --unbounded — a wrapper cannot tell it from a clean stop"
    );
    assert!(!end.was_asked_for(bounded), "{end:?}");
    assert_eq!(tally, Tally::default(), "nothing was streamed: {tally:?}");

    // A FAULT: a well-framed body that does not decode. `read_frame` fuses framing and decoding
    // into one `InvalidData`, which is how a transport failure reaches this verb.
    let (end, tally) = drained(dir.path(), "fault.jsonl", |s| {
        s.write_all(&3u32.to_be_bytes()).expect("a valid length prefix");
        s.write_all(b"{{{").expect("...and a body that is not JSON");
        s.flush().expect("the scripted bytes are on the wire");
    });
    assert_matches!(end, End::Fault(_), "an undecodable body is a fault: {end:?}");
    assert!(end.is_fault(), "{end:?}");
    assert!(
        !end.was_asked_for(Bound::Unbounded),
        "a transport fault exits 0 under --unbounded — the finished-vs-broken signal is gone"
    );
    assert_eq!(tally, Tally::default(), "nothing was streamed: {tally:?}");

    // THE CONTROL, and it is what stops the two above passing because every scripted socket
    // fails: a server that says GOODBYE and hangs up ENDED the stream, so `--unbounded` — which
    // named no bound to miss — got what it asked for.
    let (end, tally) = drained(dir.path(), "bye.jsonl", |s| {
        write_frame(
            s,
            &Response::MarketData(Box::new(MarketDataFrame::Bye(MarketDataBye::ServerStopping))),
        )
        .expect("the goodbye is written");
    });
    assert_eq!(end, End::Bye(MarketDataBye::ServerStopping));
    assert!(!end.is_fault(), "a goodbye is an ending, not a break");
    assert!(end.was_asked_for(Bound::Unbounded), "there was no bound to miss");
    assert!(!end.was_asked_for(bounded), "...but five frames were asked for and none arrived");
    assert_eq!(tally, Tally::default(), "a goodbye is not a DATA frame");
}

/// The summary is the honest half of a stream that carried nothing: zero data frames on a quiet
/// key is the MARKET, and the heartbeat count is what says the link was alive.
#[test]
fn the_summary_counts_by_class_and_says_when_nothing_arrived() {
    let asked = spec(StreamLabel::Trades, None);
    let quiet = summary_lines(&asked, &End::Elapsed, &Tally { heartbeats: 2, ..Tally::default() });
    let text = quiet.join("\n");
    assert!(text.contains("binance:BTCUSDT"), "it names the key: {text}");
    assert!(text.contains("no DATA frame arrived"), "{text}");
    assert!(text.contains("2 heartbeat"), "...and what says the link was alive: {text}");

    // A stream that DID carry data says nothing of the kind — the anti-vacuity control for the
    // sentence above.
    let busy =
        summary_lines(&asked, &End::Events(3), &Tally { events: 3, ..Tally::default() }).join("\n");
    assert!(!busy.contains("no DATA frame arrived"), "{busy}");

    // A LOSS is reported once, loudly, with what it costs anything folded from the stream.
    let lossy = summary_lines(
        &asked,
        &End::Events(3),
        &Tally { events: 3, gaps: 1, dropped: 12, ..Tally::default() },
    )
    .join("\n");
    assert!(lossy.contains("12 PRINTS WERE LOST"), "{lossy}");
    assert!(lossy.contains("cannot be repaired"), "{lossy}");
}
