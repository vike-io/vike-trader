//! [`route_dial`] and [`RouteStream`] against a loopback WebSocket venue: the dial authenticates with the seam's own
//! Bearer, a mint the venue refused is its answer (no link outage) and one never reached a transport end; the stream
//! answers the server's ping as liveness, hands the engine one message a frame, and ends on the server's close.

use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver, Sender};

use tungstenite::Message;
use vike_bridge_core::data_client::bus::engine::DataClientBusEnd;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_transport::websocket::is_timeout;
use vike_venues::venue_timings::VenueTimingsReconnect;

use super::*;
use crate::transport::sign::AuthError;

/// What the venue does next.
enum Say {
    Text(&'static str),
    Ping,
    Close,
}

/// A loopback venue: it accepts one socket after another, reports every text frame it hears (`pong` for a pong,
/// `closed` when a socket ends) and says what it is told. Its thread outlives the test.
fn venue() -> (String, Receiver<String>, Sender<Say>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("ws://{}/v1beta3/crypto/us", listener.local_addr().expect("addr"));
    let (heard_tx, heard) = mpsc::channel();
    let (say, said) = mpsc::channel::<Say>();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let Ok(mut ws) = tungstenite::accept(stream) else { return };
            // After the handshake: a read timeout there would cut it short.
            ws.get_ref().set_read_timeout(Some(Duration::from_millis(20))).expect("a read timeout");
            loop {
                while let Ok(next) = said.try_recv() {
                    let _ = match next {
                        Say::Text(text) => ws.send(Message::Text(text.into())),
                        Say::Ping => ws.send(Message::Ping(Vec::new().into())),
                        Say::Close => ws.close(None),
                    };
                }
                match ws.read() {
                    Ok(Message::Text(text)) => {
                        let _ = heard_tx.send(text.as_str().to_string());
                    }
                    Ok(Message::Pong(_)) => {
                        let _ = heard_tx.send("pong".to_string());
                    }
                    Ok(_) => {}
                    Err(e) if is_timeout(&e) => {}
                    Err(_) => {
                        let _ = heard_tx.send("closed".to_string());
                        break;
                    }
                }
            }
        }
    });
    (url, heard, say)
}

/// The next thing the venue heard.
fn next(heard: &Receiver<String>) -> String {
    heard.recv_timeout(Duration::from_secs(5)).expect("the venue heard it")
}

/// A token whose mint answers `minted`.
fn token(minted: fn() -> Result<(String, u64), AuthError>) -> Arc<TokenSource> {
    Arc::new(TokenSource::with_clock_and_exchanger(
        Box::new(|| 1_000_000),
        Box::new(move |_body: &str| minted()),
    ))
}

/// A session polling every 20 ms with no idle bound of its own (the engine's driver judges it).
fn opts() -> WebsocketSessionMarketOptions<'static> {
    WebsocketSessionMarketOptions {
        subscribe: None,
        keepalive: None,
        ack_timeout: None,
        idle_threshold: None,
        read_timeout: Duration::from_millis(20),
        backoff: VenueTimingsReconnect::fixed(Duration::from_secs(3), "a test"),
        connect_timeout: Some(Duration::from_secs(5)),
        notice: None,
    }
}

/// The next text frame the stream reads, past its poll ticks.
fn frame(
    stream: &mut dyn WebsocketSessionMarketStream,
) -> Result<String, WebsocketSessionUserError> {
    for _ in 0..250 {
        match stream.read_frame() {
            Err(WebsocketSessionUserError::Timeout) => continue,
            other => return other,
        }
    }
    panic!("the stream read nothing in 5 s")
}

/// **The dial authenticates with the seam's own Bearer, and a batch is one message a frame**: the venue hears the
/// OAuth auth frame first; a frame holding three messages (two keys of one coin and another coin) reaches the engine
/// as three frames in order, each a one-message array the reader routes by its own key; a frame of one message comes
/// as it was.
#[test]
fn the_dial_authenticates_and_a_batch_is_one_message_a_frame() {
    let (url, heard, say) = venue();
    let dial = route_dial(token(|| Ok(("tok".to_string(), 900))));
    let mut stream = dial(&url, &opts()).expect("the dial");
    assert_eq!(next(&heard), auth_frame("tok").to_string());
    say.send(Say::Text(
        r#"[{"T":"q","S":"BTC/USD","bp":1.0,"ap":2.0},{"T":"t","S":"BTC/USD","p":1.5,"s":0.1},{"T":"q","S":"ETH/USD","bp":3.0,"ap":4.0}]"#,
    ))
    .expect("the venue");
    let frames: Vec<serde_json::Value> = (0..3)
        .map(|_| serde_json::from_str(&frame(&mut *stream).expect("a frame")).expect("json"))
        .collect();
    let keys: Vec<(String, String)> = frames
        .iter()
        .map(|f| {
            let m = &f.as_array().expect("an array")[0];
            (m["T"].as_str().unwrap().to_string(), m["S"].as_str().unwrap().to_string())
        })
        .collect();
    assert!(frames.iter().all(|f| f.as_array().is_some_and(|a| a.len() == 1)), "{frames:?}");
    assert_eq!(
        keys,
        [("q", "BTC/USD"), ("t", "BTC/USD"), ("q", "ETH/USD")]
            .map(|(t, s)| (t.to_string(), s.to_string()))
    );
    let single = r#"[{"T":"success","msg":"authenticated"}]"#;
    say.send(Say::Text(single)).expect("the venue");
    assert_eq!(frame(&mut *stream).expect("a frame"), single);
}

/// **The server's ping is answered and counts as the socket's liveness, and a server close ends the stream**: the
/// stream answers the ping with a pong inside its read (the engine sees no frame), its idle clock restarts on it, so a
/// quiet key on a live socket never trips the row's idle bound, and the venue's close is the read's end, which the
/// engine's driver says to every stream of the connection and redials.
#[test]
fn a_ping_is_answered_as_liveness_and_a_server_close_ends_the_stream() {
    let (url, heard, say) = venue();
    let dial = route_dial(token(|| Ok(("tok".to_string(), 900))));
    let mut stream = dial(&url, &opts()).expect("the dial");
    let _auth = next(&heard);
    std::thread::sleep(Duration::from_millis(300));
    let quiet = stream.since_last_frame();
    assert!(quiet >= Duration::from_millis(250), "silent since the dial: {quiet:?}");
    say.send(Say::Ping).expect("the venue");
    for _ in 0..50 {
        let _ = stream.read_frame();
        if stream.since_last_frame() < quiet {
            break;
        }
    }
    assert!(stream.since_last_frame() < quiet, "the ping is the socket's liveness");
    assert_eq!(next(&heard), "pong", "the ping is answered");
    say.send(Say::Close).expect("the venue");
    assert!(
        matches!(frame(&mut *stream), Err(WebsocketSessionUserError::Closed(_))),
        "the server's close ends the stream"
    );
}

/// **A mint the venue refused is its answer, one never reached a transport end** (decision 0336): a refused token
/// exchange (about the credentials) fails the dial in the `Answered` word, so its quote streams say `Stale`, never a
/// gap the link dead-man counts; a mint that never reached the venue, and a dial that found nobody, are a transport
/// end, a `GapStart`. Nothing is dialled behind a failed mint.
#[test]
fn a_refused_mint_is_the_venues_answer_and_an_unreached_one_a_transport_end() {
    let (url, heard, _say) = venue();
    let refused = route_dial(token(|| Err(AuthError::Exchange("401 invalid_client".into()))));
    let failed = refused(&url, &opts()).err().expect("a refused mint fails the dial");
    assert_eq!(failed.end, DataClientBusEnd::Answered, "{failed:?}");
    assert!(heard.recv_timeout(Duration::from_millis(200)).is_err(), "nothing was dialled");
    let unreached = route_dial(token(|| Err(AuthError::Transport("connect refused".into()))));
    let failed = unreached(&url, &opts()).err().expect("an unreached mint fails the dial");
    assert_eq!(failed.end, DataClientBusEnd::Transport, "{failed:?}");
    let nobody = route_dial(token(|| Ok(("tok".to_string(), 900))));
    let failed = nobody("ws://127.0.0.1:9/v2/iex", &opts()).err().expect("nobody listens");
    assert_eq!(failed.end, DataClientBusEnd::Transport, "{failed:?}");
}
