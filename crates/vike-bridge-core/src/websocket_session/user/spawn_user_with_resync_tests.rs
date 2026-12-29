//! [`spawn_user_with_resync`] from a spec over scripted streams: its threads' names, both producers
//! through the fence, the bare lane without one; [`spawn_user`]'s hook on a re-open; and [`dial_user_stream`]'s window.
use super::*;
use crate::scripted::WebsocketSessionUserStreamScript;
use vike_execution::event_channel;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::test_support::key;

/// The spawn's waits are the mechanism's own (a 1 s reconnect, poll and settle), so a reconnect replay
/// lands about 3 s in; this bounds a BROKEN run only.
const SPAWN_DEADLINE: Duration = Duration::from_secs(30);

/// A session that says nothing until the pump is stopped.
struct Quiet;

impl WebsocketSessionUserStream for Quiet {
    fn recv(&mut self) -> Result<WebsocketSessionUserMessage, WebsocketSessionUserError> {
        std::thread::sleep(Duration::from_millis(1));
        Err(WebsocketSessionUserError::Timeout)
    }
    fn pong(&mut self, _payload: Vec<u8>) -> Result<(), WebsocketSessionUserError> {
        Ok(())
    }
}

/// One frame, then the session's end on the first open; quiet sessions after it.
enum Session {
    Script(WebsocketSessionUserStreamScript),
    Quiet(Quiet),
}

impl WebsocketSessionUserStream for Session {
    fn recv(&mut self) -> Result<WebsocketSessionUserMessage, WebsocketSessionUserError> {
        match self {
            Session::Script(s) => s.recv(),
            Session::Quiet(q) => q.recv(),
        }
    }
    fn pong(&mut self, payload: Vec<u8>) -> Result<(), WebsocketSessionUserError> {
        match self {
            Session::Script(s) => s.pong(payload),
            Session::Quiet(q) => q.pong(payload),
        }
    }
}

/// The venue's open over the script: one frame (a fill of `in-flight`) and the session's end, then quiet.
fn scripted_open()
-> impl FnMut(&AtomicBool) -> WebsocketSessionUserOpenOutcome<Session> + Send + 'static {
    let mut opens = 0;
    move |_stop: &AtomicBool| {
        opens += 1;
        WebsocketSessionUserOpenOutcome::Ready(if opens == 1 {
            Session::Script(WebsocketSessionUserStreamScript::new(vec![
                Ok(WebsocketSessionUserMessage::Text(r#"{"fill":"t-live"}"#.into())),
                Err(WebsocketSessionUserError::Closed("the venue hung up".into())),
            ]))
        } else {
            Session::Quiet(Quiet)
        })
    }
}

/// The script's one frame: a fill of `in_flight`, the key the test thread made (the pump's thread has a table of its
/// own, and a key means something only under the table that gave it).
fn decode_fill(in_flight: OrderIdKey) -> impl Fn(&Value) -> Vec<Event> + Send + 'static {
    move |_frame| vec![fill_at(in_flight, "t-live", vike_model::now_ms())]
}

/// The spawn over the script.
fn spawn_scripted(
    symbol: &str,
    events: EventSender,
    fence: Option<Arc<SubmitFence>>,
    in_flight: OrderIdKey,
    resync_fetch: impl FnMut() -> Vec<Event> + Send + 'static,
) -> WebsocketSessionUserResyncHandle {
    spawn_user_with_resync(WebsocketSessionUserResyncSpec {
        venue: "test",
        lane: "test-lane",
        symbol: symbol.to_string(),
        events,
        fence,
        resync_fetch,
        on_reconcile: None,
        open: scripted_open(),
        decode: decode_fill(in_flight),
        notice: None,
        keepalive: None,
        idle_threshold: None,
        backoff: ReconnectBackoff::new(Duration::from_secs(1), Duration::from_secs(30)),
        history_lag: None,
    })
}

/// Poll the lane until its first fill, which must be `t-live`.
fn first_fill_is_the_live_one(ingest: &mut tokio::sync::mpsc::Receiver<vike_execution::Ingest>) {
    let deadline = Instant::now() + SPAWN_DEADLINE;
    loop {
        // A keyed send counts as its event (`vike_execution::Ingest::into_venue_event`).
        if let Some(Event::Fill(f)) = ingest.try_recv().ok().and_then(|i| i.into_venue_event()) {
            assert_eq!(f.trade_id.to_string(), "t-live");
            return;
        }
        assert!(Instant::now() < deadline, "the pump's fill never reached the lane");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The fence's whole point, held for the builder: with `in-flight`'s submit open, the pump's own fill
/// AND the reconnect replay's both wait behind it. One producer straight to the lane and the count stays
/// short of two.
#[test]
fn both_producers_wait_behind_the_fence_and_the_threads_carry_the_lane() {
    let (events, _ingest) = event_channel(16);
    let fence = Arc::new(SubmitFence::new(events.clone()));
    let in_flight = key("in-flight");
    let (marked, is_marked) = mpsc::channel();
    let fence_s = Arc::clone(&fence);
    let submit = std::thread::spawn(move || {
        fence_s.submit(in_flight, || {
            marked.send(()).unwrap();
            let deadline = Instant::now() + SPAWN_DEADLINE;
            while fence_s.parked(in_flight) < 2 {
                assert!(Instant::now() < deadline, "a producer went past the fence");
                std::thread::sleep(Duration::from_millis(2));
            }
            Vec::new()
        });
    });
    is_marked.recv().unwrap();

    let replay = move || vec![fill_at(in_flight, "t-replay", vike_model::now_ms())];
    let feed = spawn_scripted("BTCUSDT", events, Some(fence), in_flight, replay);
    assert_eq!(feed.pump.thread().name(), Some("test-lane-userdata-BTCUSDT"));
    assert_eq!(feed.resync.thread().name(), Some("test-lane-resync-BTCUSDT"));

    submit.join().unwrap();
    feed.shutdown().unwrap();
}

/// With `in-flight`'s submit held by its key (plan D's N5″-3), the pump's fill and the replay's both wait behind it,
/// and the lane then carries the order's answer before either fill, everything naming the order by its key: no fill
/// before its accept.
#[test]
fn no_fill_reaches_the_lane_before_its_accept() {
    let (events, mut ingest) = event_channel(16);
    let fence = Arc::new(SubmitFence::new(events.clone()));
    let in_flight = key("in-flight");
    let (marked, is_marked) = mpsc::channel();
    let fence_s = Arc::clone(&fence);
    let submit = std::thread::spawn(move || {
        fence_s.submit(in_flight, || {
            marked.send(()).unwrap();
            let deadline = Instant::now() + SPAWN_DEADLINE;
            while fence_s.parked(in_flight) < 2 {
                assert!(Instant::now() < deadline, "a producer went past the fence");
                std::thread::sleep(Duration::from_millis(2));
            }
            vec![
                Event::OrderSubmitted(vike_model::events::OrderSubmitted {
                    order_client_id: in_flight,
                    timestamp: 0,
                }),
                Event::OrderAccepted(vike_model::events::OrderAccepted {
                    order_client_id: in_flight,
                    venue_order_id: Some("v-1".to_string().into()),
                    timestamp: 0,
                }),
            ]
        });
    });
    is_marked.recv().unwrap();

    let feed = spawn_user_with_resync(WebsocketSessionUserResyncSpec {
        venue: "test",
        lane: "test-lane",
        symbol: "BTCUSDT".to_string(),
        events,
        fence: Some(fence),
        resync_fetch: move || vec![fill_at(in_flight, "t-replay", vike_model::now_ms())],
        on_reconcile: None,
        open: scripted_open(),
        decode: decode_fill(in_flight),
        notice: None,
        keepalive: None,
        idle_threshold: None,
        backoff: ReconnectBackoff::new(Duration::from_secs(1), Duration::from_secs(30)),
        history_lag: None,
    });
    submit.join().unwrap();

    let deadline = Instant::now() + SPAWN_DEADLINE;
    let mut said: Vec<(&str, Option<OrderIdKey>)> = Vec::new();
    while said.iter().filter(|(kind, _)| *kind == "Fill").count() < 2 {
        assert!(Instant::now() < deadline, "the held fills never reached the lane: {said:?}");
        for event in crate::execution_drive::drain_ready(|| ingest.try_recv().ok()) {
            // the order's own lifecycle; its `OrderFilled` wrap and anything else is not what this reads
            let kind = match event {
                Event::OrderSubmitted(_) => "Submitted",
                Event::OrderAccepted(_) => "Accepted",
                Event::Fill(_) => "Fill",
                _ => continue,
            };
            said.push((kind, event.order_client_id().copied()));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    feed.shutdown().unwrap();
    assert!(said.iter().all(|(_, k)| *k == Some(in_flight)), "everything names its key: {said:?}");
    let accepted = said.iter().position(|(kind, _)| *kind == "Accepted").expect("the accept");
    let first_fill = said.iter().position(|(kind, _)| *kind == "Fill").expect("a fill");
    assert!(accepted < first_fill, "a fill reached the lane before its accept: {said:?}");
}

/// No fence: the pump's events go straight to the lane, and a stream of the whole account names its
/// threads without a symbol.
#[test]
fn without_a_fence_the_pump_sends_to_the_lane() {
    let (events, mut ingest) = event_channel(16);
    let feed = spawn_scripted("", events, None, key("in-flight"), Vec::new);
    assert_eq!(feed.pump.thread().name(), Some("test-lane-userdata"));
    assert_eq!(feed.resync.thread().name(), Some("test-lane-resync"));
    first_fill_is_the_live_one(&mut ingest);
    feed.shutdown().unwrap();
}

/// [`spawn_user`], the stream with no replay: one named thread, its fill on the lane, and the venue's own hook fired
/// on the RE-open (the scripted session ends, the next opens) and never on the first open.
#[test]
fn spawn_user_fires_its_hook_on_the_reopen_alone() {
    let (events, mut ingest) = event_channel(16);
    let (reopened, reopens) = mpsc::channel();
    let feed = spawn_user(WebsocketSessionUserSpec {
        venue: "test",
        lane: "test-lane",
        symbol: String::new(),
        events,
        fence: None,
        open: scripted_open(),
        decode: decode_fill(key("in-flight")),
        keepalive: None,
        idle_threshold: None,
        backoff: ReconnectBackoff::new(Duration::from_secs(1), Duration::from_secs(30)),
        on_reconnect: move || {
            let _ = reopened.send(());
        },
    });
    assert_eq!(feed.handle.thread().name(), Some("test-lane-userdata"));
    first_fill_is_the_live_one(&mut ingest);
    reopens.recv_timeout(SPAWN_DEADLINE).expect("the re-open fired the hook");
    assert!(reopens.try_recv().is_err(), "the first open fired nothing");
    feed.shutdown().unwrap();
}

/// The dial takes its window: a peer that accepts and says nothing fails it as the open's transport
/// failure, in the lanes' words.
#[test]
fn the_dial_gives_up_on_a_silent_peer_inside_its_window() {
    let dial = crate::silent_peer::dial_silent_peer("127.0.0.1:0", |url| {
        dial_user_stream(url, Duration::from_millis(300)).map(drop)
    });
    assert!(dial.failure.starts_with("connect: "), "the lanes' words: {}", dial.failure);
}
