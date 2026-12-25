//! The wire: one GET, the process-wide request budget, and the retry policy around them.

use std::cell::RefCell;
use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

use vike_bridge_core::ratelimit::RateGate;
use vike_bridge_core::retry::{RetryAttempt, RetryFailure, RetryGaveUp, retry_scheduled};
use vike_transport::http::blocking_agent;

use crate::reconcile::VENUE;
use crate::refusals::{RefusalFxcmArchiveFile, RefusalFxcmHistory};

use super::{
    MAX_BODY_BYTES, MAX_REQUESTS_PER_SECOND, RETRY_AFTER_CAP, RETRY_DELAYS, fetch_failure,
};

// ------------------------------------------------------------------------------------------------
// the wire: one request, its retry policy, and everything they touch outside the process
// ------------------------------------------------------------------------------------------------

/// Everything a fetch does to the outside world, so the walk and the retry policy above it run with
/// neither a network nor a clock.
pub(super) trait Wire {
    /// Take one slot of the process-wide request budget; blocks while it is spent.
    fn pace(&mut self);
    /// One GET of `url`. No retry.
    fn get(&mut self, url: &str) -> RetryAttempt;
    /// Wait `wait`.
    fn sleep(&mut self, wait: Duration);
}

/// The real wire: the process-wide gate, a connection pool of its own and the thread clock.
pub(super) struct LiveWire {
    agent: ureq::Agent,
    gate: &'static RateGate,
}

impl LiveWire {
    pub(super) fn new() -> Self {
        static GATE: OnceLock<RateGate> = OnceLock::new();
        let gate =
            GATE.get_or_init(|| RateGate::new(MAX_REQUESTS_PER_SECOND, Duration::from_secs(1)));
        Self { agent: blocking_agent(), gate }
    }
}

impl Wire for LiveWire {
    fn pace(&mut self) {
        self.gate.proceed_logged(VENUE.word(), "candle archive");
    }

    fn get(&mut self, url: &str) -> RetryAttempt {
        match self.agent.get(url).call() {
            Ok(mut response) => {
                let status = response.status().as_u16();
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .map(Duration::from_secs);
                let mut body = Vec::new();
                if (200..300).contains(&status)
                    && let Err(e) = response
                        .body_mut()
                        .as_reader()
                        .take(MAX_BODY_BYTES + 1)
                        .read_to_end(&mut body)
                {
                    return RetryAttempt::Failed(format!("read: {e}"));
                }
                RetryAttempt::Response { status, body, retry_after }
            }
            Err(e) => RetryAttempt::Failed(format!("network: {e}")),
        }
    }

    fn sleep(&mut self, wait: Duration) {
        std::thread::sleep(wait);
    }
}

/// One URL with the retry policy: pace, attempt, and on a transient failure wait out the next of
/// [`RETRY_DELAYS`] — lengthened, never shortened, to a `Retry-After` up to [`RETRY_AFTER_CAP`] —
/// and try again. `Ok(None)` is a 404 (never retried: the archive has holes, and a retry will not
/// fill one); every other non-2xx status fails at once.
pub(super) fn get_with_retries(
    wire: &mut impl Wire,
    url: &str,
) -> Result<Option<Vec<u8>>, RefusalFxcmHistory> {
    // One `&mut` wire, two seams (the attempt paces and gets, the policy sleeps between them).
    let wire = RefCell::new(wire);
    let got = retry_scheduled(
        &RETRY_DELAYS,
        RETRY_AFTER_CAP,
        || {
            let mut wire = wire.borrow_mut();
            wire.pace();
            wire.get(url)
        },
        |wait| wire.borrow_mut().sleep(wait),
    );
    match got {
        Ok(Some(body)) if body.len() as u64 > MAX_BODY_BYTES => {
            Err(fetch_failure(url, RefusalFxcmArchiveFile::TooLarge { max: MAX_BODY_BYTES }))
        }
        Ok(body) => Ok(body),
        Err(RetryGaveUp::Refused(status)) => {
            Err(fetch_failure(url, RefusalFxcmArchiveFile::Status { status }))
        }
        Err(RetryGaveUp::Exhausted(last)) => {
            let last = match last {
                RetryFailure::Status(status) => {
                    RefusalFxcmArchiveFile::Status { status }.to_string()
                }
                RetryFailure::Transport(why) => why,
            };
            let retries = RETRY_DELAYS.len();
            Err(fetch_failure(url, RefusalFxcmArchiveFile::GaveUp { last, retries }))
        }
    }
}
