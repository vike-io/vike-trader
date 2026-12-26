//! The socket seam: a unix socket's emulated `peek` gives its byte back to the next read and never loses it, a
//! clone holds nothing, and a TCP stream is passed through.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use super::{HubSocket, HubStream, Transport};

fn tcp_pair() -> (HubStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let client = TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
    let (server, _) = listener.accept().expect("accept");
    (server.into(), client)
}

#[test]
fn a_tcp_stream_peeks_and_reads_through() {
    let (server, mut client) = tcp_pair();
    assert_eq!(server.transport(), Transport::Tcp);
    assert!(server.peer_addr().is_some());
    client.write_all(b"abc").expect("write");
    let mut probe = [0u8; 1];
    assert_eq!(HubSocket::peek(&server, &mut probe).expect("peek"), 1);
    assert_eq!(probe, *b"a");
    let mut all = [0u8; 3];
    (&server).read_exact(&mut all).expect("read");
    assert_eq!(&all, b"abc");
}

#[cfg(unix)]
#[test]
fn a_unix_peek_holds_its_byte_for_the_next_read_and_a_clone_holds_nothing() {
    use std::os::unix::net::UnixStream;
    let (a, b) = UnixStream::pair().expect("pair");
    let server = HubStream::from(a);
    let mut client = b;
    assert_eq!(server.transport(), Transport::Unix);
    assert!(server.peer_addr().is_none(), "a unix peer has no address");
    // Nothing there: the peek times out and holds nothing.
    server.set_read_timeout(Some(Duration::from_millis(20))).expect("timeout");
    let mut probe = [0u8; 1];
    assert!(HubSocket::peek(&server, &mut probe).is_err(), "nothing to peek is a timeout");
    client.write_all(b"\x00\x00\x00\x02hi").expect("write");
    // Two peeks: the same byte, read once.
    assert_eq!(server.peek(&mut probe).expect("peek"), 1);
    assert_eq!(probe, [0]);
    assert_eq!(server.peek(&mut probe).expect("peek again"), 1);
    let writer = server.try_clone().expect("clone");
    // The frame reads whole, the held byte first.
    let body = crate::frame::read_frame_raw(&mut &server).expect("a frame");
    assert_eq!(body, b"hi");
    // The clone writes; it never had the byte.
    (&writer).write_all(b"ok").expect("write back");
    let mut back = [0u8; 2];
    client.read_exact(&mut back).expect("read back");
    assert_eq!(&back, b"ok");
    // The peer's end is a zero peek.
    drop(client);
    server.set_read_timeout(Some(Duration::from_secs(2))).expect("timeout");
    assert_eq!(server.peek(&mut probe).expect("eof"), 0);
}

#[cfg(unix)]
#[test]
fn a_unix_dial_to_no_socket_fails_fast() {
    let dir = tempfile::tempdir().expect("dir");
    let started = std::time::Instant::now();
    let err = super::connect_unix_bounded(&dir.path().join("absent.sock")).expect_err("no socket");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{err}");
    assert!(started.elapsed() < super::UNIX_CONNECT_TIMEOUT, "an absent socket answers at once");
}
