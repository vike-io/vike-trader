use std::io::{self, Read, Write};

use super::{
    GREETING, REPLY_ADDRESS_NOT_SUPPORTED, REPLY_COMMAND_NOT_SUPPORTED, REPLY_NOT_ALLOWED,
    REPLY_SUCCEEDED, accept_connect, connect_request, method_check, reply, reply_check, reply_word,
};

// Ports here are only encoded, never dialled, and stay off the hubs' 7878-7880
// (`crates/vike-ops/tests/hygiene/hub_port_dial_gate.rs`).

/// The CONNECT names the hub as a DOMAIN (type 3, length-prefixed), its port big-endian: the far end resolves
/// `localhost`, which is the word an ssh server's `permitopen` matches.
#[test]
fn a_connect_request_names_the_hub_as_a_domain_with_its_port() {
    let mut want = vec![0x05, 0x01, 0x00, 0x03, 9];
    want.extend_from_slice(b"localhost");
    want.extend_from_slice(&[0x45, 0xd7]); // 17879
    assert_eq!(connect_request("localhost:17879").expect("a host:port"), want);
}

/// An IPv6 literal goes out without its brackets; an IPv4 literal goes out as its text, a name like any other.
#[test]
fn a_connect_request_sends_a_literal_as_its_text() {
    let six = connect_request("[::1]:17880").expect("a bracketed literal");
    assert_eq!(&six[3..], &[0x03, 3, b':', b':', b'1', 0x45, 0xd8]);
    let four = connect_request("127.0.0.1:17878").expect("an IPv4 literal");
    assert_eq!(&four[3..5], &[0x03, 9]);
    assert_eq!(&four[5..14], b"127.0.0.1");
}

/// A hub address a SOCKS5 CONNECT cannot carry is refused by name before anything is dialled.
#[test]
fn a_connect_request_refuses_an_address_it_cannot_send() {
    let long = format!("{}:7879", "h".repeat(256));
    for bad in
        ["localhost", "localhost:", "localhost:port", "localhost:70000", ":7879", long.as_str()]
    {
        let err = connect_request(bad).expect_err(bad);
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad}");
        assert!(err.to_string().contains("host:port"), "{bad}: {err}");
    }
    assert!(
        connect_request(&format!("{}:1", "h".repeat(255))).is_ok(),
        "255 bytes is a SOCKS5 name"
    );
}

/// Only SOCKS5 with no authentication is accepted; anything else is `InvalidData` saying what came.
#[test]
fn the_method_choice_must_be_socks5_without_authentication() {
    method_check([0x05, 0x00]).expect("no authentication");
    for (choice, says) in
        [([0x05, 0x02], "method 0x02"), ([0x05, 0xff], "method 0xff"), ([0x04, 0x00], "0x04")]
    {
        let err = method_check(choice).expect_err("refused");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains(says), "{err}");
    }
    let err = method_check(*b"HT").expect_err("an HTTP answer");
    assert!(err.to_string().contains("not a SOCKS5 proxy (version byte 0x48)"), "{err}");
}

/// A success tells how much bound address follows; a refusal is `ConnectionRefused` with its code and meaning.
#[test]
fn a_reply_is_read_by_its_code_and_address_type() {
    assert_eq!(reply_check([0x05, 0x00, 0x00, 0x01]).expect("IPv4"), Some(6));
    assert_eq!(reply_check([0x05, 0x00, 0x00, 0x04]).expect("IPv6"), Some(18));
    assert_eq!(reply_check([0x05, 0x00, 0x00, 0x03]).expect("a domain"), None);

    let refused = reply_check([0x05, 0x05, 0x00, 0x01]).expect_err("refused");
    assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
    assert!(refused.to_string().contains("reply code 0x05 (connection refused)"), "{refused}");
    let ruleset = reply_check([0x05, 0x02, 0x00, 0x01]).expect_err("not allowed");
    assert!(ruleset.to_string().contains("0x02 (connection not allowed by ruleset)"), "{ruleset}");

    for garbage in [[0x05, 0x00, 0x00, 0x09], [0x48, 0x54, 0x54, 0x50]] {
        assert_eq!(reply_check(garbage).expect_err("garbage").kind(), io::ErrorKind::InvalidData);
    }
}

/// Every code RFC 1928 assigns has its words; the rest are unassigned.
#[test]
fn every_assigned_reply_code_has_its_words() {
    for code in 0x00..=0x08 {
        assert_ne!(reply_word(code), "unassigned", "0x{code:02x}");
    }
    assert_eq!(reply_word(0x09), "unassigned");
}

/// A client's bytes for the server half to read, and what it wrote back.
struct Peer {
    sent: io::Cursor<Vec<u8>>,
    answered: Vec<u8>,
}

impl Read for Peer {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.sent.read(buf)
    }
}

impl Write for Peer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.answered.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The server half run over `sent`: its verdict and what it wrote back.
fn served(sent: &[u8]) -> (io::Result<u16>, Vec<u8>) {
    let mut peer = Peer { sent: io::Cursor::new(sent.to_vec()), answered: Vec::new() };
    (accept_connect(&mut peer), peer.answered)
}

/// The server half takes what the client half sends, a domain name, and an IP of either family: no authentication
/// chosen, the CONNECT's port answered, the reply left to its caller.
#[test]
fn the_server_half_takes_a_connect_and_answers_its_port() {
    let mut sent = GREETING.to_vec();
    sent.extend(connect_request("localhost:17878").expect("a host:port"));
    let (port, answered) = served(&sent);
    assert_eq!(port.expect("a CONNECT"), 17878);
    assert_eq!(answered, [0x05, 0x00], "no authentication chosen, no reply yet");

    let four = [0x05, 1, 0x00, 0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1, 0x45, 0xd8];
    assert_eq!(served(&four).0.expect("an IPv4 target"), 17880);
    let mut six = vec![0x05, 2, 0x02, 0x00, 0x05, 0x01, 0x00, 0x04];
    six.extend([0u8; 15].iter().chain(&[1]));
    six.extend(17879u16.to_be_bytes());
    assert_eq!(served(&six).0.expect("an IPv6 target, two methods offered"), 17879);
}

/// What is not SOCKS5 is closed with nothing said but a refused method; what SOCKS5 asks that this server does not
/// carry is answered with its reply code; a request cut short is the end of the stream.
#[test]
fn the_server_half_refuses_what_it_does_not_carry() {
    let (garbage, answered) = served(b"GET / HTTP/1.1\r\n\r\n");
    assert_eq!(garbage.expect_err("HTTP").kind(), io::ErrorKind::InvalidData);
    assert!(answered.is_empty(), "nothing said to a stranger: {answered:?}");

    let (login, answered) = served(&[0x05, 1, 0x02]);
    let login = login.expect_err("a login only");
    assert_eq!(login.kind(), io::ErrorKind::InvalidData);
    assert!(login.to_string().contains("no method without authentication"), "{login}");
    assert_eq!(answered, [0x05, 0xff]);

    let mut bind = GREETING.to_vec();
    bind.extend([0x05, 0x02, 0x00, 0x01, 127, 0, 0, 1, 0x45, 0xd6]);
    let (bind, answered) = served(&bind);
    assert_eq!(bind.expect_err("BIND").kind(), io::ErrorKind::Unsupported);
    assert_eq!(answered[2..], reply(REPLY_COMMAND_NOT_SUPPORTED));

    let mut kind = GREETING.to_vec();
    kind.extend([0x05, 0x01, 0x00, 0x09]);
    let (kind, answered) = served(&kind);
    assert_eq!(kind.expect_err("address type 9").kind(), io::ErrorKind::Unsupported);
    assert_eq!(answered[2..], reply(REPLY_ADDRESS_NOT_SUPPORTED));

    let mut short = GREETING.to_vec();
    short.extend([0x05, 0x01, 0x00, 0x03, 9, b'l']);
    assert_eq!(served(&short).0.expect_err("cut short").kind(), io::ErrorKind::UnexpectedEof);
}

/// A server's reply is what the client half reads: a success with six bytes of bound address after its head, a
/// refusal by its code and words.
#[test]
fn a_server_reply_is_what_the_client_half_reads() {
    let ok = reply(REPLY_SUCCEEDED);
    let head = [ok[0], ok[1], ok[2], ok[3]];
    assert_eq!(reply_check(head).expect("a success"), Some(ok.len() - 4));
    let no = reply(REPLY_NOT_ALLOWED);
    let refused = reply_check([no[0], no[1], no[2], no[3]]).expect_err("refused");
    assert!(refused.to_string().contains("0x02 (connection not allowed by ruleset)"), "{refused}");
}
