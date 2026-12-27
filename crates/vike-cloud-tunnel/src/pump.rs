//! **The one byte pump of a tunnel**: a WebSocket on one side, a socket on the other, bytes carried both ways until
//! either side ends. The cloud tunnel runs it between a local program and the door, the door between the cloud tunnel
//! and a hub.
//!
//! Blocking, two threads: the socket's reader on a thread of its own hands its chunks to the WebSocket's owner through
//! a bounded channel (a slow WebSocket slows the socket, never fills memory), and the owner reads the WebSocket with
//! a short timeout ([`POLL`]), writing what waits between two reads: a chunk waits at most one [`POLL`].
//!
//! **The heartbeat** ([`Heartbeat`]): every [`KEEP_ALIVE`] the pump sends a ping, so a proxy in front (Cloudflare cuts
//! a WebSocket silent for 100 s) never cuts a hub connection that is merely waiting on a long run; a peer that answers
//! nothing (no pong, no message) within [`PONG_WAIT`] of a ping is gone, and the tunnel is closed. The door's `/v1/ws`
//! beats the same way.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Message, WebSocket};
use vike_transport::websocket::is_timeout;

/// How long one read of the WebSocket waits before the bytes waiting the other way are written: the delay a chunk may
/// take on its way, never more. The caller arms it on the socket under the WebSocket.
pub const POLL: Duration = Duration::from_millis(25);
/// How often a WebSocket sends a ping: well under a proxy's idle cut (Cloudflare's 100 s).
pub const KEEP_ALIVE: Duration = Duration::from_secs(30);
/// How long a peer has to answer a ping (its pong, or any message) before its WebSocket is closed as gone.
pub const PONG_WAIT: Duration = Duration::from_secs(20);

/// What a [`Heartbeat`] asks of its WebSocket now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    /// Nothing.
    Quiet,
    /// Send a ping.
    Ping,
    /// The peer answered no ping within its wait: close the connection.
    Gone,
}

/// **A WebSocket's heartbeat**: a ping every `every`, and the peer gone when nothing came back within `wait` of one.
/// PURE: the owner asks [`Heartbeat::due`] between two reads and tells [`Heartbeat::heard`] every message it reads (a
/// pong among them: tungstenite answers a peer's ping by itself, so either end's pong is its reads going on).
#[derive(Debug, Clone)]
pub struct Heartbeat {
    every: Duration,
    wait: Duration,
    next: Instant,
    asked: Option<Instant>,
}

impl Heartbeat {
    /// A heartbeat starting `now`: its first ping `every` later.
    pub fn new(every: Duration, wait: Duration, now: Instant) -> Heartbeat {
        Heartbeat { every, wait, next: now + every, asked: None }
    }

    /// The peer said something: the ping waiting on it is answered.
    pub fn heard(&mut self) {
        self.asked = None;
    }

    /// What the WebSocket does `now`: a ping when one is due (then counted as sent), or [`Beat::Gone`] when the last
    /// one waited past its bound unanswered.
    pub fn due(&mut self, now: Instant) -> Beat {
        if self.asked.is_some_and(|asked| now.duration_since(asked) >= self.wait) {
            return Beat::Gone;
        }
        if now < self.next {
            return Beat::Quiet;
        }
        self.next = now + self.every;
        self.asked.get_or_insert(now);
        Beat::Ping
    }
}
/// The most bytes one read of the socket takes, and so the largest message the pump sends.
const CHUNK: usize = 64 * 1024;
/// How many chunks wait for the WebSocket before the socket's reader waits too.
const WAITING: usize = 16;

/// **Carry bytes between `ws` and `peer` until either ends**, `leftover` (bytes already read off the WebSocket) going
/// to `peer` first. Every WebSocket message is a binary chunk of the stream; a text message ends the tunnel. The
/// caller armed the socket under `ws` to read with [`POLL`]. On return both sides are closed.
pub fn pump<S: Read + Write>(ws: &mut WebSocket<S>, peer: TcpStream, leftover: &[u8]) {
    let Ok(mut writer) = peer.try_clone() else {
        close(ws, CloseCode::Error);
        return;
    };
    if !leftover.is_empty() && writer.write_all(leftover).is_err() {
        close(ws, CloseCode::Away);
        return;
    }
    let (chunks, waiting) = mpsc::sync_channel::<Vec<u8>>(WAITING);
    let reading = std::thread::Builder::new().name("tunnel-read".into()).spawn(move || {
        let mut peer = peer;
        loop {
            let mut chunk = vec![0u8; CHUNK];
            match peer.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    chunk.truncate(n);
                    if chunks.send(chunk).is_err() {
                        return;
                    }
                }
            }
        }
    });
    if reading.is_err() {
        close(ws, CloseCode::Error);
        let _ = writer.shutdown(Shutdown::Both);
        return;
    }
    let mut beat = Heartbeat::new(KEEP_ALIVE, PONG_WAIT, Instant::now());
    loop {
        loop {
            match waiting.try_recv() {
                Ok(chunk) => {
                    if ws.send(Message::binary(chunk)).is_err() {
                        let _ = writer.shutdown(Shutdown::Both);
                        return;
                    }
                }
                Err(TryRecvError::Empty) => break,
                // The socket ended: the tunnel ends with it.
                Err(TryRecvError::Disconnected) => {
                    close(ws, CloseCode::Normal);
                    let _ = writer.shutdown(Shutdown::Both);
                    return;
                }
            }
        }
        let alive = match beat.due(Instant::now()) {
            Beat::Quiet => true,
            Beat::Ping => ws.send(Message::Ping(Vec::new().into())).is_ok(),
            Beat::Gone => {
                close(ws, CloseCode::Away);
                false
            }
        };
        if !alive {
            let _ = writer.shutdown(Shutdown::Both);
            return;
        }
        let read = ws.read();
        if read.is_ok() {
            beat.heard();
        }
        let ended = match read {
            Ok(Message::Binary(bytes)) => writer.write_all(&bytes).is_err(),
            Ok(Message::Text(_)) => {
                close(ws, CloseCode::Unsupported);
                true
            }
            // tungstenite answers the close at the next write: flushed here.
            Ok(Message::Close(_)) => {
                let _ = ws.flush();
                true
            }
            Ok(_) => false,
            Err(e) if is_timeout(&e) => false,
            Err(_) => true,
        };
        if ended {
            // The socket's reader ends with the socket, and its channel with it.
            let _ = writer.shutdown(Shutdown::Both);
            return;
        }
    }
}

/// Close `ws` with `code`: what is queued is flushed, the close handshake not waited out.
fn close<S: Read + Write>(ws: &mut WebSocket<S>, code: CloseCode) {
    let _ = ws.close(Some(CloseFrame { code, reason: "".into() }));
    let _ = ws.flush();
}

#[cfg(test)]
#[path = "pump_tests.rs"]
mod tests;
