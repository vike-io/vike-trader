//! [`SupportWebhook`]: ONE file posted as a Discord execute-webhook attachment, the support bundle's send
//! (decision 0306 item 9: only on the user's click, after they saw the file list, and only to THAT client's private
//! channel, whose webhook the owner gave them).
//!
//! The contract:
//! - **The url is the secret** (its path holds the webhook's token): `Debug` redacts it, no log line, outcome or
//!   refusal carries it, and the post follows no redirect (`vike_transport::http::blocking_agent_with_connect_timeout`,
//!   decision 0299), so a `3xx` comes back as `http 30x` instead of re-posting the file to another host.
//! - **Refused before any connection**: a file over [`ATTACHMENT_CAP_BYTES`], a file that cannot be read, and a url
//!   that is not `https` off a loopback host (the bundle shows the strategy; it never travels in clear).
//! - **One shape, the one a real webhook took on 2026-11-25**: `multipart/form-data` with a `payload_json` part (the
//!   message, the attachment's name, no mention parsed) and a `files[0]` part holding the bytes untouched, posted
//!   with `wait=true` so Discord answers only once the message (and its attachment) exists.
//! - The answer is a [`FileSendOutcome`], never a panic and never the transport's own words.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use super::WebhookFailure;
use super::webhook::DISCORD_CONTENT_CHARS;

/// **The most bytes one attachment may hold: 19 MiB**, under Discord's free 20 MB upload (decision 0306 item 4; a
/// 19.00 MiB file passed a real webhook post on 2026-11-25). A server's own limit follows its boost level and can sit
/// lower; Discord then answers `413`, which reads as [`SendFailure::TooLargeForServer`].
pub const ATTACHMENT_CAP_BYTES: u64 = 19 * 1024 * 1024;

/// The dial's own bound: a host that drops the SYN is told apart quickly from a slow upload.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The whole post's bound. shortcut: a total, not an idle bound — a 19 MiB upload slower than ~32 KiB/s fails;
/// move to a per-write bound if a client's line is ever that slow.
const SEND_TIMEOUT: Duration = Duration::from_secs(600);

/// **The client's support webhook**, a Discord execute-webhook url. Built only from the caller's credential map
/// (`support_webhook_from_env`); its [`Debug`] is manual and redacting, as `WebhookKind`'s is.
#[derive(Clone)]
pub struct SupportWebhook {
    pub(super) url: String,
}

impl std::fmt::Debug for SupportWebhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupportWebhook").field("url", &"<redacted>").finish()
    }
}

/// **What one file send came to.** Its `Display` is the words a caller shows the user; none carries the url.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSendOutcome {
    /// Discord answered `2xx`: the message and its attachment exist.
    Sent,
    /// Nothing was dialled, for this reason.
    Refused(FileRefusal),
    /// The post went out and did not land, for this reason.
    Failed(SendFailure),
}

/// **Why a post that went out did not land**, in words the user can act on; none carries the url.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendFailure {
    /// `413`: the file is over what THIS Discord server takes (its limit follows its boost level).
    TooLargeForServer,
    /// `429`: Discord is limiting sends; its own wait in whole seconds (rounded up), when it named one.
    RateLimited { retry_after_secs: Option<u64> },
    /// `401`, `403` or `404`: the webhook was deleted, or its token no longer matches.
    WebhookGone { status: u16 },
    /// Any other status, or no answer at all.
    Other(WebhookFailure),
}

impl std::fmt::Display for SendFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendFailure::TooLargeForServer => f.write_str(
                "the file is larger than this Discord server accepts: save it and leave out the \
                 journal or choose a shorter window",
            ),
            SendFailure::RateLimited { retry_after_secs: Some(secs) } => {
                write!(f, "Discord is limiting sends: try again in {secs} s")
            }
            SendFailure::RateLimited { retry_after_secs: None } => {
                f.write_str("Discord is limiting sends: try again in a minute")
            }
            SendFailure::WebhookGone { .. } => {
                f.write_str("this webhook is no longer valid: ask support for a new one")
            }
            SendFailure::Other(why) => write!(f, "{why}"),
        }
    }
}

/// **Why a file was not sent at all** — each one decided before any connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRefusal {
    /// The file holds `bytes`, over [`ATTACHMENT_CAP_BYTES`].
    TooLarge { bytes: u64 },
    /// The file could not be opened or read.
    Unreadable(std::io::ErrorKind),
    /// The url is neither `https` nor on a loopback host: the file would travel in clear.
    NotHttps,
}

impl std::fmt::Display for FileRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const MIB: f64 = 1024.0 * 1024.0;
        match self {
            FileRefusal::TooLarge { bytes } => write!(
                f,
                "the file is {:.1} MiB, over the {} MiB a Discord upload takes: collect it again without the \
                 journal or over a shorter window",
                *bytes as f64 / MIB,
                ATTACHMENT_CAP_BYTES / (1024 * 1024),
            ),
            FileRefusal::Unreadable(kind) => write!(f, "the file could not be read ({kind})"),
            FileRefusal::NotHttps => {
                f.write_str("the support webhook is not an https address, so nothing was sent")
            }
        }
    }
}

impl std::fmt::Display for FileSendOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileSendOutcome::Sent => f.write_str("sent"),
            FileSendOutcome::Refused(why) => write!(f, "not sent: {why}"),
            FileSendOutcome::Failed(why) => write!(f, "not sent: {why}"),
        }
    }
}

impl SupportWebhook {
    /// **Post the file at `path` with `message` as one Discord message**, and say what happened. Blocking, up to
    /// ten minutes on a slow line: a GUI calls it off its paint thread. One `info` line records the outcome, never
    /// the url.
    pub fn send_file(&self, message: &str, path: &Path) -> FileSendOutcome {
        let outcome = self.try_send(message, path);
        tracing::info!(outcome = %outcome, "support file send");
        outcome
    }

    fn try_send(&self, message: &str, path: &Path) -> FileSendOutcome {
        let https = self.url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"));
        if !https && !vike_utility::url::is_loopback_url(&self.url) {
            return FileSendOutcome::Refused(FileRefusal::NotHttps);
        }
        let bytes = match read_capped(path) {
            Ok(bytes) => bytes,
            Err(why) => return FileSendOutcome::Refused(why),
        };
        let (boundary, body) = multipart_body(message, &file_name(path), &bytes);
        let joiner = if self.url.contains('?') { '&' } else { '?' };
        let agent = vike_transport::http::blocking_agent_with_connect_timeout(
            CONNECT_TIMEOUT,
            SEND_TIMEOUT,
        );
        let sent = agent
            .post(format!("{}{joiner}wait=true", self.url))
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..]);
        outcome_of(sent)
    }
}

/// **What Discord's answer says**, read off its status and, for a `429`, its wait (the body's `retry_after`, else the
/// `Retry-After` header). Only numbers leave here: no text of the answer, and never the transport error's words,
/// which can echo the url.
fn outcome_of(sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> FileSendOutcome {
    let Ok(mut response) = sent else {
        return FileSendOutcome::Failed(SendFailure::Other(WebhookFailure::Transport));
    };
    let status = response.status().as_u16();
    let header_wait = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<f64>().ok())
        .and_then(whole_seconds);
    let body = response.body_mut().read_to_string().unwrap_or_default(); // also drains the connection
    let failure = match status {
        200..=299 => return FileSendOutcome::Sent,
        413 => SendFailure::TooLargeForServer,
        429 => {
            let named = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("retry_after")?.as_f64())
                .and_then(whole_seconds);
            SendFailure::RateLimited { retry_after_secs: named.or(header_wait) }
        }
        401 | 403 | 404 => SendFailure::WebhookGone { status },
        _ => SendFailure::Other(WebhookFailure::Status(status)),
    };
    FileSendOutcome::Failed(failure)
}

/// A wait rounded UP to whole seconds, at least one; `None` for anything but a finite, non-negative number.
fn whole_seconds(secs: f64) -> Option<u64> {
    (secs.is_finite() && secs >= 0.0).then(|| (secs.ceil() as u64).max(1))
}

/// The file's bytes, refused over the cap by its size BEFORE it is read, and again if it grew while it was read.
fn read_capped(path: &Path) -> Result<Vec<u8>, FileRefusal> {
    let unreadable = |e: std::io::Error| FileRefusal::Unreadable(e.kind());
    let file = std::fs::File::open(path).map_err(unreadable)?;
    let bytes = file.metadata().map_err(unreadable)?.len();
    if bytes > ATTACHMENT_CAP_BYTES {
        return Err(FileRefusal::TooLarge { bytes });
    }
    let mut out = Vec::new();
    file.take(ATTACHMENT_CAP_BYTES + 1).read_to_end(&mut out).map_err(unreadable)?;
    let read = out.len() as u64;
    if read > ATTACHMENT_CAP_BYTES {
        return Err(FileRefusal::TooLarge { bytes: read });
    }
    Ok(out)
}

/// The attachment's name: the file's own, kept to `[A-Za-z0-9._-]` so it can sit in a quoted header value.
fn file_name(path: &Path) -> String {
    let name: String = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    if name.is_empty() { "support.zip".to_string() } else { name }
}

/// `(boundary, body)` of the two-part form: the boundary is the first of a numbered series that occurs in neither
/// part, so no byte of the file can end it early.
fn multipart_body(message: &str, name: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    let payload = serde_json::json!({
        "content": message.chars().take(DISCORD_CONTENT_CHARS).collect::<String>(),
        "attachments": [{ "id": 0, "filename": name }],
        "allowed_mentions": { "parse": [] },
    })
    .to_string();
    let occurs = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    let mut n = 0u64;
    let boundary = loop {
        let candidate = format!("vike-attachment-{n:016x}");
        if !occurs(bytes, candidate.as_bytes()) && !occurs(payload.as_bytes(), candidate.as_bytes())
        {
            break candidate;
        }
        n += 1;
    };
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
         Content-Type: application/json\r\n\r\n{payload}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; filename=\"{name}\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (boundary, body)
}
