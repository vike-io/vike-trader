//! `stream` — the node wire's SOCKET: loopback TCP, or, between two daemons of one box on a platform that has
//! them, a unix domain socket (decision 0025's amendment of 2026-11-27, the owner's ruling). The handshake and the
//! frames are the same bytes on both; only the socket under them differs.
//!
//! [`HubStream`] is either, behind the calls the hubs make on a socket (read, write, a clone for the other
//! thread, the timeouts, the shutdown). [`HubSocket`] is the little a handshake and a readiness wait need, so
//! `crate::handshake` and `vike_market_stream::frame::wait_readable` serve a plain `TcpStream` (every hub's
//! connection today) and a [`HubStream`] alike.
//!
//! ⚠ **`peek` on a unix socket is emulated.** `UnixStream::peek` is unstable (`unix_socket_peek`), so a
//! [`HubStream`] over one reads the ONE byte a peek asks for and holds it: the next read hands it back first. The
//! byte lives in the handle that read it, so a stream's READER must be one handle: a clone ([`HubStream::try_clone`])
//! starts with nothing held, which is right for what every hub clones a socket for (a writer, a closer).
//!
//! A unix dial ([`connect_unix_bounded`]) is bounded by [`UNIX_CONNECT_TIMEOUT`], short on purpose: a client
//! that cannot reach the socket falls back to TCP, and a local socket answers at once or not at all.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

#[cfg(unix)]
use crate::limits::CLIENT_HANDSHAKE_DEADLINE;

/// How long a unix dial may take before the caller gives up on the socket (and dials TCP).
pub const UNIX_CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

/// The socket under a connection, as a log line names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Loopback TCP.
    Tcp,
    /// A unix domain socket.
    Unix,
}

impl Transport {
    /// `tcp` or `unix`.
    pub fn word(self) -> &'static str {
        match self {
            Transport::Tcp => "tcp",
            Transport::Unix => "unix",
        }
    }
}

/// What a handshake and a readiness wait need of a socket: its read timeout and a peek.
pub trait HubSocket: Read + Write {
    /// The socket's read timeout (`None` = block).
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    /// Read up to `buffer.len()` bytes WITHOUT consuming them; `Ok(0)` is the peer's end.
    fn peek(&self, buffer: &mut [u8]) -> io::Result<usize>;
}

impl HubSocket for TcpStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, timeout)
    }

    fn peek(&self, buffer: &mut [u8]) -> io::Result<usize> {
        TcpStream::peek(self, buffer)
    }
}

#[derive(Debug)]
enum Socket {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

/// A hub connection's socket: TCP or unix. See the module doc.
#[derive(Debug)]
pub struct HubStream {
    socket: Socket,
    /// The byte a unix `peek` read and holds for the next read: `HELD | byte`, or 0.
    held: AtomicU16,
}

const HELD: u16 = 0x100;

impl From<TcpStream> for HubStream {
    fn from(stream: TcpStream) -> Self {
        Self { socket: Socket::Tcp(stream), held: AtomicU16::new(0) }
    }
}

#[cfg(unix)]
impl From<UnixStream> for HubStream {
    fn from(stream: UnixStream) -> Self {
        Self { socket: Socket::Unix(stream), held: AtomicU16::new(0) }
    }
}

impl HubStream {
    /// Which socket this is.
    pub fn transport(&self) -> Transport {
        match &self.socket {
            Socket::Tcp(_) => Transport::Tcp,
            #[cfg(unix)]
            Socket::Unix(_) => Transport::Unix,
        }
    }

    /// The TCP socket, when this is one.
    pub fn as_tcp(&self) -> Option<&TcpStream> {
        match &self.socket {
            Socket::Tcp(s) => Some(s),
            #[cfg(unix)]
            Socket::Unix(_) => None,
        }
    }

    /// The TCP socket by value, or this stream back when it is a unix one.
    pub fn into_tcp(self) -> Result<TcpStream, Self> {
        match self.socket {
            Socket::Tcp(s) => Ok(s),
            #[cfg(unix)]
            Socket::Unix(_) => Err(self),
        }
    }

    /// The peer's address: a TCP socket's; `None` for a unix one (its peer has no address).
    pub fn peer_addr(&self) -> Option<SocketAddr> {
        self.as_tcp().and_then(|s| s.peer_addr().ok())
    }

    /// Another handle on the same socket, for another thread to WRITE or shut it down; it holds no peeked byte
    /// (the module doc).
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(match &self.socket {
            Socket::Tcp(s) => s.try_clone()?.into(),
            #[cfg(unix)]
            Socket::Unix(s) => s.try_clone()?.into(),
        })
    }

    /// Shut one or both halves down.
    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        match &self.socket {
            Socket::Tcp(s) => s.shutdown(how),
            #[cfg(unix)]
            Socket::Unix(s) => s.shutdown(how),
        }
    }

    /// The read timeout.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match &self.socket {
            Socket::Tcp(s) => s.set_read_timeout(timeout),
            #[cfg(unix)]
            Socket::Unix(s) => s.set_read_timeout(timeout),
        }
    }

    /// The write timeout.
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match &self.socket {
            Socket::Tcp(s) => s.set_write_timeout(timeout),
            #[cfg(unix)]
            Socket::Unix(s) => s.set_write_timeout(timeout),
        }
    }

    /// `crate::frame::configure_hub_stream` for a TCP socket (`TCP_NODELAY`); a unix socket has no Nagle.
    pub fn configure(&self) -> io::Result<()> {
        self.as_tcp().map_or(Ok(()), crate::frame::configure_hub_stream)
    }

    /// Read up to `buffer.len()` bytes without consuming them (a unix socket: at most ONE, held; the module doc).
    pub fn peek(&self, buffer: &mut [u8]) -> io::Result<usize> {
        match &self.socket {
            Socket::Tcp(s) => s.peek(buffer),
            #[cfg(unix)]
            Socket::Unix(s) => {
                let Some(first) = buffer.first_mut() else { return Ok(0) };
                let held = self.held.load(Ordering::Acquire);
                if held & HELD != 0 {
                    *first = held as u8;
                    return Ok(1);
                }
                let mut byte = [0u8; 1];
                let n = (&*s).read(&mut byte)?;
                if n == 1 {
                    self.held.store(HELD | u16::from(byte[0]), Ordering::Release);
                    *first = byte[0];
                }
                Ok(n)
            }
        }
    }

    /// The held byte, consumed.
    fn take_held(&self) -> Option<u8> {
        let held = self.held.swap(0, Ordering::AcqRel);
        (held & HELD != 0).then_some(held as u8)
    }
}

impl HubSocket for HubStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        HubStream::set_read_timeout(self, timeout)
    }

    fn peek(&self, buffer: &mut [u8]) -> io::Result<usize> {
        HubStream::peek(self, buffer)
    }
}

impl Read for &HubStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if let Some(byte) = self.take_held() {
            buffer[0] = byte;
            return Ok(1);
        }
        match &self.socket {
            Socket::Tcp(s) => (&*s).read(buffer),
            #[cfg(unix)]
            Socket::Unix(s) => (&*s).read(buffer),
        }
    }
}

impl Read for HubStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buffer)
    }
}

impl Write for &HubStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match &self.socket {
            Socket::Tcp(s) => (&*s).write(buffer),
            #[cfg(unix)]
            Socket::Unix(s) => (&*s).write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &self.socket {
            Socket::Tcp(s) => (&*s).flush(),
            #[cfg(unix)]
            Socket::Unix(s) => (&*s).flush(),
        }
    }
}

impl Write for HubStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        (&*self).write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self).flush()
    }
}

/// Dial the unix socket at `path` within [`UNIX_CONNECT_TIMEOUT`], with [`CLIENT_HANDSHAKE_DEADLINE`] armed as its
/// read and write timeout for the handshake that follows: [`crate::frame::connect_bounded`]'s twin. The connect runs on
/// a helper thread (`vike_utility::thread::bounded`): std's unix connect has no timeout, and a listener whose backlog
/// is full would hold it.
#[cfg(unix)]
pub fn connect_unix_bounded(path: &Path) -> io::Result<HubStream> {
    let owned = path.to_path_buf();
    let stream = vike_utility::thread::bounded("hub-dial-unix", UNIX_CONNECT_TIMEOUT, move || {
        UnixStream::connect(owned)
    })
    .map_err(|e| match e {
        vike_utility::thread::ThreadNoAnswer::NotStarted(e) => e,
        vike_utility::thread::ThreadNoAnswer::TimedOut => io::Error::new(
            io::ErrorKind::TimedOut,
            format!("the unix dial did not finish within {UNIX_CONNECT_TIMEOUT:?}"),
        ),
        vike_utility::thread::ThreadNoAnswer::Panicked => {
            // not-a-refusal: an internal fault, and its caller then dials TCP
            io::Error::other("the unix dial's helper thread panicked")
        }
    })??;
    stream.set_read_timeout(Some(CLIENT_HANDSHAKE_DEADLINE))?;
    stream.set_write_timeout(Some(CLIENT_HANDSHAKE_DEADLINE))?;
    Ok(stream.into())
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod stream_tests;
