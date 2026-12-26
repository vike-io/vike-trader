//! The pump over loopback: bytes both ways, the leftover first, and either side's end ends the other.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

use super::*;

/// A pump between a WebSocket server end and a socket, both on loopback: the WebSocket's client end, the socket's
/// other end, and the pump's thread.
fn pumped(leftover: &'static [u8]) -> (WebSocket<TcpStream>, TcpStream, JoinHandle<()>) {
    let ws_listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let peer_listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let (ws_addr, peer_addr) =
        (ws_listener.local_addr().unwrap(), peer_listener.local_addr().unwrap());
    let pumping = std::thread::spawn(move || {
        let (sock, _) = ws_listener.accept().expect("the WebSocket's socket");
        let mut ws = tungstenite::accept(sock).expect("upgraded");
        ws.get_ref().set_read_timeout(Some(POLL)).expect("a read timeout");
        let (peer, _) = peer_listener.accept().expect("the peer");
        pump(&mut ws, peer, leftover);
    });
    let (client, _) =
        tungstenite::client(format!("ws://{ws_addr}/"), TcpStream::connect(ws_addr).unwrap())
            .expect("the client's upgrade");
    client.get_ref().set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let other = TcpStream::connect(peer_addr).expect("the peer's other end");
    other.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    (client, other, pumping)
}

/// The next binary message's bytes.
fn next_binary(ws: &mut WebSocket<TcpStream>) -> Vec<u8> {
    loop {
        match ws.read().expect("a message") {
            Message::Binary(bytes) => return bytes.to_vec(),
            Message::Close(_) => panic!("closed"),
            _ => {}
        }
    }
}

fn read_exactly(sock: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; n];
    sock.read_exact(&mut bytes).expect("the bytes");
    bytes
}

/// Bytes cross both ways, the leftover first; the WebSocket's close ends the socket.
#[test]
fn bytes_cross_both_ways_and_the_websockets_close_ends_the_socket() {
    let (mut ws, mut other, pumping) = pumped(b"first ");
    ws.send(Message::binary(b"hello".to_vec())).expect("sent");
    assert_eq!(read_exactly(&mut other, 11), b"first hello");
    other.write_all(b"world").expect("written");
    assert_eq!(next_binary(&mut ws), b"world");
    ws.close(None).expect("closed");
    let _ = ws.flush();
    pumping.join().expect("the pump returned");
    let mut rest = Vec::new();
    assert_eq!(
        other.read_to_end(&mut rest).expect("an end"),
        0,
        "the socket ended with the tunnel"
    );
}

/// The socket's end ends the WebSocket.
#[test]
fn the_sockets_end_closes_the_websocket() {
    let (mut ws, other, pumping) = pumped(b"");
    drop(other);
    loop {
        match ws.read() {
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
    pumping.join().expect("the pump returned");
}

/// **The heartbeat's bounds are pinned**: a ping every 30 s (under Cloudflare's 100 s idle cut), a peer that answers
/// nothing within 20 s of one gone; an answer of any kind clears the ping it answers.
#[test]
fn the_heartbeat_pings_every_interval_and_finds_a_silent_peer_gone() {
    assert_eq!((KEEP_ALIVE, PONG_WAIT), (Duration::from_secs(30), Duration::from_secs(20)));
    let (t0, s) = (Instant::now(), Duration::from_secs);
    let mut beat = Heartbeat::new(KEEP_ALIVE, PONG_WAIT, t0);
    assert_eq!(beat.due(t0 + s(29)), Beat::Quiet);
    assert_eq!(beat.due(t0 + s(30)), Beat::Ping);
    assert_eq!(beat.due(t0 + s(49)), Beat::Quiet, "within its wait");
    beat.heard();
    assert_eq!(beat.due(t0 + s(55)), Beat::Quiet, "answered");
    assert_eq!(beat.due(t0 + s(60)), Beat::Ping);
    assert_eq!(beat.due(t0 + s(79)), Beat::Quiet);
    assert_eq!(beat.due(t0 + s(80)), Beat::Gone, "no answer within 20 s");
}
