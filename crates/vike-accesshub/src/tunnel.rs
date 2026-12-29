//! **`/v1/tunnel/<hub>`: a PC's hub connection through the door** (the research-cloud plan's row 11.3).
//! `vike-cloud-tunnel` on the PC carries the bytes of one hub connection over a WebSocket; this end runs the SERVER side of the hub's own
//! handshake on them (`vike_hub_protocol::handshake::run_keyed_handshake_then`), then carries them on to the real hub.
//!
//! - **No page's.** A request carrying an `Origin` is 403: a browser has no device key to sign with.
//! - **The greeting is the real hub's.** The `Welcome` the PC reads carries the hub's own protocol version and
//!   features, as the door last read them ([`Tunnels::face`]: one `Hello` to the hub the first time, kept after), and
//!   the door's own nonce.
//! - **The device is admitted by the door's registrations alone** (`vike_secrets::cloud_devices`, what
//!   `/v1/device/confirm` recorded): a key with no row, a revoked one or one past its 30 days is `access denied`,
//!   and the row's role is always `backtester`. The signature is the PC's, over the door's nonce: the PC's key never
//!   leaves it. The handshake ends at `vike_hub_protocol::limits::SERVER_HANDSHAKE_DEADLINE` from the upgrade, however
//!   many pings, pongs or empty messages a stranger sends meanwhile (`WsBytes`).
//! - **Then the real hub, for the device's user.** Once the device is admitted, and BEFORE it hears `AuthOk`, the door
//!   takes one of the user's [`PER_USER`] tunnels and one of the process's dial slots within the user's share (row
//!   10.5) and dials the hub as its own device acting for the registration's user and tariff (row 10.4). A hub that
//!   greets otherwise than the PC was told (a restart into another version) refuses the tunnel "connect again", and the
//!   door forgets the old greeting. Each refusal is `crate::refusals::RefusalTunnel`'s line as the `AuthDenied` reason.
//! - **Then the bytes** (`vike_cloud_tunnel::pump::pump`), both ways, until either side ends; the slot and the user's tunnel
//!   are held for as long.
//!
//! ⚠ The door's own dial says, after its handshake, that it reads the hubs' refusal frame (`HandshakeFrame::Reads`),
//! and the PC's program says the same once it hears `AuthOk`, which the hub takes again. A program older than that
//! frame would be sent refusal frames it cannot read: none dials through a cloud tunnel, which ships with this build.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tungstenite::{Message, WebSocket};
use vike_cloud_tunnel::pump::{POLL, pump};
use vike_hub_protocol::access::{AccessEntry, AccessList, Hub, Person, Role};
use vike_hub_protocol::auth::{BACKTESTHUB_DOMAIN, DATAHUB_DOMAIN, Domain, HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::conn::HubConnection;
use vike_hub_protocol::device::{TUNNEL_HUBS, TUNNEL_PATH_PREFIX};
use vike_hub_protocol::frame::{MAX_FRAME_LEN, connect_bounded, read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{
    HandshakeFrame, HandshakeOutcome, HandshakeReply, HandshakeSpec, run_keyed_handshake_then,
};
use vike_hub_protocol::limits::{CLIENT_HANDSHAKE_DEADLINE, SERVER_HANDSHAKE_DEADLINE};
use vike_hub_protocol::plane::Plane;
use vike_hub_protocol::slots::{DialSlot, DialSlots};
use vike_hub_protocol::stream::HubSocket;
use vike_secrets::cloud_devices::find;
use vike_transport::server::{
    MAX_BODY_BYTES, Request, ServerStream, accept_websocket, websocket_accept_key, write_response,
};
use vike_utility::mutex::lock;

use crate::door::{Door, PerUser, UserHold};
use crate::refusals::RefusalTunnel;

/// The most tunnels one user holds through the door at once.
pub(crate) const PER_USER: usize = 2;

/// What a hub says of itself before anyone authenticates: its protocol version and its features, the door's own
/// `person-auth` aside (the handshake adds it for the list the door holds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Face {
    proto_version: u32,
    features: Vec<String>,
}

impl Face {
    fn of(proto_version: u32, features: &[String]) -> Face {
        let features = features
            .iter()
            .filter(|f| f.as_str() != vike_hub_protocol::access::FEATURE_PERSON_AUTH)
            .cloned()
            .collect();
        Face { proto_version, features }
    }
}

/// What the PC's tunnels dial and count.
pub(crate) struct Tunnels {
    backtest: String,
    datahub: String,
    /// The door's own device key (`server/accesshub`), with no slots: a tunnel takes its own and holds it.
    keys: HubKeys,
    slots: Arc<DialSlots>,
    /// The registrations (`vike_secrets::cloud_devices::devices_path`).
    devices: PathBuf,
    /// Each hub's greeting as last read: the backtest hub's, then the data hub's.
    faces: Mutex<[Option<Face>; 2]>,
    /// The tunnels each user holds now, at most [`PER_USER`].
    live: PerUser,
}

/// A tunnel the hub took: its socket, and what it holds while it lives.
struct Through {
    hub: TcpStream,
    _slot: DialSlot,
    _user: UserHold,
}

/// The plane a tunnel's path names (`/v1/tunnel/backtesthub`, `/v1/tunnel/datahub`).
pub(crate) fn plane_of(path: &str) -> Option<Plane> {
    match path.strip_prefix(TUNNEL_PATH_PREFIX)? {
        hub if hub == TUNNEL_HUBS[0] => Some(Plane::Backtest),
        hub if hub == TUNNEL_HUBS[1] => Some(Plane::Data),
        _ => None,
    }
}

/// A plane's word, its handshake's domain, the hub its rows are judged for and the version a `Hello` to it names.
fn hub_of(plane: Plane) -> (&'static str, Domain, Hub, u32) {
    match plane {
        Plane::Backtest => (
            TUNNEL_HUBS[0],
            BACKTESTHUB_DOMAIN,
            Hub::Backtesthub,
            vike_backtesthub_client::proto::PROTO_VERSION,
        ),
        Plane::Data => (
            TUNNEL_HUBS[1],
            DATAHUB_DOMAIN,
            Hub::Datahub,
            vike_datahub_client::proto::PROTO_VERSION,
        ),
    }
}

impl Tunnels {
    /// Tunnels to the hubs at `backtest` and `datahub`, dialled as `keys` (the door's own device key) under `slots`,
    /// admitting the devices `devices` records.
    pub(crate) fn new(
        backtest: String,
        datahub: String,
        keys: HubKeys,
        slots: Arc<DialSlots>,
        devices: PathBuf,
    ) -> Tunnels {
        Tunnels {
            backtest,
            datahub,
            keys,
            slots,
            devices,
            faces: Mutex::default(),
            live: PerUser::new(PER_USER, usize::MAX),
        }
    }

    fn addr(&self, plane: Plane) -> &str {
        match plane {
            Plane::Backtest => &self.backtest,
            Plane::Data => &self.datahub,
        }
    }

    fn slot_of(plane: Plane) -> usize {
        match plane {
            Plane::Backtest => 0,
            Plane::Data => 1,
        }
    }

    /// The hub's greeting: the one last read, else one `Hello` to it now.
    fn face(&self, plane: Plane) -> io::Result<Face> {
        if let Some(face) = lock(&self.faces)[Self::slot_of(plane)].clone() {
            return Ok(face);
        }
        let (_, _, _, version) = hub_of(plane);
        let mut sock = connect_bounded(self.addr(plane))?;
        sock.set_read_timeout(Some(CLIENT_HANDSHAKE_DEADLINE))?;
        sock.set_write_timeout(Some(CLIENT_HANDSHAKE_DEADLINE))?;
        write_frame(&mut sock, &HandshakeFrame::Hello { proto_version: version })?;
        let face = match serde_json::from_slice(&read_frame_raw(&mut sock)?) {
            Ok(HandshakeReply::Welcome { proto_version, features, .. }) => {
                Face::of(proto_version, &features)
            }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "the hub did not greet")),
        };
        lock(&self.faces)[Self::slot_of(plane)] = Some(face.clone());
        Ok(face)
    }

    /// Forget the hub's greeting: the next tunnel reads it again.
    fn forget(&self, plane: Plane) {
        lock(&self.faces)[Self::slot_of(plane)] = None;
    }

    /// One of `sub`'s tunnels, or the refusal when it holds [`PER_USER`].
    fn enter(&self, sub: &str) -> Result<UserHold, RefusalTunnel> {
        self.live.enter(sub).ok_or(RefusalTunnel::PerUser { most: PER_USER })
    }

    /// The access list a tunnel's handshake admits by: the registrations, each at `backtester`, a revoked or expired
    /// one revoked.
    fn access(&self) -> AccessList {
        let devices = self.devices.clone();
        AccessList::new(move |key_id| {
            let row = find(&devices, key_id)
                .map_err(|e| tracing::error!(error = %e, "accesshub: the registrations could not be read"))
                .ok()
                .flatten()?;
            let expired = row.expires_ms <= crate::pass::now_s().saturating_mul(1000);
            Some(AccessEntry {
                person: row.sub,
                device: row.device,
                role: Role::Backtester.stored().to_string(),
                public_key: row.public_key,
                revoked: row.revoked || expired,
            })
        })
    }

    /// **The real hub, dialled for the admitted `person`** under `scope`, held to the greeting the PC read (`face`).
    fn through(
        &self,
        plane: Plane,
        face: &Face,
        person: &Person,
        scope: Scope,
    ) -> Result<Through, RefusalTunnel> {
        let (word, domain, _, _) = hub_of(plane);
        let unreached = |why: String| RefusalTunnel::HubUnreached { hub: word, why };
        // The row the handshake admitted, read again for its tariff (the access list carries none).
        let row = find(&self.devices, &person.key_id)
            .map_err(unreached)?
            .ok_or_else(|| unreached("the registration left as it was admitted".to_string()))?;
        let user = self.enter(&row.sub)?;
        let slots = self.slots.for_user(&row.sub);
        let slot = slots.take(plane).map_err(|e| unreached(e.to_string()))?;
        let keys = self.keys.clone().acting_for(row.sub, row.tariff);
        let dialled = HubConnection::connect_authed_on(
            self.addr(plane),
            &keys,
            scope,
            plane,
            domain,
            face.proto_version,
        );
        let conn = match dialled {
            Ok(conn) => conn,
            Err(HubCallError::Protocol(_)) => {
                self.forget(plane);
                return Err(RefusalTunnel::HubChanged { hub: word });
            }
            Err(e) => return Err(unreached(e.to_string())),
        };
        if Face::of(face.proto_version, conn.features()) != *face {
            self.forget(plane);
            return Err(RefusalTunnel::HubChanged { hub: word });
        }
        Ok(Through { hub: conn.into_stream(), _slot: slot, _user: user })
    }
}

/// **`GET /v1/tunnel/<hub>`**: no page's, then the hub's greeting known, the upgrade, the handshake and the bytes.
/// `leftover` is what the request read took past the request.
pub(crate) fn upgrade<S: ServerStream + Read>(
    door: &Door,
    plane: Plane,
    request: &Request,
    leftover: Vec<u8>,
    stream: &mut S,
) {
    let close = [("Connection", "close")];
    if request.header("origin").is_some() {
        let _ = write_response(stream, 403, &close, b"");
        return;
    }
    let Some(tunnels) = door.tunnels.as_ref() else {
        let _ = write_response(stream, 404, &close, b"");
        return;
    };
    let Some(key) = websocket_accept_key(request) else {
        let _ = write_response(stream, 400, &close, b"a WebSocket upgrade is asked here");
        return;
    };
    let face = match tunnels.face(plane) {
        Ok(face) => face,
        Err(e) => {
            tracing::warn!(error = %e, "accesshub: a tunnel's hub did not greet");
            let _ = write_response(stream, 502, &close, b"the hub behind this door did not answer");
            return;
        }
    };
    let Ok(mut ws) = accept_websocket(stream, &key, leftover, MAX_BODY_BYTES) else { return };
    let Ok(sock) = ws.get_ref().socket().try_clone() else { return };
    let (_, domain, hub, _) = hub_of(plane);
    let keys = HubKeys::new(Vec::new(), Vec::new()).with_access(tunnels.access());
    let spec = HandshakeSpec {
        domain,
        hub,
        proto_version: face.proto_version,
        plane: Some(plane),
        features: &face.features,
        deadline: SERVER_HANDSHAKE_DEADLINE,
        reply_ceiling: MAX_FRAME_LEN,
    };
    let mut through = None;
    let by = Instant::now() + SERVER_HANDSHAKE_DEADLINE;
    let mut bytes = WsBytes { ws: &mut ws, sock, held: Vec::new(), at: 0, by };
    let outcome = run_keyed_handshake_then::<serde::de::IgnoredAny>(
        &mut bytes,
        &keys,
        spec,
        |_| Ok(()),
        None,
        |_| "a verb",
        |note| tracing::debug!(?note, "accesshub: a tunnel's handshake"),
        |person, scope| {
            let taken = tunnels.through(plane, &face, person, scope).map_err(|e| e.rendered())?;
            through = Some(taken);
            Ok(())
        },
    );
    let leftover = bytes.held.split_off(bytes.at);
    // It holds the WebSocket, and a socket of its own whose drop would keep that borrow alive to the scope's end.
    drop(bytes);
    let (HandshakeOutcome::Authed { .. }, Some(through)) = (outcome, through) else { return };
    if ws.get_ref().socket().set_read_timeout(Some(POLL)).is_err() {
        return;
    }
    let Through { hub: peer, _slot, _user } = through;
    pump(&mut ws, peer, &leftover);
}

/// A WebSocket read and written as the byte stream it carries, for the hub's handshake: each binary message is the
/// stream's next bytes, a close its end; `sock` (the socket under it) takes the handshake's read timeouts.
///
/// ⚠ A ping, a pong or an empty message carries no byte, so one read may take many messages: `by`, the handshake's
/// end, is checked before each, or a stranger pinging every few seconds would hold the connection for ever.
struct WsBytes<'a, T: Read + Write> {
    ws: &'a mut WebSocket<T>,
    sock: TcpStream,
    held: Vec<u8>,
    at: usize,
    by: Instant,
}

impl<T: Read + Write> Read for WsBytes<'_, T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.held.len() {
            let left = self.by.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the handshake deadline passed before the frame was complete",
                ));
            }
            self.sock.set_read_timeout(Some(left))?;
            match self.ws.read() {
                Ok(Message::Binary(bytes)) => {
                    self.held = bytes.to_vec();
                    self.at = 0;
                }
                Ok(Message::Close(_)) => return Ok(0),
                Ok(Message::Text(_)) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a tunnel carries binary messages",
                    ));
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) => return Err(e),
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    return Ok(0);
                }
                Err(e) => return Err(io::Error::other(e.to_string())),
            }
        }
        let n = buffer.len().min(self.held.len() - self.at);
        buffer[..n].copy_from_slice(&self.held[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl<T: Read + Write> Write for WsBytes<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.ws
            .send(Message::binary(bytes.to_vec()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.ws.flush().map_err(|e| io::Error::other(e.to_string()))
    }
}

impl<T: Read + Write> HubSocket for WsBytes<'_, T> {
    fn set_read_timeout(&self, timeout: Option<std::time::Duration>) -> io::Result<()> {
        self.sock.set_read_timeout(timeout)
    }

    fn peek(&self, _buffer: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "a tunnel's stream is not peeked"))
    }
}

#[cfg(test)]
#[path = "tunnel_tests.rs"]
mod tests;
