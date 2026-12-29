//! `socks5` — the RFC 1928 a hub client speaks to its tunnel's ONE local port (decision 0342): no authentication, one
//! CONNECT, the hub named by its DOMAIN NAME. The client half's one caller is `crate::frame::connect_bounded`; after
//! the reply the stream carries the hub protocol byte for byte, as a direct dial's does. The server half
//! ([`accept_connect`], [`reply`]) is the cloud tunnel's (`vike-cloud-tunnel`), so both ends' bytes are spelled here.
//!
//! ⚠ **The hub goes out as a NAME, never an address.** The far end resolves it: an ssh server matches a
//! `permitopen="localhost:7879"` (the guest's line, decision 0288) against the word `localhost`, so a `127.0.0.1`
//! would be refused; a cloud tunnel maps the port and resolves nothing.
//!
//! ⚠ **Every failure is an `io::Error` naming the proxy and the hub, never a hang**: the caller's stream carries the
//! handshake deadline in both directions (`crate::limits::CLIENT_HANDSHAKE_DEADLINE`) and the exchange is a few reads
//! of known length. A refused CONNECT is `ConnectionRefused` with its reply code; an answer that is not SOCKS5 is
//! `InvalidData`; a hub address it cannot send is `InvalidInput`, before anything is dialled.
//!
//! Hand-written: no SOCKS crate, one transport stack (`deny.toml`). The pure halves ([`connect_request`],
//! [`method_check`], [`reply_check`]) and the server half are unit-tested in `src/socks5_tests.rs`, the client's
//! exchange against a stub proxy in `tests/connect_bounded.rs`.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};

/// The version byte every SOCKS5 message opens with.
pub const VERSION: u8 = 0x05;
/// The one method offered: no authentication (the port is bound to loopback, as the three `-L` copies were).
pub const METHOD_NO_AUTH: u8 = 0x00;
/// The one command sent: CONNECT.
pub const COMMAND_CONNECT: u8 = 0x01;
/// An address in a request or reply: four bytes of IPv4.
pub const ADDRESS_IPV4: u8 = 0x01;
/// An address in a request or reply: a length byte, then a domain name of that many bytes.
pub const ADDRESS_DOMAIN: u8 = 0x03;
/// An address in a request or reply: sixteen bytes of IPv6.
pub const ADDRESS_IPV6: u8 = 0x04;
/// The reply code of a CONNECT that succeeded.
pub const REPLY_SUCCEEDED: u8 = 0x00;
/// The reply code of a CONNECT the server's rules do not carry (the cloud tunnel: a port that is no hub of the door's).
pub const REPLY_NOT_ALLOWED: u8 = 0x02;
/// The reply code of a CONNECT whose far end was not reached (the cloud tunnel: the door's tunnel did not open).
pub const REPLY_HOST_UNREACHABLE: u8 = 0x04;
/// The reply code of a command other than CONNECT.
pub const REPLY_COMMAND_NOT_SUPPORTED: u8 = 0x07;
/// The reply code of an address type SOCKS5 has not.
pub const REPLY_ADDRESS_NOT_SUPPORTED: u8 = 0x08;
/// The method choice refusing every method a client offered; the server closes after it.
pub const METHOD_NONE_ACCEPTABLE: u8 = 0xff;

/// The greeting: version 5, one method, no authentication.
pub const GREETING: [u8; 3] = [VERSION, 1, METHOD_NO_AUTH];

/// The CONNECT request for `target` (`host:port`; an IPv6 literal may be bracketed), the host sent as a domain name.
/// Refused (`InvalidInput`) when it names no port, no host, or a host past the 255 bytes a SOCKS5 name holds.
pub fn connect_request(target: &str) -> io::Result<Vec<u8>> {
    let refused = |why: &str| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("hub address `{target}` {why}: a dial through a SOCKS5 proxy needs host:port"),
        )
    };
    let (host, port) = target.rsplit_once(':').ok_or_else(|| refused("has no port"))?;
    let port: u16 = port.parse().map_err(|_| refused("has no port number"))?;
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    let len = u8::try_from(host.len())
        .ok()
        .filter(|len| *len > 0)
        .ok_or_else(|| refused("names no host, or one longer than 255 bytes"))?;
    let mut request = vec![VERSION, COMMAND_CONNECT, 0, ADDRESS_DOMAIN, len];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&port.to_be_bytes());
    Ok(request)
}

/// Judge the proxy's answer to [`GREETING`]: SOCKS5 and no authentication, else `InvalidData` saying what came.
pub fn method_check(choice: [u8; 2]) -> io::Result<()> {
    match choice {
        [VERSION, METHOD_NO_AUTH] => Ok(()),
        [VERSION, method] => Err(not_socks5(format!(
            "it chose method 0x{method:02x}, and only 0x00 (no authentication) was offered"
        ))),
        [version, _] => {
            Err(not_socks5(format!("it is not a SOCKS5 proxy (version byte 0x{version:02x})")))
        }
    }
}

/// Judge a CONNECT reply's first four bytes. `Ok` is how many bytes of bound address and port follow before the
/// hub's first byte, `None` for a domain name (its length is the next byte). A refusal is `ConnectionRefused`
/// naming the reply code and its RFC 1928 meaning.
pub fn reply_check(head: [u8; 4]) -> io::Result<Option<usize>> {
    match head {
        [VERSION, REPLY_SUCCEEDED, _, ADDRESS_IPV4] => Ok(Some(4 + 2)),
        [VERSION, REPLY_SUCCEEDED, _, ADDRESS_IPV6] => Ok(Some(16 + 2)),
        [VERSION, REPLY_SUCCEEDED, _, ADDRESS_DOMAIN] => Ok(None),
        [VERSION, REPLY_SUCCEEDED, _, kind] => Err(not_socks5(format!(
            "its reply names address type 0x{kind:02x}, which SOCKS5 has not"
        ))),
        [VERSION, code, ..] => Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("it refused the CONNECT with reply code 0x{code:02x} ({})", reply_word(code)),
        )),
        [version, ..] => {
            Err(not_socks5(format!("it is not a SOCKS5 proxy (version byte 0x{version:02x})")))
        }
    }
}

/// RFC 1928's meaning of a reply code.
pub fn reply_word(code: u8) -> &'static str {
    match code {
        0x00 => "succeeded",
        0x01 => "general SOCKS server failure",
        0x02 => "connection not allowed by ruleset",
        0x03 => "network unreachable",
        0x04 => "host unreachable",
        0x05 => "connection refused",
        0x06 => "TTL expired",
        0x07 => "command not supported",
        0x08 => "address type not supported",
        _ => "unassigned",
    }
}

/// Run the exchange on `stream`, just connected to `proxy` and armed with the handshake deadline: the greeting,
/// `request` (the CONNECT [`connect_request`] built for `target`) and the whole reply, so the stream is left at the
/// hub's first byte. Every failure names the proxy, the hub and the step.
pub fn connect(
    stream: &mut TcpStream,
    proxy: SocketAddr,
    target: &str,
    request: &[u8],
) -> io::Result<()> {
    let failed = |step: &str, e: io::Error| {
        io::Error::new(
            e.kind(),
            format!("SOCKS5 proxy {proxy} (dialling hub {target}): {step}: {e}"),
        )
    };
    stream.write_all(&GREETING).map_err(|e| failed("sending the greeting", e))?;
    let mut choice = [0u8; 2];
    stream.read_exact(&mut choice).map_err(|e| failed("reading its method choice", e))?;
    method_check(choice).map_err(|e| failed("its method choice", e))?;
    stream.write_all(request).map_err(|e| failed("sending the CONNECT", e))?;
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).map_err(|e| failed("reading its reply", e))?;
    let rest = match reply_check(head).map_err(|e| failed("its reply", e))? {
        Some(rest) => rest,
        None => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).map_err(|e| failed("reading its reply", e))?;
            usize::from(len[0]) + 2
        }
    };
    // At most 255 + 2 bytes: the bound address the proxy names, which a client of a hub has no use for.
    stream.read_exact(&mut vec![0u8; rest]).map_err(|e| failed("reading its reply", e))?;
    Ok(())
}

/// **A server's reply** with `code` ([`REPLY_SUCCEEDED`] or a refusal), its bound address all zeros (`0.0.0.0:0`): a
/// client of a hub has no use for it, and [`connect`] reads it past.
pub fn reply(code: u8) -> [u8; 10] {
    [VERSION, code, 0, ADDRESS_IPV4, 0, 0, 0, 0, 0, 0]
}

/// **The server half up to the reply**: the greeting read and no authentication chosen, then one request read, and
/// the TARGET PORT of the CONNECT it names returned; its host (a domain name or an IP) is read past, since the cloud
/// tunnel maps by port alone. The reply is the caller's ([`reply`]): it answers success only once the far end is open,
/// as OpenSSH does. The caller arms `stream`'s read timeout; every read is of known length.
///
/// # Errors
/// What came is not SOCKS5 (`InvalidData`; nothing is written back but a [`METHOD_NONE_ACCEPTABLE`] to a greeting that
/// offers no method without authentication), or it asks what this server does not carry (`Unsupported`, already
/// answered with its reply code: a command other than CONNECT, an address type SOCKS5 has not); or a read or write
/// failed. The caller closes the stream on any of them.
pub fn accept_connect<S: Read + Write>(stream: &mut S) -> io::Result<u16> {
    let mut greeting = [0u8; 2];
    stream.read_exact(&mut greeting)?;
    let [VERSION, count] = greeting else {
        let version = greeting[0];
        return Err(not_socks5(format!(
            "its greeting is not SOCKS5 (version byte 0x{version:02x})"
        )));
    };
    let mut methods = vec![0u8; usize::from(count)];
    stream.read_exact(&mut methods)?;
    if !methods.contains(&METHOD_NO_AUTH) {
        stream.write_all(&[VERSION, METHOD_NONE_ACCEPTABLE])?;
        return Err(not_socks5("its greeting offers no method without authentication".into()));
    }
    stream.write_all(&[VERSION, METHOD_NO_AUTH])?;
    let mut head = [0u8; 4];
    stream.read_exact(&mut head)?;
    let [VERSION, command, _, kind] = head else {
        let version = head[0];
        return Err(not_socks5(format!(
            "its request is not SOCKS5 (version byte 0x{version:02x})"
        )));
    };
    let host_len = match kind {
        ADDRESS_IPV4 => 4,
        ADDRESS_IPV6 => 16,
        ADDRESS_DOMAIN => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len)?;
            usize::from(len[0])
        }
        _ => {
            stream.write_all(&reply(REPLY_ADDRESS_NOT_SUPPORTED))?;
            return Err(unsupported(format!("its request names address type 0x{kind:02x}")));
        }
    };
    let mut target = vec![0u8; host_len + 2];
    stream.read_exact(&mut target)?;
    if command != COMMAND_CONNECT {
        stream.write_all(&reply(REPLY_COMMAND_NOT_SUPPORTED))?;
        return Err(unsupported(format!("its command 0x{command:02x} is not CONNECT")));
    }
    Ok(u16::from_be_bytes([target[host_len], target[host_len + 1]]))
}

/// A request this server answered with a refusal code.
fn unsupported(text: String) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, text)
}

/// Bytes that are not the SOCKS5 spoken here.
fn not_socks5(text: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

#[path = "socks5_tests.rs"]
#[cfg(test)]
mod socks5_tests;
