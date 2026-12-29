//! **The venue of the order-id goldens** (`crates/bridges/ctrader/tests/offline/order_id_goldens.rs`): a fake cTrader
//! that keeps every frame the client writes BYTE FOR BYTE, answers the handshake as the scripted fake does
//! (`script_reply`) and every reconcile with the book the test hands it, and writes to the client exactly the frames a
//! test sends it, in that order: the venue's answers whose order ids a decoder must parse. It answers no order
//! request by itself; the test does.
//!
//! [`WireRig`] is the seam the goldens drive the bridge through: a golden names an order by its text id and the rig
//! hands it to the client's doors, so how the client is built and which door it takes may change under the goldens
//! (plan D's N5″-4, the keyed doors) without an edit to them. Since N5″-4 the rig owns the host's order-key table,
//! hands every order to the doors by its key in that table, and reads every order event back keyed by it
//! ([`WireRig::events`] fails a golden whose event leaves unkeyed or under another key).
//!
//! [`WireRig::start_beside_data`] is the same rig with market data held on the SAME socket, as production's one
//! socket per account carries both (`crate::transport::CtraderClient`): the goldens run on it too, so every order
//! request is pinned byte for byte while market data rides beside it (the guard of every move of ctrader's market
//! data onto the one engine, decision 0333).

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use prost::Message;
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_data::{DataClient, NoopSink, RecordingSink};
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderCancelIntent, OrderRequest};
use vike_order_sessions::OrderSessions;

use super::fake::AccountsScript;
use super::serve::script_reply;
use super::{execution_with_no_halt, kept_list_for_tests, unengaged_halt_sentinel};
use crate::execution::ExecutionClientCtrader;
use crate::feed::DataClientBusVenueCtrader;
use crate::transport::CtraderClient;
use crate::transport::connection::{ConnectionConfig, connect_and_auth_execution};
use crate::transport::framing;
use crate::transport::proto::{ProtoMessage, ProtoOaReconcileRes, pt};

/// How long a golden waits for what it expects (a frame, an event) before it compares what it has.
const WAIT: Duration = Duration::from_secs(15);
/// How long a golden then waits for anything MORE, so a frame or an event too many is seen as one.
const SETTLE: Duration = Duration::from_millis(150);

/// The fake venue: [`WireVenue::written`] is every frame the client wrote, on every connection, in order.
pub struct WireVenue {
    addr: SocketAddr,
    written: Arc<Mutex<Vec<Vec<u8>>>>,
    outbox: Sender<Vec<u8>>,
    hang_up: Arc<AtomicBool>,
}

impl WireVenue {
    /// Listen on loopback; every connection is answered with `book` at each `RECONCILE_REQ`.
    pub fn start(book: ProtoOaReconcileRes) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the wire venue");
        let addr = listener.local_addr().expect("the wire venue's address");
        let written = Arc::new(Mutex::new(Vec::new()));
        let (outbox, inbox) = mpsc::channel();
        let hang_up = Arc::new(AtomicBool::new(false));
        let (kept, hang) = (written.clone(), hang_up.clone());
        std::thread::Builder::new()
            .name("wire-venue".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { return };
                    if !serve_one(stream, &book, &kept, &inbox, &hang) {
                        return;
                    }
                }
            })
            .expect("spawn wire venue thread");
        Self { addr, written, outbox, hang_up }
    }

    /// The address to dial; reading it holds the kept ctrader list an order's USER name is read through.
    pub fn addr(&self) -> SocketAddr {
        kept_list_for_tests();
        self.addr
    }

    /// Every frame of `payload_type` the client wrote, whole (length prefix and envelope): waits until there are
    /// `want`, then [`SETTLE`] more for one too many.
    pub fn frames_of(&self, payload_type: u32, want: usize) -> Vec<Vec<u8>> {
        let of_type = || -> Vec<Vec<u8>> {
            self.written
                .lock()
                .expect("written lock")
                .iter()
                .filter(|frame| {
                    ProtoMessage::decode(&frame[4..]).is_ok_and(|m| m.payload_type == payload_type)
                })
                .cloned()
                .collect()
        };
        let deadline = Instant::now() + WAIT;
        while of_type().len() < want && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(SETTLE);
        of_type()
    }

    /// Write one frame to the client: `body` of `payload_type` under the envelope id `client_msg_id`.
    pub fn send(&self, payload_type: u32, body: &[u8], client_msg_id: &str) {
        self.outbox
            .send(framing::encode(payload_type, body, client_msg_id))
            .expect("the wire venue is serving");
    }

    /// Close the current connection; the next one is served as the first was.
    pub fn hang_up(&self) {
        self.hang_up.store(true, Ordering::SeqCst);
    }
}

/// Serve one connection until it ends (`true`: accept the next) or the venue is dropped (`false`).
fn serve_one(
    mut stream: TcpStream,
    book: &ProtoOaReconcileRes,
    written: &Mutex<Vec<Vec<u8>>>,
    inbox: &Receiver<Vec<u8>>,
    hang_up: &AtomicBool,
) -> bool {
    stream.set_read_timeout(Some(Duration::from_millis(10))).ok();
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        if hang_up.swap(false, Ordering::SeqCst) {
            let _ = stream.shutdown(Shutdown::Both);
            return true;
        }
        loop {
            match inbox.try_recv() {
                Ok(frame) => {
                    if stream.write_all(&frame).is_err() {
                        return true;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
        let mut chunk = [0u8; 8192];
        match stream.read(&mut chunk) {
            Ok(0) => return true,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => return true,
        }
        while buffer.len() >= 4 {
            let len = u32::from_be_bytes(buffer[..4].try_into().expect("four bytes")) as usize;
            if buffer.len() < 4 + len {
                break;
            }
            let frame: Vec<u8> = buffer.drain(..4 + len).collect();
            let Ok(msg) = ProtoMessage::decode(&frame[4..]) else { continue };
            written.lock().expect("written lock").push(frame);
            let replies = match msg.payload_type {
                pt::RECONCILE_REQ => vec![(pt::RECONCILE_RES, book.encode_to_vec())],
                // The test answers every order request itself.
                pt::NEW_ORDER_REQ => Vec::new(),
                _ => script_reply(&msg, AccountsScript::OneDemo, false),
            };
            for (payload_type, body) in replies {
                if stream.write_all(&framing::encode(payload_type, &body, "srv")).is_err() {
                    return true;
                }
            }
        }
    }
}

/// The market data of a [`WireRig::start_beside_data`] rig: the data view and the one client that owns the socket both
/// views ride.
struct WireData {
    // Dropped before the client that owns the socket.
    _view: DataClientBusClient<DataClientBusVenueCtrader>,
    _client: CtraderClient,
}

/// A connected execution client over a [`WireVenue`], driven by text order ids.
pub struct WireRig {
    // Dropped first: the client's actor stops while its venue still listens.
    exec: ExecutionClientCtrader,
    /// `Some` on a [`Self::start_beside_data`] rig, whose actor it owns: dropped after the exec view, before the venue.
    _data: Option<WireData>,
    ingest: tokio::sync::mpsc::Receiver<Ingest>,
    /// The host's order-key table the client was handed (`ConnectionConfig::order_sessions`).
    sessions: Arc<OrderSessions>,
    pub venue: WireVenue,
}

impl WireRig {
    /// A client connected to a fresh venue whose reconciles answer `book`. `root`/`tag` name its unengaged HALT
    /// sentinel ([`execution_with_no_halt`]).
    pub fn start(book: ProtoOaReconcileRes, root: &Path, tag: &str) -> Self {
        let venue = WireVenue::start(book);
        let config = ConnectionConfig::for_test(venue.addr(), "cid", "secret", "token");
        let sessions = config.order_sessions.clone();
        let (events, ingest) = event_channel(256);
        let handle = connect_and_auth_execution(config, Arc::new(NoopSink), events.clone())
            .expect("the handshake completes");
        let exec = execution_with_no_halt(handle, events, root, tag);
        Self { exec, _data: None, ingest, sessions, venue }
    }

    /// [`Self::start`] with market data held on the SAME socket: one [`CtraderClient`] carries the exec view and a data
    /// view, which holds `EURUSD`'s quotes and its one-minute bars (its spots, a trend-bar seed and the live trend bars)
    /// before this returns, the venue's first price already in.
    pub fn start_beside_data(book: ProtoOaReconcileRes, root: &Path, tag: &str) -> Self {
        let venue = WireVenue::start(book);
        let config = ConnectionConfig::for_test(venue.addr(), "cid", "secret", "token");
        let sessions = config.order_sessions.clone();
        let (events, ingest) = event_channel(256);
        let sink = Arc::new(RecordingSink::default());
        let client =
            CtraderClient::connect(config, sink.clone(), events, crate::feed::row_for_tests())
                .expect("the handshake completes");
        let exec = client.exec().with_halt_path(unengaged_halt_sentinel(root, tag));
        let mut view = client.data();
        let symbol = Symbol::new("EURUSD");
        view.subscribe_quotes(symbol).expect("EURUSD's quotes");
        let minute = BarInterval::from_word("1m").expect("a bar interval");
        view.subscribe_bars(symbol, minute).expect("EURUSD's one-minute bars");
        venue.frames_of(pt::SUBSCRIBE_LIVE_TRENDBAR_REQ, 1);
        let deadline = Instant::now() + WAIT;
        while sink.quotes().is_empty() {
            assert!(
                Instant::now() < deadline,
                "the venue's first price never reached the data view"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let data = Some(WireData { _view: view, _client: client });
        Self { exec, _data: data, ingest, sessions, venue }
    }

    /// The key of `order_client_id` in the rig's table, as the host reads an order's text in.
    fn key(&self, order_client_id: &str) -> OrderIdKey {
        self.sessions.parse(order_client_id)
    }

    pub fn submit(&mut self, order: &OrderRequest) {
        self.try_submit(order).expect("a key the table gave");
    }

    pub fn cancel(&mut self, order_client_id: &str) {
        let key = self.key(order_client_id);
        self.try_cancel(key).expect("a key the table gave");
    }

    pub fn modify(&mut self, order: &OrderRequest, new_qty: Option<f64>, new_price: Option<f64>) {
        self.try_modify(order, new_qty, new_price).expect("a key the table gave");
    }

    /// The client's submit door with `order`'s key as it is, one the rig's table may never have given: the door's answer.
    pub fn try_submit(&mut self, order: &OrderRequest) -> Result<(), &'static str> {
        self.exec.submit(order, &self.sessions)
    }

    /// [`Self::try_submit`]'s cancel twin.
    pub fn try_cancel(&mut self, key: OrderIdKey) -> Result<(), &'static str> {
        self.exec.cancel(key, &self.sessions, OrderCancelIntent::Unspecified)
    }

    /// [`Self::try_submit`]'s modify twin.
    pub fn try_modify(
        &mut self,
        order: &OrderRequest,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        self.exec.modify(order, &self.sessions, new_qty, new_price)
    }

    /// [`ExecutionClientCtrader::close_all`]: the id of each close it wrote.
    pub fn close_all(&self, positions: &[(i64, i64)]) -> Vec<String> {
        self.exec.close_all(positions).iter().map(|id| id.as_str().to_owned()).collect()
    }

    /// Every event on the ingest lane: waits until there are `want`, then [`SETTLE`] more for one too many. Each
    /// event that names an order carries a key of the rig's table (the host's).
    pub fn events(&mut self, want: usize) -> Vec<Event> {
        let deadline = Instant::now() + WAIT;
        let mut got = Vec::new();
        while got.len() < want && Instant::now() < deadline {
            self.drain_into(&mut got);
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(SETTLE);
        self.drain_into(&mut got);
        got
    }

    fn drain_into(&mut self, got: &mut Vec<Event>) {
        while let Ok(ingest) = self.ingest.try_recv() {
            let Ingest::Event(event) = ingest else { continue };
            if let Some(&key) = event.order_client_id().filter(|key| !key.is_empty()) {
                assert!(
                    !self.sessions.render(key).is_empty(),
                    "an order's event carries a key of the host's table: {event:?}"
                );
            }
            got.push(event);
        }
    }
}
