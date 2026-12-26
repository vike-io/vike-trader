//! The session guard: one live session per guarded venue, a stream ceiling, a spacing of opens, and a
//! release that never holds up a subscribe.

use std::sync::Mutex;
use vike_log::poll::wait_for;

use vike_data::{RecordingSink, SinkCall};
use vike_marketdata::test_support::bar_interval;

use super::*;
use crate::testkit::data::{DataCall, DataLaneScript, SubVerb, SubscribeCall};

/// The spacing of the guarded venue in these tests. Wide, so the margins below are scheduling jitter on a
/// loaded runner and not the test's flake: every bound is a fraction of it.
const SPACING: Duration = Duration::from_millis(150);

/// OANDA with three streams and a short spacing; every other venue unguarded.
fn short(venue: &str) -> Option<StreamCeiling> {
    (venue == "oanda").then_some(StreamCeiling { max_streams: 3, min_open_spacing: SPACING })
}

/// OANDA with room for a burst and a spacing too small to matter; every other venue unguarded.
fn wide(venue: &str) -> Option<StreamCeiling> {
    (venue == "oanda")
        .then_some(StreamCeiling { max_streams: 16, min_open_spacing: Duration::from_millis(1) })
}

/// One session of `venue`: the guarded client and the sink the server would have given it.
fn open(
    guard: &CredentialedStreamGuard,
    data: &DataLaneScript,
    venue: &str,
    session: u64,
) -> (Box<dyn DataClient + Send>, Arc<RecordingSink>) {
    let sink = Arc::new(RecordingSink::default());
    let client = data.build(venue, None, sink.clone()).expect("the scripted lane builds");
    (guard.admit(venue, session, sink.clone(), Box::new(client)), sink)
}

fn gaps(sink: &RecordingSink) -> Vec<String> {
    sink.recorded()
        .into_iter()
        .filter_map(|call| match call {
            SinkCall::StreamStatus {
                symbol,
                stream,
                status: StreamStatus::GapStart { .. },
                ..
            } => Some(format!("{symbol}/{stream}")),
            _ => None,
        })
        .collect()
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(5);

/// **A second `cs_venue=oanda` session replaces the first** (acceptance A8): the older session's streams
/// are told to stop, it discloses a gap on every key it held, it refuses every later subscribe naming the
/// newer session, and the newer one works.
#[test]
fn a_second_session_replaces_the_first_and_the_first_refuses_in_words() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let (mut first, first_sink) = open(&guard, &data, "oanda", 1);
    first.subscribe_quotes(Symbol::new("EURUSD")).expect("the first session streams");
    first.subscribe_bars(Symbol::new("EURUSD"), bar_interval("1m")).expect("and polls");

    let (mut second, _second_sink) = open(&guard, &data, "oanda", 2);

    let older = data.session(0);
    older.wait_for_call(|c| *c == DataCall::BeginShutdown);
    wait_for(WAIT_FOR, "the older session's subscriber is told its keys have a gap", || {
        gaps(&first_sink).len() == 2
    });
    assert_eq!(older.begin_shutdowns(), 1, "the older session's streams are told to stop once");
    assert_eq!(
        gaps(&first_sink),
        vec!["EURUSD/quotes".to_string(), "EURUSD/1m".to_string()],
        "and its subscriber is told every key it held has a gap"
    );
    let refused = first
        .subscribe_quotes(Symbol::new("GBPUSD"))
        .expect_err("a replaced session opens nothing");
    let text = refused.to_string();
    assert!(text.contains("replaced by session 2"), "{text}");
    assert!(text.contains("oanda"), "{text}");
    assert!(
        !older.calls().iter().any(|c| matches!(c, DataCall::Subscribe(s) if s.symbol == "GBPUSD")),
        "the venue client was never asked: {:?}",
        older.calls()
    );
    for refused in [
        first.subscribe_trades(Symbol::new("X")),
        first.subscribe_book(Symbol::new("X")),
        first.subscribe_depth(Symbol::new("X")),
    ] {
        assert!(refused.is_err());
    }
    // It is still a client: the held keys can be released and it can be shut down.
    first.unsubscribe(DataClientSubscriptionId(1));
    older.wait_for_call(|c| *c == DataCall::Unsubscribe(1));

    second.subscribe_quotes(Symbol::new("GBPUSD")).expect("the newer session streams");
    assert_eq!(data.session(1).begin_shutdowns(), 0, "the newer session is untouched");
}

/// One guarded session built by hand, with the locks a test must reach kept out: its client, what it keeps beside
/// the client, and the sink it reports to. No spacing.
fn by_hand(
    data: &DataLaneScript,
    venues: Arc<Mutex<HashMap<String, Slot>>>,
) -> (Guarded, Arc<Shared>, Arc<Client>, Arc<RecordingSink>) {
    let sink = Arc::new(RecordingSink::default());
    let venue = data.build("oanda", None, sink.clone()).expect("the scripted lane builds");
    let shared = Arc::new(Shared::new("oanda", 1, sink.clone(), Duration::ZERO));
    let venue: Box<dyn DataClient + Send> = Box::new(venue);
    let client: Arc<Client> = Arc::new(Mutex::new(venue));
    let guarded = Guarded {
        limits: StreamCeiling { max_streams: 3, min_open_spacing: Duration::ZERO },
        venues,
        join_budget: JOIN_STARTS_WITHIN,
        shared: Arc::clone(&shared),
        client: Arc::clone(&client),
    };
    (guarded, shared, client, sink)
}

/// **A subscribe that passed its check and then waited for the client is refused when its session is replaced
/// meanwhile** (`Guarded::client_unless_replaced`): it never reaches the bridge, where it would be a stray stream
/// or a second login. Driven by the client lock and no clock: the test holds the client, as a join does, and
/// writes a replacement that has already ended, which a verb's check clears, so seeing it gone says the check
/// has passed. Only then does the newer session's admission land. Quotes check twice, around the spacing, so
/// the test holds the spacing's lock past the first.
#[test]
fn a_subscribe_waiting_for_the_client_when_its_session_is_replaced_never_reaches_the_bridge() {
    type Verb = fn(&mut Guarded) -> Result<DataClientSubscriptionId, DataClientError>;
    let verbs: [(Verb, u32); 5] = [
        (|g| g.subscribe_quotes(Symbol::new("X")), 2),
        (|g| g.subscribe_bars(Symbol::new("X"), bar_interval("1m")), 1),
        (|g| g.subscribe_trades(Symbol::new("X")), 1),
        (|g| g.subscribe_book(Symbol::new("X")), 1),
        (|g| g.subscribe_depth(Symbol::new("X")), 1),
    ];
    for (verb, checks) in verbs {
        let data = DataLaneScript::new(&[]);
        let venues: Arc<Mutex<HashMap<String, Slot>>> = Arc::default();
        let (mut guarded, shared, client, sink) = by_hand(&data, Arc::clone(&venues));
        let ended_replacement = || *lock(&shared.replaced_by) = Some((8, Weak::new()));
        let wait_for_a_check = || {
            wait_for(WAIT_FOR, "the verb's check has passed", || {
                lock(&shared.replaced_by).is_none()
            });
        };

        let joining = lock(&client);
        let spacing = lock(&venues);
        ended_replacement();
        let subscribing = std::thread::spawn(move || verb(&mut guarded));
        wait_for_a_check();
        if checks == 2 {
            ended_replacement();
        }
        drop(spacing);
        if checks == 2 {
            wait_for_a_check();
        }

        let newer = Arc::new(Shared::new("oanda", 2, sink, Duration::ZERO));
        *lock(&shared.replaced_by) = Some((2, Arc::downgrade(&newer)));
        drop(joining);

        let refused = subscribing.join().expect("the verb ran").expect_err("it was replaced");
        assert!(refused.to_string().contains("replaced by session 2"), "{refused}");
        let calls = data.session(0).calls();
        assert!(
            !calls.iter().any(|c| matches!(c, DataCall::Subscribe(_))),
            "the bridge was asked by a session that no longer holds the venue: {calls:?}"
        );
    }
}

/// **A stream opened with a newer session's wind-down queued behind the client is wound down with the rest**: it
/// is in `Held` before the client lock goes, so the older session's subscriber is told its gap, and the ceiling
/// of a session that is let back in does not count it for ever. The test holds `Held` across the moment the
/// bridge's subscribe returns: while it does, the verb must still hold the client, so the wind-down cannot start.
/// The wait is one-sided: the right order passes whatever the scheduler does.
#[test]
fn a_stream_opened_just_before_the_wind_down_is_disclosed_with_the_others() {
    let data = DataLaneScript::new(&[]);
    let (mut guarded, shared, client, sink) = by_hand(&data, Arc::default());
    let (entered, parked) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    data.session(0).on_subscribe(Arc::new(move |_, _| {
        entered.send(()).expect("the test waits for it");
        released.lock().unwrap().recv().expect("the test releases it");
    }));

    let subscribing = std::thread::spawn(move || guarded.subscribe_quotes(Symbol::new("EURUSD")));
    parked.recv().expect("the subscribe reached the bridge, holding the client");
    let recording = lock(&shared.held);
    wind_down_in_background(Arc::clone(&shared), Arc::downgrade(&client));
    release.send(()).expect("the bridge's subscribe is parked");
    std::thread::sleep(SPACING);
    assert_eq!(
        data.session(0).begin_shutdowns(),
        0,
        "the wind-down overtook the subscribe's record of its stream"
    );
    drop(recording);

    subscribing.join().expect("the verb ran").expect("it opened before the wind-down");
    wait_for(WAIT_FOR, "the wind-down discloses the stream", || gaps(&sink) == ["EURUSD/quotes"]);
}

/// **A replacement lasts as long as the replacing session does** (review of wave A, finding 4): when the
/// newer session has ended the older one is no longer refused, instead of refusing for ever.
#[test]
fn a_replaced_session_may_open_streams_again_once_its_replacement_has_ended() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let (mut first, _sink) = open(&guard, &data, "oanda", 1);
    let (mut second, _sink) = open(&guard, &data, "oanda", 2);
    first
        .subscribe_quotes(Symbol::new("EURUSD"))
        .expect_err("replaced while the newer session stands");

    second.shutdown();
    first.subscribe_quotes(Symbol::new("EURUSD")).expect("the venue is free again");
    // ...and a replacing session that is merely DROPPED frees it too.
    let (third, _sink) = open(&guard, &data, "oanda", 3);
    first.subscribe_quotes(Symbol::new("GBPUSD")).expect_err("replaced again by the third session");
    drop(third);
    first.subscribe_quotes(Symbol::new("GBPUSD")).expect("a dropped replacer holds nothing");
}

/// A session that has ENDED is not replaced (no warning, no shutdown of a client nobody holds), and a
/// venue is guarded apart from every other.
#[test]
fn an_ended_session_is_not_replaced_and_venues_are_guarded_apart() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let (mut first, _sink) = open(&guard, &data, "oanda", 1);
    first.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    first.shutdown();
    drop(first);
    let (_second, _sink) = open(&guard, &data, "oanda", 2);
    assert_eq!(data.session(0).begin_shutdowns(), 0, "an ended session is nobody's to wind down");

    // Another guarded-or-not venue is another slot: opening it replaces nothing of oanda's.
    let (mut other, _sink) = open(&guard, &data, "alpaca", 3);
    assert_eq!(data.session(1).begin_shutdowns(), 0);
    other.subscribe_quotes(Symbol::new("AAPL")).expect("an unguarded venue is returned as built");
}

/// **A session that is still joining its streams is neither waited for nor replaced** (review of wave A,
/// finding 4): after an unclean datahub restart the old session is inside `shutdown` for up to a heartbeat
/// per stream, holding its client, and the new datahub's admission must not queue behind that, log a false
/// "two datahubs" warning or wind down a session that is already ending.
#[test]
fn a_session_that_is_shutting_down_is_not_waited_for_or_replaced() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let (mut first, _sink) = open(&guard, &data, "oanda", 1);
    first.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    let older = data.session(0);
    older.set_join_delay(Duration::from_millis(800));
    let joining = std::thread::spawn(move || {
        first.shutdown();
        first
    });
    older.wait_for_call(|c| *c == DataCall::Shutdown);

    let started = Instant::now();
    let (mut second, _sink) = open(&guard, &data, "oanda", 2);
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "the admission waited for the old session's join: {:?}",
        started.elapsed()
    );
    second.subscribe_quotes(Symbol::new("GBPUSD")).expect("the new session streams");
    let first = joining.join().expect("the old session's shutdown finished");
    assert_eq!(older.begin_shutdowns(), 0, "an ending session is not wound down again");
    drop(first);
}

/// **The ceiling** (acceptance A5, the gatewayhub's half): the stream past it is refused with the number
/// and the cap mark, a bar lane is not a stream, and a released key makes room.
#[test]
fn the_ceiling_refuses_the_stream_past_it_with_the_number_and_the_cap_mark() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let (mut client, _sink) = open(&guard, &data, "oanda", 1);
    let ids: Vec<DataClientSubscriptionId> = ["A", "B", "C"]
        .iter()
        .map(|s| client.subscribe_quotes(Symbol::new(s)).expect("inside the ceiling"))
        .collect();
    let refused = client.subscribe_quotes(Symbol::new("D")).expect_err("past the ceiling");
    let DataClientError::Cap(text) = refused else { panic!("a cap: {refused:?}") };
    assert!(text.text().contains("(3)"), "{text}");
    assert!(
        !text.text().contains("raise the venue"),
        "the ceiling is a constant of the release: it must not tell an operator to raise a row: {text}"
    );
    let asked_for_d = |data: &DataLaneScript| {
        data.session(0)
            .calls()
            .iter()
            .any(|c| matches!(c, DataCall::Subscribe(s) if s.symbol == "D"))
    };
    assert!(!asked_for_d(&data), "the venue client was never asked");

    client
        .subscribe_bars(Symbol::new("D"), bar_interval("1m"))
        .expect("a bar lane is REST and is not counted");
    client.unsubscribe(ids[0]);
    client.subscribe_quotes(Symbol::new("D")).expect("a released stream makes room");
    // The stream the release asked to stop was stopped BEFORE the new one opened: the venue never saw four.
    let calls = data.session(0).calls();
    let stopped = calls.iter().position(|c| *c == DataCall::Unsubscribe(ids[0].0));
    let opened = calls.iter().position(
        |c| matches!(c, DataCall::Subscribe(s) if s.symbol == "D" && s.verb == SubVerb::Quotes),
    );
    assert!(stopped < opened && stopped.is_some(), "stop before open: {calls:?}");
}

/// **A release never holds up a subscribe** (review of wave A, finding 2): eight streams whose join takes a
/// long time each are released together, and the next subscribe is answered after at most one join, not
/// after all eight. The release itself returns at once.
#[test]
fn a_burst_of_releases_does_not_hold_up_the_next_subscribe() {
    let guard = CredentialedStreamGuard::new(wide);
    let data = DataLaneScript::new(&[]);
    let (mut client, _sink) = open(&guard, &data, "oanda", 1);
    let ids: Vec<DataClientSubscriptionId> = (0..8)
        .map(|k| {
            client.subscribe_quotes(Symbol::new(&format!("S{k}"))).expect("inside the ceiling")
        })
        .collect();
    let session = data.session(0);
    let join = Duration::from_millis(300);
    session.set_join_delay(join);

    let started = Instant::now();
    for id in &ids {
        client.unsubscribe(*id);
    }
    assert!(
        started.elapsed() < join,
        "a release joined the stream instead of queueing it: {:?}",
        started.elapsed()
    );

    client.subscribe_quotes(Symbol::new("NEW")).expect("the next subscribe is answered");
    assert!(
        started.elapsed() < join * 4,
        "the subscribe queued behind the joins (eight of them take {:?}): {:?}",
        join * 8,
        started.elapsed()
    );
    // Nothing is lost: every released stream is still joined, one at a time, by the guard's own thread.
    wait_for(WAIT_FOR, "the eight released streams are all stopped", || {
        session.calls().iter().filter(|c| matches!(c, DataCall::Unsubscribe(_))).count() == 8
    });
}

/// A symbol released and subscribed again at once is never streamed twice: the queued release of the SAME
/// symbol is made first.
#[test]
fn a_symbol_released_and_taken_again_is_stopped_before_it_is_opened_again() {
    let guard = CredentialedStreamGuard::new(wide);
    let data = DataLaneScript::new(&[]);
    let (mut client, _sink) = open(&guard, &data, "oanda", 1);
    let id = client.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    client.unsubscribe(id);
    client.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    let calls = data.session(0).calls();
    let stop = calls.iter().position(|c| *c == DataCall::Unsubscribe(id.0)).expect("stopped");
    let opens: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter_map(|(i, c)| matches!(c, DataCall::Subscribe(_)).then_some(i))
        .collect();
    assert_eq!(opens.len(), 2, "{calls:?}");
    assert!(opens[0] < stop && stop < opens[1], "stop between the two opens: {calls:?}");
}

/// **The spacing** (acceptance A7): quote opens of one venue start at least the row's spacing apart, a
/// second session's included, and nothing else is slowed.
#[test]
fn stream_opens_are_spaced_across_sessions() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let opened: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let record = Arc::clone(&opened);
    data.set_default_hook(Arc::new(move |_sink: &dyn DataClientSink, call: &SubscribeCall| {
        if call.verb == SubVerb::Quotes {
            record.lock().unwrap().push(Instant::now());
        }
    }));
    // An open's slot is at or after the instant read just before its call, and the next open's a spacing after
    // that, so each hook is a spacing past the instant read before the open ahead of it. Read on this thread: a
    // hook-to-hook gap read short by however late the earlier open's thread ran its hook.
    let (mut first, _sink) = open(&guard, &data, "oanda", 1);
    let before_a = Instant::now();
    first.subscribe_quotes(Symbol::new("A")).unwrap();
    let (mut second, _sink) = open(&guard, &data, "oanda", 2);
    let before_b = Instant::now();
    second.subscribe_quotes(Symbol::new("B")).unwrap();
    second.subscribe_quotes(Symbol::new("C")).unwrap();

    let at = opened.lock().unwrap().clone();
    assert_eq!(at.len(), 3);
    assert!(at[1] - before_a >= SPACING, "the second session's open: {:?}", at[1] - before_a);
    assert!(at[2] - before_b >= SPACING, "the next open: {:?}", at[2] - before_b);

    // Only an open takes a slot: a release reserves none, so it waits for none. Read off the venue's schedule, not
    // the box's clock. (The first session was replaced by the second; a release is still accepted.)
    let next_open = || lock(&guard.venues)["oanda"].next_open;
    let reserved = next_open();
    second.unsubscribe(DataClientSubscriptionId(1));
    second.unsubscribe(DataClientSubscriptionId(2));
    assert_eq!(next_open(), reserved, "an unsubscribe takes no slot");
}

/// A venue with no row is returned exactly as built: no spacing, no ceiling, no replacement.
#[test]
fn a_venue_with_no_row_is_not_guarded_at_all() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let (mut first, _sink) = open(&guard, &data, "ibkr", 1);
    let (mut second, _sink) = open(&guard, &data, "ibkr", 2);
    let started = Instant::now();
    for k in 0..16 {
        first.subscribe_quotes(Symbol::new(&format!("S{k}"))).expect("no ceiling");
    }
    second.subscribe_quotes(Symbol::new("T")).expect("no replacement");
    assert!(started.elapsed() < SPACING * 4, "no spacing: {:?}", started.elapsed());
    assert_eq!(data.session(0).begin_shutdowns(), 0);
}

/// What a bridge client does with the two verbs the guard forwards: `set_delivery` is recorded and
/// `is_dead` answers for an id.
struct Probe {
    seen: Arc<Mutex<Vec<String>>>,
}

impl DataClient for Probe {
    fn subscribe_bars(
        &mut self,
        _: Symbol,
        _: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("probe"))
    }
    fn subscribe_quotes(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Ok(DataClientSubscriptionId(7))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("probe"))
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("probe"))
    }
    fn unsubscribe(&mut self, _: DataClientSubscriptionId) {}
    fn set_delivery(
        &mut self,
        symbol: &str,
        lane: StreamLabel,
        class: DataClientSinkDelivery,
    ) -> Result<(), DataClientError> {
        self.seen.lock().unwrap().push(format!("{symbol} {} {class:?}", lane.word()));
        Ok(())
    }
    fn is_dead(&self, id: DataClientSubscriptionId) -> bool {
        id == DataClientSubscriptionId(7)
    }
    fn shutdown(&mut self) {}
}

/// **The guard hides nothing the venue client answers**: `set_delivery` and `is_dead` reach the client
/// instead of the trait's defaults (a client that is no guard's would answer them the same way).
#[test]
fn the_guard_forwards_set_delivery_and_is_dead_to_the_venue_client() {
    let guard = CredentialedStreamGuard::new(short);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::new(RecordingSink::default());
    let mut client = guard.admit("oanda", 1, sink, Box::new(Probe { seen: Arc::clone(&seen) }));
    let id = client.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    client.set_delivery("EURUSD", StreamLabel::Quotes, DataClientSinkDelivery::Lossless).unwrap();
    assert_eq!(*seen.lock().unwrap(), vec!["EURUSD quotes Lossless".to_string()]);
    assert!(client.is_dead(id));
    assert!(!client.is_dead(DataClientSubscriptionId(8)));
}

/// **`begin_shutdown` never waits for a join in progress** (second review of wave A): the session's single
/// reader calls it when the datahub's drain sends `BeginShutdown`, and a reaper mid-join holds the venue
/// client for up to a heartbeat. The call returns at once, and the stop flags are raised the moment the join
/// is done.
#[test]
fn begin_shutdown_does_not_wait_for_a_join_in_progress_and_is_honoured_after_it() {
    let guard = CredentialedStreamGuard::new(wide);
    let data = DataLaneScript::new(&[]);
    let (mut client, _sink) = open(&guard, &data, "oanda", 1);
    let id = client.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    let session = data.session(0);
    session.set_join_delay(Duration::from_millis(600));
    client.unsubscribe(id);
    session.wait_for_call(|c| matches!(c, DataCall::Unsubscribe(_))); // the reaper is inside the join now

    let started = Instant::now();
    client.begin_shutdown();
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "begin_shutdown waited for the join: {:?}",
        started.elapsed()
    );
    wait_for(WAIT_FOR, "the stop flags are raised once the join is done", || {
        session.begin_shutdowns() == 1
    });
}

/// **A replaced session that is let back in holds no phantom keys** (second review of wave A): the streams
/// it held when it was replaced were stopped, so they stop counting against its ceiling; before, the three
/// stopped keys of a three-stream ceiling refused every later subscribe of the recovered session.
#[test]
fn a_replaced_session_that_is_let_back_in_holds_no_phantom_keys() {
    let guard = CredentialedStreamGuard::new(short);
    let data = DataLaneScript::new(&[]);
    let (mut first, _sink) = open(&guard, &data, "oanda", 1);
    for symbol in ["A", "B", "C"] {
        first.subscribe_quotes(Symbol::new(symbol)).unwrap();
    }
    let (mut second, _sink) = open(&guard, &data, "oanda", 2);
    let older = data.session(0);
    wait_for(WAIT_FOR, "the replaced session's three stopped streams are joined", || {
        older.calls().iter().filter(|c| matches!(c, DataCall::Unsubscribe(_))).count() == 3
    });

    second.shutdown();
    first
        .subscribe_quotes(Symbol::new("D"))
        .expect("its stopped keys no longer count against its ceiling");
}

/// **A subscribe that has waited too long behind a join is refused as TRANSIENT, with its own release still
/// queued** (second review of wave A): a returning tradehub's first `Sub` could wait out the join in progress
/// and then the join of its own symbol's release, and outlast the datahub's ten-second reply. Past the budget
/// no further join is begun; the refusal carries the transient mark (the caller's next pass is the cure), no
/// stream was opened, and the retry is answered.
#[test]
fn a_subscribe_that_waited_too_long_behind_a_join_is_refused_as_transient_and_a_retry_is_answered()
{
    let mut guard = CredentialedStreamGuard::new(wide);
    guard.join_budget = Duration::from_millis(300);
    let data = DataLaneScript::new(&[]);
    let (mut client, _sink) = open(&guard, &data, "oanda", 1);
    let a = client.subscribe_quotes(Symbol::new("A")).unwrap();
    let b = client.subscribe_quotes(Symbol::new("B")).unwrap();
    let session = data.session(0);
    session.set_join_delay(Duration::from_millis(500));
    client.unsubscribe(b);
    client.unsubscribe(a);
    session.wait_for_call(|c| *c == DataCall::Unsubscribe(b.0)); // the reaper is inside B's join

    let opens = |session: &crate::testkit::data::ScriptedSession| {
        session
            .calls()
            .iter()
            .filter(|c| matches!(c, DataCall::Subscribe(s) if s.symbol == "A"))
            .count()
    };
    let refused = client.subscribe_quotes(Symbol::new("A")).expect_err("A waited behind B's join");
    assert!(matches!(refused, DataClientError::NotNow(_)), "not now, never a cap: {refused:?}");
    assert_eq!(opens(&session), 1, "no second stream of A was opened");

    client
        .subscribe_quotes(Symbol::new("A"))
        .expect("the retry is answered once the joins are done");
    assert_eq!(opens(&session), 2);
}

/// A bridge whose first `unsubscribe` panics (a bug in a join) and which behaves afterwards. With a `gate`, that
/// first join says it has begun and holds until the test has released another stream, and only then panics.
struct Panicky {
    joined: Arc<Mutex<Vec<u64>>>,
    panicked: Arc<AtomicBool>,
    next: u64,
    gate: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
}

impl DataClient for Panicky {
    fn subscribe_bars(
        &mut self,
        _: Symbol,
        _: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("panicky"))
    }
    fn subscribe_quotes(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        self.next += 1;
        Ok(DataClientSubscriptionId(self.next))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("panicky"))
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("panicky"))
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        if !self.panicked.load(Ordering::SeqCst)
            && let Some((joining, released)) = &self.gate
        {
            joining.send(()).expect("the test waits for the join");
            released.recv_timeout(WAIT_FOR).expect("the test released another stream");
        }
        assert!(self.panicked.swap(true, Ordering::SeqCst), "scripted failure in a join");
        self.joined.lock().unwrap().push(id.0);
    }
    fn shutdown(&mut self) {}
}

/// **A panic in a bridge's join does not strand the queue** (second review of wave A): `Held::reaping` stayed
/// true for ever after the reaper thread died, so no later release was joined. The next release starts a new
/// reaper.
#[test]
fn a_panic_in_a_join_does_not_stop_the_next_release_from_being_joined() {
    let guard = CredentialedStreamGuard::new(wide);
    let (joined, panicked) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
    let sink = Arc::new(RecordingSink::default());
    let mut client = guard.admit(
        "oanda",
        1,
        sink,
        Box::new(Panicky {
            joined: Arc::clone(&joined),
            panicked: Arc::clone(&panicked),
            next: 0,
            gate: None,
        }),
    );
    let a = client.subscribe_quotes(Symbol::new("A")).unwrap();
    let b = client.subscribe_quotes(Symbol::new("B")).unwrap();
    client.unsubscribe(a); // the reaper panics in this join
    wait_for(WAIT_FOR, "the join panicked", || panicked.load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(100)); // the reaper thread unwinds

    client.unsubscribe(b);
    wait_for(WAIT_FOR, "the next release is joined by a new reaper", || {
        joined.lock().unwrap().contains(&b.0)
    });
}

/// **A release queued while a join panics is joined too**: it landed while the reaper was inside the join, so it
/// saw `reaping` set and started no reaper of its own, and the reaper that panicked never looked at the queue
/// again. The unwinding reaper hands what is still queued to a new one, with no wait for a later release.
#[test]
fn a_release_queued_while_a_join_panics_is_joined_by_a_new_reaper() {
    let guard = CredentialedStreamGuard::new(wide);
    let (joined, panicked) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
    let (joining, join_begun) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let mut client = guard.admit(
        "oanda",
        1,
        Arc::new(RecordingSink::default()),
        Box::new(Panicky {
            joined: Arc::clone(&joined),
            panicked: Arc::clone(&panicked),
            next: 0,
            gate: Some((joining, released)),
        }),
    );
    let a = client.subscribe_quotes(Symbol::new("A")).unwrap();
    let b = client.subscribe_quotes(Symbol::new("B")).unwrap();
    client.unsubscribe(a);
    join_begun.recv_timeout(WAIT_FOR).expect("the reaper is inside A's join");
    client.unsubscribe(b); // queued behind the join: the reaper still runs, so this release starts none
    release.send(()).expect("A's join waits for it, and now panics");
    wait_for(WAIT_FOR, "the release queued while the join panicked is joined", || {
        joined.lock().unwrap().contains(&b.0)
    });
}
