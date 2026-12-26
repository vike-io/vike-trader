//! The support file send against a loopback HTTP server: the multipart shape with the bytes intact, the cap
//! refused before any connection, a `4xx`/`5xx` typed, and the url in no log line, outcome or `Debug`.

use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

/// The webhook's path secret: the one string no log line, outcome or `Debug` may carry.
const TOKEN: &str = "s3cret-support-webhook-token";

fn hook(url: &str) -> SupportWebhook {
    let env = HashMap::from([(SUPPORT_WEBHOOK_KEY.to_string(), format!("  {url}\n"))]);
    support_webhook_from_env(&env).expect("a stored url builds the webhook")
}

/// A loopback server answering every request with `status`, handing back each request's head and body.
fn serve(status: u16) -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
    serve_reply(status, "", "")
}

/// [`serve`], answering with `headers` (each line ending `\r\n`) and `reply` as the body.
fn serve_reply(
    status: u16,
    headers: &'static str,
    reply: &'static str,
) -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let len = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut body = vec![0; len];
            let _ = reader.read_exact(&mut body);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
            if tx.send((head, body)).is_err() {
                return;
            }
        }
    });
    (format!("http://127.0.0.1:{port}/api/webhooks/1/{TOKEN}"), rx)
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case(name).then_some(v.trim())
    })
}

fn received(rx: &mpsc::Receiver<(String, Vec<u8>)>) -> (String, Vec<u8>) {
    rx.recv_timeout(Duration::from_secs(30)).expect("the server saw the post")
}

#[test]
fn the_file_goes_as_one_multipart_attachment_with_the_message_and_its_bytes_intact() {
    let (url, rx) = serve(200);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("support-20261125T120000Z.zip");
    // Every byte value, CRLFs, and the FIRST boundary the series would pick, so the body must move past it.
    let mut bytes: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();
    bytes.extend_from_slice(b"\r\n--vike-attachment-0000000000000000\r\n");
    bytes.extend((0..=255u8).rev().cycle().take(1_000));
    std::fs::write(&path, &bytes).unwrap();
    let message = "support bundle from box \"alpha\" — the user's note: ünïcode @everyone";

    assert_eq!(hook(&url).send_file(message, &path), FileSendOutcome::Sent);

    let (head, body) = received(&rx);
    assert!(
        head.starts_with(&format!("POST /api/webhooks/1/{TOKEN}?wait=true HTTP/1.1\r\n")),
        "{head}"
    );
    let content_type = header(&head, "content-type").expect("a content type");
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap_or_else(|| panic!("not multipart: {content_type}"));
    assert_ne!(boundary, "vike-attachment-0000000000000000", "a boundary the file holds");

    let prefix = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
         Content-Type: application/json\r\n\r\n"
    );
    assert!(body.starts_with(prefix.as_bytes()), "the payload part opens the body");
    let rest = &body[prefix.len()..];
    let end = rest.iter().position(|b| *b == b'\r').expect("the payload part ends");
    let payload: serde_json::Value =
        serde_json::from_slice(&rest[..end]).expect("payload_json is JSON");
    assert_eq!(payload["content"], message);
    assert_eq!(payload["attachments"][0]["filename"], "support-20261125T120000Z.zip");
    assert_eq!(
        payload["allowed_mentions"]["parse"],
        serde_json::json!([]),
        "the note pings nobody"
    );

    let mut expected = prefix.into_bytes();
    expected.extend_from_slice(&rest[..end]);
    expected.extend_from_slice(
        format!(
            "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; \
             filename=\"support-20261125T120000Z.zip\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    expected.extend_from_slice(&bytes);
    expected.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    assert!(body == expected, "the body is the two parts and the file's bytes untouched");
}

#[test]
fn a_file_at_the_cap_is_sent_whole() {
    let (url, rx) = serve(200);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("support.zip");
    std::fs::File::create(&path).unwrap().set_len(ATTACHMENT_CAP_BYTES).unwrap();
    assert_eq!(hook(&url).send_file("at the cap", &path), FileSendOutcome::Sent);
    let (_, body) = received(&rx);
    assert!(body.len() as u64 > ATTACHMENT_CAP_BYTES, "the whole file went");
}

#[test]
fn an_over_cap_file_is_refused_before_any_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!(
        "http://127.0.0.1:{}/api/webhooks/1/{TOKEN}",
        listener.local_addr().unwrap().port()
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("support.zip");
    std::fs::File::create(&path).unwrap().set_len(ATTACHMENT_CAP_BYTES + 1).unwrap();

    let outcome = hook(&url).send_file("too big", &path);

    assert_eq!(
        outcome,
        FileSendOutcome::Refused(FileRefusal::TooLarge { bytes: ATTACHMENT_CAP_BYTES + 1 })
    );
    assert!(outcome.to_string().contains("over the 19 MiB"), "{outcome}");
    let pending = listener.accept().map(|_| ()).map_err(|e| e.kind());
    assert_eq!(pending, Err(std::io::ErrorKind::WouldBlock), "nothing dialled the server");
}

#[test]
fn a_missing_file_and_a_plain_http_address_off_loopback_are_refused() {
    let (url, _rx) = serve(200);
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        hook(&url).send_file("m", &dir.path().join("absent.zip")),
        FileSendOutcome::Refused(FileRefusal::Unreadable(std::io::ErrorKind::NotFound))
    );
    let path = dir.path().join("support.zip");
    std::fs::write(&path, b"zip").unwrap();
    let clear = format!("http://discord.example/api/webhooks/1/{TOKEN}");
    assert_eq!(hook(&clear).send_file("m", &path), FileSendOutcome::Refused(FileRefusal::NotHttps));
}

#[test]
fn another_status_comes_back_typed_with_its_number() {
    let dir = tempfile::tempdir().unwrap();
    let path = small_file(&dir);
    for status in [400, 500, 503] {
        let (url, _rx) = serve(status);
        let outcome = hook(&url).send_file("m", &path);
        assert_eq!(
            outcome,
            FileSendOutcome::Failed(SendFailure::Other(WebhookFailure::Status(status)))
        );
        assert_eq!(outcome.to_string(), format!("not sent: http {status}"));
    }
}

fn small_file(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let path = dir.path().join("support.zip");
    std::fs::write(&path, b"zip").unwrap();
    path
}

/// A `413` is this server's own limit (it follows the boost level), said with what to do about it.
#[test]
fn a_413_says_the_server_takes_less_and_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _rx) =
        serve_reply(413, "", r#"{"message": "Request entity too large", "code": 40005}"#);
    let outcome = hook(&url).send_file("m", &small_file(&dir));
    assert_eq!(outcome, FileSendOutcome::Failed(SendFailure::TooLargeForServer));
    assert_eq!(
        outcome.to_string(),
        "not sent: the file is larger than this Discord server accepts: save it and leave out the \
         journal or choose a shorter window"
    );
}

/// A `429` names Discord's own wait, rounded up: the body's `retry_after` first, else the `Retry-After` header.
#[test]
fn a_429_says_how_long_to_wait() {
    let dir = tempfile::tempdir().unwrap();
    let path = small_file(&dir);
    let cases: [(&'static str, &'static str, Option<u64>); 4] = [
        (
            "retry-after: 9\r\n",
            r#"{"message": "You are being rate limited.", "retry_after": 2.5}"#,
            Some(3),
        ),
        ("retry-after: 7\r\n", "", Some(7)),
        ("", r#"{"retry_after": 0.2, "global": false}"#, Some(1)),
        ("", "", None),
    ];
    for (headers, reply, secs) in cases {
        let (url, _rx) = serve_reply(429, headers, reply);
        let outcome = hook(&url).send_file("m", &path);
        assert_eq!(
            outcome,
            FileSendOutcome::Failed(SendFailure::RateLimited { retry_after_secs: secs })
        );
        let wait = secs.map_or("a minute".to_string(), |s| format!("{s} s"));
        assert_eq!(
            outcome.to_string(),
            format!("not sent: Discord is limiting sends: try again in {wait}")
        );
    }
}

/// `401`, `403` and `404` all mean the webhook is gone (deleted, or its token changed): ask for a new one.
#[test]
fn a_401_403_or_404_says_the_webhook_is_no_longer_valid() {
    let dir = tempfile::tempdir().unwrap();
    let path = small_file(&dir);
    for status in [401, 403, 404] {
        let (url, _rx) =
            serve_reply(status, "", r#"{"message": "Unknown Webhook", "code": 10015}"#);
        let outcome = hook(&url).send_file("m", &path);
        assert_eq!(outcome, FileSendOutcome::Failed(SendFailure::WebhookGone { status }));
        assert_eq!(
            outcome.to_string(),
            "not sent: this webhook is no longer valid: ask support for a new one"
        );
    }
}

#[test]
fn the_reader_builds_nothing_from_an_absent_or_blank_key() {
    assert!(support_webhook_from_env(&HashMap::new()).is_none());
    let blank = HashMap::from([(SUPPORT_WEBHOOK_KEY.to_string(), "  ".to_string())]);
    assert!(support_webhook_from_env(&blank).is_none());
    assert!(!WEBHOOK_KEYS.contains(&SUPPORT_WEBHOOK_KEY), "no alerting scope materialises it");
}

/// Every outcome, each through the log capture: no event, outcome or `Debug` carries the url's secret.
#[test]
fn the_url_is_in_no_log_line_no_outcome_and_no_debug() {
    let dir = tempfile::tempdir().unwrap();
    let small = dir.path().join("support.zip");
    std::fs::write(&small, b"zip").unwrap();
    let big = dir.path().join("big.zip");
    std::fs::File::create(&big).unwrap().set_len(ATTACHMENT_CAP_BYTES + 1).unwrap();
    // Port 1, never a port bound and released: a sibling test's `serve` can be handed that one and read this post.
    let closed = format!("http://127.0.0.1:1/api/webhooks/1/{TOKEN}");
    let (ok, _a) = serve(200);
    let (gone, _b) = serve(404);
    let (busy, _c) = serve_reply(429, "retry-after: 3\r\n", r#"{"retry_after": 2.5}"#);
    let (too_big, _d) = serve_reply(413, "", "");
    let cases = [
        (ok.clone(), small.clone()),
        (gone, small.clone()),
        (busy, small.clone()),
        (too_big, small.clone()),
        (closed, small.clone()),
        (ok, big),
        (format!("http://discord.example/api/webhooks/1/{TOKEN}"), small),
    ];
    for (url, path) in cases {
        let webhook = hook(&url);
        assert!(!format!("{webhook:?}").contains(TOKEN), "Debug carries the url");
        let (outcome, events) = vike_log::capture::captured(|| webhook.send_file("m", &path));
        assert!(!events.is_empty(), "{outcome}: the send logged nothing, so this proves nothing");
        for event in &events {
            // secret-absent: no log line repeats the webhook's token
            assert!(!event.message.contains(TOKEN), "{outcome}: {}", event.message);
            for (name, value) in &event.fields {
                assert!(!value.contains(TOKEN), "{outcome}: field {name} = {value}");
            }
        }
        assert!(!outcome.to_string().contains(TOKEN) && !format!("{outcome:?}").contains(TOKEN));
    }
}
