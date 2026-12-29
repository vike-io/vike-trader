//! The ONE fake peer of this crate's negotiation suites: it answers the `Hello` with the
//! `Welcome.features` a test chooses, then RECORDS every frame the client sends, so "nothing was sent"
//! is `received.is_empty()`. A real `serve` cannot prove that: it answers the frame either way, which is
//! exactly what a client-side refusal must prevent. Beside it, the one typed data plan the suites send
//! ([`explained_data_plan`]).
//!
//! Compiled ONCE by the lib behind the `test-support` feature (only dev edges turn it on).

use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc;
use std::thread;

use vike_hub_protocol::frame::{BodyCodec, decode_body, read_frame, read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};

use crate::data_plan::{
    CoverageFinding, CoverageVerdict, DataPlan, DataPlanSeries, DataPlanSeriesRole,
    ExplainedDataPlan, PLAN_SCHEMA,
};
use crate::msgpack_body::write_reply;
use crate::proto::{PROTO_VERSION, Request, Response};

/// Accept ONE client and answer its `Hello` with a KEY-LESS `Welcome` (no nonce) advertising
/// `features`. Every later frame is recorded and answered: `Ping` with `Pong`, anything else with
/// `reply(&request)`, or a `Response::Error` where that is `None`. When the client hangs up (EOF), the
/// recorded requests arrive on the returned channel; the join handle lets a test assert a clean thread
/// exit.
///
/// Every frame gets an answer, so a client that DOES send never parks in `read_frame`, and a test whose
/// fake runs nothing still proves the write by the client failing on the ANSWER.
pub fn spawn_fake_peer(
    features: Vec<String>,
    reply: impl Fn(&Request) -> Option<Response> + Send + 'static,
) -> (SocketAddr, mpsc::Receiver<Vec<Request>>, thread::JoinHandle<()>) {
    fake_peer(features, reply, |request, _| request)
}

/// [`spawn_fake_peer`] that records the codec each request came in (`vike_hub_protocol::frame::BodyCodec`) instead.
/// Either peer answers each request in its codec through the backtesthub's own writer (`msgpack_body::write_reply`).
pub fn spawn_fake_peer_with_codecs(
    features: Vec<String>,
    reply: impl Fn(&Request) -> Option<Response> + Send + 'static,
) -> (SocketAddr, mpsc::Receiver<Vec<BodyCodec>>, thread::JoinHandle<()>) {
    fake_peer(features, reply, |_, codec| codec)
}

/// The one body of both peers: `record` keeps what a test reads of each request.
fn fake_peer<T: Send + 'static>(
    features: Vec<String>,
    reply: impl Fn(&Request) -> Option<Response> + Send + 'static,
    record: fn(Request, BodyCodec) -> T,
) -> (SocketAddr, mpsc::Receiver<Vec<T>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let (tx, rx) = mpsc::channel::<Vec<T>>();
    // NAMED, because `src/` is production to `crates/vike-ops/tests/hygiene/bare_thread_spawn_gate.rs`
    // even behind `test-support`.
    let spawned = thread::Builder::new().name("bhc-fake-peer".into()).spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept the client");
        match read_frame::<_, HandshakeFrame>(&mut stream) {
            Ok(HandshakeFrame::Hello { .. }) => {}
            other => panic!("fake peer expected Hello, got {other:?}"),
        }
        write_frame(
            &mut stream,
            &HandshakeReply::Welcome {
                proto_version: PROTO_VERSION,
                features,
                nonce: None,
                catalog: None,
            },
        )
        .expect("fake peer writes Welcome");
        let mut received = Vec::new();
        while let Ok(body) = read_frame_raw(&mut stream) {
            let codec = BodyCodec::of(&body);
            let Ok(request) = decode_body::<Request>(&body) else { break };
            let answer = match &request {
                Request::Ping => Response::Pong,
                other => reply(other)
                    .unwrap_or_else(|| Response::Error("fake peer: unexpected frame".to_string())),
            };
            received.push(record(request, codec));
            if write_reply(&mut stream, codec, &answer).is_err() {
                break;
            }
        }
        tx.send(received).expect("report what arrived");
    });
    (addr, rx, spawned.expect("spawn the fake peer thread"))
}

/// **A typed `data.explain` answer** (`crate::data_plan::ExplainedDataPlan`), the one the suites send: a plan of one
/// held bar series that opens a day late, with a note, and the armed coverage gate's verdict and its line.
pub fn explained_data_plan() -> ExplainedDataPlan {
    use vike_analytics::record::DataWarning;
    use vike_data::{SeriesCoverage, SeriesId, SeriesMissingSpan, SeriesShortfall};
    let id = SeriesId::of_words(vike_model::StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"))
        .expect("a series' words");
    let missing =
        SeriesMissingSpan { start_ms: 0, end_ms: 86_399_999, kind: SeriesShortfall::Leading };
    let coverage = SeriesCoverage {
        first_timestamp: 86_400_000,
        last_timestamp: 172_799_999,
        rows: 1_440,
        bytes: 4_096,
        parts: 1,
        dates: 1,
    };
    let series = DataPlanSeries {
        id: id.clone(),
        role: DataPlanSeriesRole::Price,
        coverage: Some(coverage),
        missing: vec![missing],
        input: None,
        conversion: None,
    };
    let plan = DataPlan {
        schema: PLAN_SCHEMA,
        store: "datahub 127.0.0.1:7878".to_string(),
        store_rung: None,
        store_rung_why: None,
        from_ms: Some(0),
        to_ms: Some(172_799_999),
        kind: "bar".to_string(),
        interval: "1m".to_string(),
        enumerable: true,
        gaps_unknown: false,
        series: vec![series],
        notes: vec![DataWarning::words_only("[walkforward] slices this window".to_string())],
    };
    let verdict = CoverageVerdict {
        findings: vec![CoverageFinding { id, spans: vec![missing], absent: false }],
        unprovable: false,
    };
    let line =
        "the store does not cover the window: kind=bar venue=binance symbol=BTCUSDT interval=1m";
    ExplainedDataPlan {
        plan,
        coverage: Some(verdict),
        universe: None,
        coverage_lines: Some(vec![DataWarning::words_only(line.to_string())]),
        universe_lines: None,
    }
}
