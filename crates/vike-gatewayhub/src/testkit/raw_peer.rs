//! A RAW gatewayhub peer: the handshake and the frames, with no client library between the test and
//! the bytes. It exists for the properties a real client hides: that the daemon refuses a Read key a
//! credentialed verb (the client refuses it locally, before anything is sent), that a refusal is the
//! coarse `bad mac`, the exact frames and sequence numbers of a stream, and how a fetch's frames are
//! paced.
//!
//! Compiled once, in the testkit (`crate::testkit`'s module doc).
//!
//! An order key it sends or reads is the test table's (`vike_order_sessions::test_support::table`), the scripted lane's table,
//! and crosses as a lease's does (`vike_gatewayhub_client::proto::LeaseKeysOut`): a lease frame (`TradeUp`, `TradeDown`)
//! is written through this connection's writer half, which puts the `TradeUp::OrderSessions` its keys and names need
//! before it, and read through its reader half, which takes each `TradeDown::OrderSessions` and reads on; its names are
//! numbers there (`vike_model::lease_names`). Every other frame (the handshake, a verb, a stream frame) is plain, its
//! names its words. A lease opens only after [`Raw::reads_order_keys`] (the daemon refuses any other).

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use vike_gatewayhub_client::proto::{
    GATEWAYHUB_DOMAIN, GATEWAYHUB_PROTO_VERSION, LeaseKeysIn, LeaseKeysOut, Request, Response,
    TRADE_ORDER_KEYS_WORD, TradeDown, TradeUp, decode_trade_down,
};
use vike_hub_protocol::auth::{self, HubKeys, Scope};
use vike_hub_protocol::frame::{decode_body, read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_market_stream::wire::{StreamDown, StreamUp};
use vike_model::accounts::account_keys::AccountRef;
use vike_order_sessions::test_support::table;

/// How long a raw read waits before the test calls the daemon dead.
pub const RAW_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether `T` is a lease frame, which crosses through the connection's lease halves (the module doc).
fn leased<T: 'static>() -> bool {
    use std::any::TypeId;
    let t = TypeId::of::<T>();
    t == TypeId::of::<TradeUp>() || t == TypeId::of::<TradeDown>()
}

/// One raw connection.
pub struct Raw {
    /// The socket.
    pub stream: TcpStream,
    /// The features the `Welcome` carried (after [`Raw::hello`]).
    pub features: Vec<String>,
    nonce: [u8; 32],
    /// The order keys this connection declared, and the daemon's it read (the module doc).
    keys_out: LeaseKeysOut,
    keys_in: LeaseKeysIn,
}

impl Raw {
    /// Connect, with no handshake.
    pub fn connect(addr: SocketAddr) -> Raw {
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).expect("connect");
        stream.set_read_timeout(Some(RAW_TIMEOUT)).expect("read timeout");
        stream.set_nodelay(true).expect("nodelay");
        Raw {
            stream,
            features: Vec::new(),
            nonce: [0; 32],
            keys_out: LeaseKeysOut::default(),
            keys_in: LeaseKeysIn::default(),
        }
    }

    /// Connect and authenticate under `scope` with `keys`, expecting `AuthOk`.
    pub fn open(addr: SocketAddr, keys: &HubKeys, scope: Scope) -> Raw {
        let mut raw = Raw::connect(addr);
        raw.hello();
        match raw.authenticate(keys.key_for(scope), scope) {
            HandshakeReply::AuthOk { scope: granted, .. } => assert_eq!(granted, scope),
            other => panic!("expected AuthOk, got {other:?}"),
        }
        raw
    }

    /// Send `Hello` and read the `Welcome`: `(version, features)`.
    pub fn hello(&mut self) -> (u32, Vec<String>) {
        self.hello_with_version(GATEWAYHUB_PROTO_VERSION)
    }

    /// [`Raw::hello`] announcing another protocol version.
    pub fn hello_with_version(&mut self, version: u32) -> (u32, Vec<String>) {
        self.send(&HandshakeFrame::Hello { proto_version: version });
        match self.recv::<HandshakeReply>() {
            HandshakeReply::Welcome { proto_version, features, nonce, .. } => {
                self.nonce = nonce.expect("the gatewayhub's Welcome carries a nonce");
                self.features = features.clone();
                (proto_version, features)
            }
            other => panic!("expected Welcome, got {other:?}"),
        }
    }

    /// The challenge the last `Welcome` carried (after [`Raw::hello`]).
    pub fn nonce(&self) -> [u8; 32] {
        self.nonce
    }

    /// Answer the challenge signing with `key` (any bytes: a wrong key is the point of some tests).
    pub fn authenticate(&mut self, key: &[u8], scope: Scope) -> HandshakeReply {
        self.authenticate_versioned(key, scope, GATEWAYHUB_PROTO_VERSION)
    }

    /// Answer the challenge with a ready-made `mac`: one signed elsewhere (another connection's
    /// nonce, another service's domain), which is the point of the replay and domain tests.
    pub fn authenticate_with_mac(&mut self, scope: Scope, mac: Vec<u8>) -> HandshakeReply {
        self.send(&HandshakeFrame::Auth { scope, mac });
        self.recv()
    }

    /// [`Raw::authenticate`] signing under another protocol version.
    pub fn authenticate_versioned(
        &mut self,
        key: &[u8],
        scope: Scope,
        version: u32,
    ) -> HandshakeReply {
        let mac = auth::sign(GATEWAYHUB_DOMAIN, key, &self.nonce, version, scope);
        self.send(&HandshakeFrame::Auth { scope, mac });
        self.recv()
    }

    /// Say the client reads the trade lease's order keys (`TRADE_ORDER_KEYS_WORD` in a `Reads`), as every client
    /// that opens a lease must. Never answered.
    pub fn reads_order_keys(&mut self) {
        self.send(&HandshakeFrame::Reads { features: vec![TRADE_ORDER_KEYS_WORD.to_string()] });
    }

    /// Write one frame: a lease frame with the declarations its keys and names need before it, any other plain (the
    /// module doc).
    pub fn send<T: Serialize + 'static>(&mut self, msg: &T) {
        if leased::<T>() {
            self.send_encoded(|out| write_frame(out, msg));
        } else {
            write_frame(&mut self.stream, msg).expect("write a frame");
        }
    }

    /// Write the whole frame `encode` appends (in another codec, or compact), the declarations its keys need before
    /// it, each a JSON `TradeUp::OrderSessions`, which a lease of either codec reads.
    pub fn send_encoded(&mut self, encode: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) {
        let mut bytes = Vec::new();
        self.keys_out
            .write_frame(&mut bytes, &table(), encode, |out, due| {
                write_frame(out, &TradeUp::OrderSessions(due))
            })
            .expect("write a frame");
        self.stream.write_all(&bytes).expect("write a frame");
    }

    /// Read one lease frame as a reader of this build does, named or compact (`compact`: the lease's account, on a
    /// lease that agreed the form), after the declarations before it: the frame and its body.
    pub fn recv_down(&mut self, compact: Option<AccountRef>) -> io::Result<(TradeDown, Vec<u8>)> {
        let sessions = table();
        loop {
            let body = read_frame_raw(&mut self.stream)?;
            match decode_trade_down(&body, compact, &sessions, &self.keys_in)? {
                TradeDown::OrderSessions(declared) => {
                    self.keys_in.take(declared, &sessions).map_err(io::Error::other)?;
                }
                frame => return Ok((frame, body)),
            }
        }
    }

    /// Write raw bytes (a torn or oversized frame).
    pub fn send_bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).expect("write bytes");
    }

    /// Read one frame, panicking on a fault or a timeout.
    pub fn recv<T: DeserializeOwned + 'static>(&mut self) -> T {
        self.try_recv().unwrap_or_else(|e| panic!("reading a frame: {e}"))
    }

    /// Read one frame, after the declarations before it: a lease frame through the reader half, any other plain (the
    /// module doc).
    pub fn try_recv<T: DeserializeOwned + 'static>(&mut self) -> io::Result<T> {
        let sessions = table();
        loop {
            let body = read_frame_raw(&mut self.stream)?;
            let down = self.keys_in.read_frame(&sessions, || decode_body::<TradeDown>(&body));
            if let Ok(TradeDown::OrderSessions(declared)) = down {
                self.keys_in.take(declared, &sessions).map_err(io::Error::other)?;
                continue;
            }
            if !leased::<T>() {
                return decode_body(&body);
            }
            return self.keys_in.read_frame(&sessions, || decode_body(&body));
        }
    }

    /// Read one frame with a custom wait.
    pub fn recv_within<T: DeserializeOwned + 'static>(&mut self, wait: Duration) -> io::Result<T> {
        self.stream.set_read_timeout(Some(wait))?;
        let r = self.try_recv();
        self.stream.set_read_timeout(Some(RAW_TIMEOUT))?;
        r
    }

    /// Whether the daemon has closed the connection (a read returns EOF or a reset) within `wait`.
    pub fn closed_within(&mut self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let mut byte = [0u8; 1];
        while Instant::now() < deadline {
            self.stream.set_read_timeout(Some(Duration::from_millis(50))).expect("timeout");
            match self.stream.read(&mut byte) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(e)
                    if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                Err(_) => return true,
            }
        }
        false
    }

    /// Open a stream for `venue` and return the `(session, epoch, heartbeat_ms)` of `DataOpened`.
    ///
    /// # Panics
    /// When `venue` is no venue's word (a raw frame is how a test sends one).
    pub fn open_stream(&mut self, venue: &str) -> (u64, u64, u64) {
        let venue = vike_model::Venue::from_word(venue).expect("a venue's word");
        self.send(&Request::DataOpen { venue, network: None });
        match self.recv::<Response>() {
            Response::DataOpened { session, epoch, heartbeat_ms } => (session, epoch, heartbeat_ms),
            other => panic!("expected DataOpened, got {other:?}"),
        }
    }

    /// Send one `StreamUp`.
    pub fn up(&mut self, frame: &StreamUp) {
        self.send(frame);
    }

    /// Read one `StreamDown`, in either body: every session's ticks are binary (`vike_market_stream::binary_ticks`),
    /// and a name the frame's key bound reads as `vike_market_stream::keyed::key_name` (a raw peer binds no keys).
    pub fn down(&mut self) -> StreamDown {
        read_frame_raw(&mut self.stream)
            .and_then(|body| vike_market_stream::binary_ticks::decode_stream_down(&body))
            .unwrap_or_else(|e| panic!("reading a stream frame: {e}"))
    }

    /// Read `StreamDown` frames until `pred` matches one, returning every frame read (the match last).
    /// Heartbeats are skipped.
    pub fn down_until(&mut self, mut pred: impl FnMut(&StreamDown) -> bool) -> Vec<StreamDown> {
        let mut out = Vec::new();
        loop {
            let frame = self.down();
            if matches!(frame, StreamDown::Heartbeat) {
                continue;
            }
            let hit = pred(&frame);
            out.push(frame);
            if hit {
                return out;
            }
        }
    }
}
