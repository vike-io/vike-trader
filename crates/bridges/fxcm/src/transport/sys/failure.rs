//! What a failed call returns: [`FxcmError`] and its kind, the code-and-words mappers, and the login-text redaction.

use std::ffi::{c_char, c_int};

use vike_bridge_core::rest::OrderCancelAck;
use vike_bridge_core::transport::ErrorKind;

use crate::execution::event_mapper::{REQUEST_FAILED, ora_code};
use crate::reconcile::redial::refuses_credentials;

use super::{LoginFailureClass, PendingLookup, PlacedOrder, rd};

/// What replaces the query string of a host-discovery URL the SDK quotes back at us.
///
/// ⚠ **This is a redaction, not tidiness.** The measured `ORA-499` text embeds the whole request —
/// `object='/Hosts.jsp?ID=…&PN=<connection>&SN=ForexConnect&MV=5&LN=<login>&AT=PLAIN'` — where
/// `LN=` is the FXCM LOGIN NAME and `AT=` the auth type. That string reaches a `tracing::error!`,
/// the JSON log file at `trace`, and (through [`crate::execution`]'s refusal loop) an `OrderRejected`
/// reason the core journals. The workspace rule is that secrets never reach `Debug`/`Display`/logs,
/// so the identifying half of the URL is dropped before any of that; the PATH and the `errorCode=`
/// — the two parts that make the message diagnosable — survive.
pub(super) const REDACTED_QUERY: &str = "?<query redacted: it carries the FXCM login name>";

/// Strip the query string out of any `object='…'` URL the SDK quoted, keeping everything else
/// byte-identical. See [`REDACTED_QUERY`].
///
/// Pure, and tolerant of a TRUNCATED buffer: a message cut off mid-URL has no closing quote, and
/// the redaction must still fire — the query is precisely the part a truncation leaves behind.
pub(super) fn redact_login_text(text: &str) -> String {
    const OPEN: &str = "object='";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(OPEN) {
        let (head, tail) = rest.split_at(i + OPEN.len());
        out.push_str(head);
        // The quoted value ends at the closing quote, or at the end of a truncated message.
        let end = tail.find('\'').unwrap_or(tail.len());
        let (value, after) = tail.split_at(end);
        match value.find('?') {
            Some(q) => {
                out.push_str(&value[..q]);
                out.push_str(REDACTED_QUERY);
            }
            None => out.push_str(value),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Errors from the FXCM native layer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FxcmError {
    /// The ForexConnect shim could not be opened, so there is no SDK to talk to.
    ///
    /// ⚠ This used to mean "built without the SDK" and now means "the shim is not on this box".
    /// Every caller's handling is unchanged — it is still the answer that leaves FXCM on paper —
    /// but the REMEDY moved from a rebuild to an install, which is why
    /// [`crate::sdk_unavailable_reason`] exists to say which rungs were tried.
    Unavailable,
    /// The login returned no session. Carries what the shim OBSERVED and, for
    /// [`LoginFailureClass::Reported`], the SDK's own words.
    ///
    /// ⚠ **This was a UNIT variant carrying nothing**, and its doc read "bad creds / host
    /// unreachable" — the exact conflation being fixed. The SDK distinguishes a dead account from a
    /// bad connection name from an unreachable host, and says so in under a second; this crate
    /// collapsed all three into one mute return, which cost two sessions hours apiece.
    LoginFailed { class: LoginFailureClass, message: String },
    /// **The venue REFUSED the login's credentials**: a [`LoginFailureClass::Reported`] failure whose SDK words are the
    /// one measured credential refusal, read ONCE where the shim's failure is built ([`FxcmError::login_failure`],
    /// `crate::reconcile::redial::refuses_credentials`). Every reader asks this variant, never the words again, so no
    /// rewording of ours can turn a refused password into a retry towards FXCM's lockout. Shown exactly as the
    /// `Reported` failure it was (`message` is the SDK's own words).
    CredentialsRefused { message: String },
    /// A native call returned a non-zero code; carries the SDK error text.
    Native { code: i32, message: String },
    /// A PLACEMENT was sent and its outcome is UNKNOWN (`code` is one of the shim's post-send codes,
    /// [`crate::execution::event_mapper::outcome_is_unknown`]). The same as [`Self::Native`] for every reader of
    /// `code`/`message`, plus the terms the shim sent when it handed back the RequestID (`None` for a
    /// shim that predates that: nothing can then be looked up later).
    SentUnknown { code: i32, message: String, lookup: Option<Box<PendingLookup>> },
}

impl FxcmError {
    /// **A login that returned no session, as the failure it is**: the class the shim observed and its words, with the
    /// one measured credential refusal (the SDK gives it no code: decision 0301's one edge read, in this bridge) made
    /// [`FxcmError::CredentialsRefused`] here, once.
    pub(crate) fn login_failure(class: LoginFailureClass, message: String) -> FxcmError {
        if class == LoginFailureClass::Reported && refuses_credentials(&message) {
            FxcmError::CredentialsRefused { message }
        } else {
            FxcmError::LoginFailed { class, message }
        }
    }

    /// The venue refused the login's credentials ([`FxcmError::CredentialsRefused`]): no retry cures it, and each one is
    /// another failed login FXCM may count towards a lockout.
    pub(crate) fn credentials_refused(&self) -> bool {
        matches!(self, FxcmError::CredentialsRefused { .. })
    }

    /// The request was SENT and its outcome is UNKNOWN ([`crate::execution::event_mapper::outcome_is_unknown`]):
    /// the caller must not turn this into a refusal.
    pub(crate) fn outcome_unknown(&self) -> bool {
        matches!(self, FxcmError::SentUnknown { .. })
            || matches!(self, FxcmError::Native { code, .. } if crate::execution::event_mapper::outcome_is_unknown(*code))
    }

    /// What this failed WRITE was, as its order event's catalog id (decision 0303), read off the verdict the error's
    /// builder already made ([`Self::outcome_unknown`]; a builder that finds the write left open builds
    /// [`FxcmError::SentUnknown`]), never off its words again: OUTCOME UNKNOWN, else a request the venue failed
    /// ([`crate::execution::event_mapper::REQUEST_FAILED`]) its refusal, else (the shim's refusal before the send, no SDK,
    /// no session) NOT SENT. [`crate::execution::event_mapper::placement_refusal`] is the same answer from a raw code.
    pub(crate) fn refusal(&self) -> vike_model::RefusalOrderId {
        use vike_model::RefusalOrderId::{NotSent, OutcomeUnknown, VenueRefused};
        match self {
            _ if self.outcome_unknown() => OutcomeUnknown,
            FxcmError::Native { code, .. }
                if *code == crate::execution::event_mapper::REQUEST_FAILED =>
            {
                VenueRefused
            }
            _ => NotSent,
        }
    }

    /// **This failure as the order refusal it is** (decision 0319): its `Display`, byte for byte, with an id whose
    /// declared outcome is [`Self::refusal`]'s, so the error alone says what the call did.
    pub(crate) fn refused(&self) -> crate::refusals::RefusalFxcmOrder {
        use crate::refusals::RefusalFxcmOrder as R;
        use vike_model::RefusalOrderId::{OutcomeUnknown, VenueRefused};
        match self {
            FxcmError::Unavailable => R::ShimNotLoaded,
            FxcmError::LoginFailed { class: LoginFailureClass::Reported, message }
            | FxcmError::CredentialsRefused { message } => {
                R::LoginRefused { message: message.clone() }
            }
            FxcmError::LoginFailed { class, message } => {
                R::LoginFailed { class: class.label(), message: message.clone() }
            }
            FxcmError::Native { code, message } | FxcmError::SentUnknown { code, message, .. } => {
                let (code, message) = (*code, message.clone());
                match self.refusal() {
                    OutcomeUnknown => R::NativeOutcomeUnknown { code, message },
                    VenueRefused => R::Native { code, message },
                    _ => R::NativeNotSent { code, message },
                }
            }
        }
    }

    /// The lost placement's terms, when the shim handed back its RequestID.
    pub(crate) fn into_lookup(self) -> Option<PendingLookup> {
        match self {
            FxcmError::SentUnknown { lookup, .. } => lookup.map(|l| *l),
            _ => None,
        }
    }

    /// **A failed LOGIN or table read in the one classification of a venue failure** (`ErrorKind`), for a start that
    /// must tell a failure a later try can pass from one that waits for the operator (`crate::adapter`'s
    /// `mount_value`). Read from what the shim OBSERVED ([`LoginFailureClass`], its return code) and the SDK's own
    /// words, never guessed:
    ///
    /// * the one measured credential refusal ([`FxcmError::CredentialsRefused`], read once where the login's failure is
    ///   built) is `Auth`, so a declined key parks; it is also exactly the failure the session retries give up on;
    /// * a host discovery that failed (`ORA-499: Unable to obtain station descriptor. HTTP request failed …
    ///   errorCode=N`) with `N` BELOW 100 is `Network`: no HTTP status, so the SDK's HTTP client failed before
    ///   `Hosts.jsp` answered at all (measured: `errorCode=56` through the FX weekend close). One WITH an HTTP status
    ///   is the host's answer and is not read as transient (measured: `503` is a connection name that names no
    ///   station, a setting only the operator changes);
    /// * no session-status callback inside the shim's wait ([`LoginFailureClass::NoResponse`]: the network, a
    ///   firewall or a wedged SDK) is `Timeout`;
    /// * a native call's `-8`, no answer inside the shim's wait (`fcshim.cpp`'s `refreshTable`: a refresh-table request,
    ///   the Offers read among them, that FXCM did not answer, as when the network drops mid-read) is `Timeout`; the
    ///   shim's `-8` is never a verdict (`crate::instrument::subscription::answer_from_shim` reads it as transient too);
    /// * everything else is `Unknown`, which parks, because its words do not tell a transient failure from a
    ///   refusal: `User or connection doesn't exist.` (an expired demo AND a valid account whose last session was
    ///   still closing), a session that came up and went down, the SDK not initialising, a trading session to
    ///   select, an old shim that discarded the words, a request the venue failed (`-6`) and every other failure.
    pub(crate) fn kind(&self) -> ErrorKind {
        match self {
            FxcmError::CredentialsRefused { .. } => ErrorKind::Auth,
            FxcmError::Native { code: -8, .. } => ErrorKind::Timeout,
            FxcmError::LoginFailed { class: LoginFailureClass::Reported, message }
                if host_discovery_code(message).is_some_and(|code| code < 100) =>
            {
                ErrorKind::Network
            }
            FxcmError::LoginFailed { class: LoginFailureClass::NoResponse, .. } => {
                ErrorKind::Timeout
            }
            _ => ErrorKind::Unknown,
        }
    }
}

/// The `N` of a failed host discovery in the SDK's words (`… HTTP request failed object='/Hosts.jsp?…'
/// errorCode=N`), or `None` for any other text ([`FxcmError::kind`]).
fn host_discovery_code(message: &str) -> Option<u32> {
    let (_, after) = message.split_once("HTTP request failed")?;
    let (_, code) = after.split_once("errorCode=")?;
    let end = code.find(|c: char| !c.is_ascii_digit()).unwrap_or(code.len());
    code[..end].parse().ok()
}

/// The error a failed write returns when nothing can look it up later (a close, a modify): [`FxcmError::SentUnknown`]
/// with no lookup when its outcome is left open ([`crate::execution::event_mapper::write_left_open`]), else
/// [`FxcmError::Native`].
pub(super) fn write_failure(rc: i32, message: String) -> FxcmError {
    if crate::execution::event_mapper::write_left_open(rc, &message) {
        FxcmError::SentUnknown { code: rc, message, lookup: None }
    } else {
        FxcmError::Native { code: rc, message }
    }
}

/// The error a failed cancel (`forex_connect_delete_order`) returns: [`write_failure`]'s, plus the `-8` of a shim older than
/// `FC_SENT_NO_ANSWER` on that export, which returned `-8` for its post-send timeout alone: the cancel was SENT, so it is
/// [`FxcmError::SentUnknown`] as the newer shim's `-11` is, never a refusal. Pure.
pub(super) fn cancel_failure(rc: i32, message: String) -> FxcmError {
    if rc == -8 {
        FxcmError::SentUnknown { code: rc, message, lookup: None }
    } else {
        write_failure(rc, message)
    }
}

/// What a cancel (`forex_connect_delete_order`) came to, from its return code and the shim's words: `0` is
/// [`OrderCancelAck::Canceled`]; FXCM's failure saying the order does not exist
/// (`crate::transport::error_codes::cancel_says_gone`, by its `ORA-` code) is [`OrderCancelAck::AlreadyGone`], no refusal:
/// it filled or was cancelled, and its own event says which; anything else is [`cancel_failure`]'s error. Pure.
pub(super) fn cancel_answer(rc: i32, message: String) -> Result<OrderCancelAck, FxcmError> {
    match rc {
        0 => Ok(OrderCancelAck::Canceled),
        REQUEST_FAILED
            if ora_code(&message).is_some_and(crate::transport::error_codes::cancel_says_gone) =>
        {
            Ok(OrderCancelAck::AlreadyGone)
        }
        _ => Err(cancel_failure(rc, message)),
    }
}

/// The reason a failed table read (`forex_connect_orders` / `forex_connect_trades` / `forex_connect_account`) carries: the text the
/// shim wrote into the caller's buffer on its negative return — the SDK's own words for a refused or
/// timed-out refresh-table request (`fcshim.cpp`'s `refreshTable`) — passed through
/// [`redact_login_text`] like every other SDK string, else `generic`.
///
/// The fallback is load-bearing, not tidiness: a shim built before the table reads became refresh
/// requests (the `/var/lib/vike/lib` one the CI box has installed) writes NOTHING on a
/// negative return — its only negatives were "no handle" / "no account" / "no factory" — and a
/// buffer the shim never touched reads as empty. Pure.
pub(super) fn failure_text(shim_text: &str, generic: &str) -> String {
    let text = shim_text.trim();
    if text.is_empty() { generic.to_string() } else { redact_login_text(text) }
}

/// What a close by trade id came to, from its return code and the four buffers it filled: the CLOSING order's ids, or the
/// error. A reply that never came, or a failure that says the close may stand, is [`FxcmError::SentUnknown`] with NO
/// lookup (a close fills at once and leaves the Orders table, so nothing can find it later): the close may have happened.
pub(super) fn closing_reply(
    rc: c_int,
    oid: &[c_char],
    ofid: &[c_char],
    aid: &[c_char],
    err: &[c_char],
    generic: &str,
) -> Result<PlacedOrder, FxcmError> {
    if rc != 0 {
        return Err(write_failure(rc, failure_text(&rd(err), generic)));
    }
    Ok(PlacedOrder { order_id: rd(oid).into(), offer_id: rd(ofid), account_id: rd(aid), rate: 0.0 })
}
