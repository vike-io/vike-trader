//! **`<program> --cloud-tunnel register DOOR`**: this PC's device key registered at the door through the browser (RFC
//! 8628's device flow, `vike_hub_protocol::device`'s module doc).
//!
//! A cloud connect (`vike_client::attach::cloud`) hands it the key's PUBLIC half, the device name and its proof of
//! holding the private half (`vike_hub_protocol::access::registration_proof`, signed by the connecting process, which
//! holds the key: this mode never does). It starts the registration, says the code and the page, opens the page in the browser when it can, then
//! asks the door every interval until the person confirmed it, the code expired, or the door refused.
//!
//! Exit 0 once registered; 1 when the door refused (its words said); 3 when the door was not reached.

use std::io::Write;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use vike_hub_protocol::device::{
    DEVICE_START_PATH, DEVICE_TOKEN_PATH, Refused, Registered, StartAnswer, StartRequest,
    TokenRequest, error,
};

/// The whole of one request to the door, its answer read.
const REQUEST_WAIT: Duration = Duration::from_secs(30);

/// Why a registration ended without one.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// The door answered no: its `error` word and sentence.
    Refused(String),
    /// The door was not reached, or answered what no door answers.
    Unreached(String),
}

impl Ended {
    /// The exit code a refusal ends the program with.
    pub fn exit(&self) -> ExitCode {
        match self {
            Ended::Refused(_) => ExitCode::from(1),
            Ended::Unreached(_) => ExitCode::from(3),
        }
    }
}

/// One POST of `body` to `door` + `path`: the status and the body as JSON.
fn post(agent: &ureq::Agent, url: &str, body: &Value) -> Result<(u16, Value), Ended> {
    let unreached = |e: &dyn std::fmt::Display| Ended::Unreached(format!("{url}: {e}"));
    let text = body.to_string();
    let mut answer = agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(text.as_bytes())
        .map_err(|e| unreached(&e))?;
    let status = answer.status().as_u16();
    let text =
        vike_transport::http::read_body_text(answer.body_mut()).map_err(|e| unreached(&e))?;
    let json = serde_json::from_str(&text)
        .map_err(|_| Ended::Unreached(format!("{url} answered {status} with no JSON body")))?;
    Ok((status, json))
}

/// A refused answer's `error` word and sentence.
fn refused(status: u16, body: &Value) -> Ended {
    match serde_json::from_value::<Refused>(body.clone()) {
        Ok(refused) => Ended::Refused(format!("{} ({})", refused.error_description, refused.error)),
        Err(_) => Ended::Unreached(format!("the door answered {status}: {body}")),
    }
}

/// **Register at `door`** with `start`, saying each step on `out`: the registration once the person confirmed it.
///
/// # Errors
/// [`Ended`]: the door's refusal, or no door reached.
pub fn run(door: &str, start: &StartRequest, out: &mut impl Write) -> Result<Registered, Ended> {
    let agent =
        vike_transport::http::agent_no_redirect(vike_transport::http::base_config(REQUEST_WAIT));
    let started = format!("{door}{DEVICE_START_PATH}");
    let body = serde_json::to_value(start).map_err(|e| Ended::Unreached(e.to_string()))?;
    let (status, answer) = post(&agent, &started, &body)?;
    if status != 200 {
        return Err(refused(status, &answer));
    }
    let answer: StartAnswer = serde_json::from_value(answer)
        .map_err(|e| Ended::Unreached(format!("{started} answered no registration: {e}")))?;
    let _ = writeln!(
        out,
        "To register this computer ({}), open this page, sign in and confirm the code {}:\n  {}\nThe code expires in {} \
         minutes; this waits for it.",
        start.device,
        answer.user_code,
        answer.verification_uri_complete,
        answer.expires_in / 60
    );
    open_in_browser(&answer.verification_uri_complete);
    let asked = format!("{door}{DEVICE_TOKEN_PATH}");
    let token = serde_json::to_value(TokenRequest { device_code: answer.device_code })
        .map_err(|e| Ended::Unreached(e.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(answer.expires_in);
    let interval = Duration::from_secs(answer.interval.max(1));
    loop {
        std::thread::sleep(interval);
        let (status, body) = post(&agent, &asked, &token)?;
        if status == 200 {
            return serde_json::from_value(body)
                .map_err(|e| Ended::Unreached(format!("{asked} answered no registration: {e}")));
        }
        let pending =
            body.get("error").and_then(Value::as_str) == Some(error::AUTHORIZATION_PENDING);
        if !pending || Instant::now() >= deadline {
            return Err(refused(status, &body));
        }
    }
}

/// Open `url` in the person's browser, when it is a web page: best effort, the page is printed anyway. ⚠ Only an
/// `https://` (or a loopback `http://`) address with no blank or quote is opened, and never through a shell: the
/// address comes from the door.
fn open_in_browser(url: &str) {
    let web = url.starts_with("https://")
        || url.starts_with("http://127.0.0.1")
        || url.starts_with("http://localhost");
    if !web || url.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '`') {
        return;
    }
    let opener = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}
