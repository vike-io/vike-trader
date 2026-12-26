//! **The order refusals every bridge shares** (decision 0319; the errors plan's PR E): [`RefusalBridgeCoreOrder`],
//! each literal the words its event used to carry, which a screen now renders from the event's `error`, the refusal's
//! `checked_error()`. A sentence two bridges write lives here once; one bridge's own sentence is that bridge's catalog.
//!
//! **A venue's own words travel as words only where we do not know them**: [`RefusalBridgeCoreOrder::Said`] (and
//! [`RefusalBridgeCoreOrder::Coded`], the same with the venue's code) carry what a venue answered that no catalog
//! variant names, a code its bridge has not mapped, a transport's words. A venue code a bridge KNOWS is that bridge's
//! own variant (its `refusals.rs`), never `Said`.
//!
//! Every order helper of this crate takes a typed refusal (`vike_errors::ErrorEnum`): `crate::rest::refused`,
//! `crate::rest::cancel_refused`, `crate::rest::modify_refused`, `crate::rest::modify_not_sent`,
//! `crate::exec_actor::ExecutionClientActorCancelOutcome::Rejected`, `crate::rest::VenueRestRefusing`'s `why` and
//! `crate::execution_client::orders_held::ExecutionClientOrdersHeld::new`'s `reason`. Words a bridge has not given a
//! variant yet travel as [`UntypedWords`], which carries no `error`. A bridge's own sentence that rides a
//! `VenueApiError` into a shared answer travels as a [`VenueFailure`] built by [`VenueFailure::own`].
//!
//! **Each of those helpers writes the `error` ALONE** (SPEC_NO_TEXT §5, the 4c step: an order event carries no words):
//! `error: why.checked_error().map(Box::new)`, nothing formatted; a refusal with no `checked_error()` (an
//! [`UntypedWords`]) leaves an event with no `error` and no words.

use std::fmt;

use vike_errors::{AsParam, ErrorCode, ErrorEnum, ParamValue};

use crate::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};

vike_errors::error_enum! {
    /// An order, cancel or modify refusal more than one bridge raises (the module doc). Each literal is today's text;
    /// a constant other crates match (`crate::exec_actor::DEAD_THREAD_REASON` and its siblings) is its variant's
    /// `template()`, its one home.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalBridgeCoreOrder with ids RefusalBridgeCoreOrderId {
        /// The VENUE-WORDS carrier: what a venue answered, in its own words, where no catalog variant names the
        /// cause (a code its bridge has not mapped, words with no code). Never our own sentence, and never a call
        /// that did not reach the venue ([`RefusalBridgeCoreOrder::Unreached`]).
        Said { words: String } => "bridge.order.venue_said": "{words}",
        /// [`RefusalBridgeCoreOrder::Said`]'s words for a call whose OUTCOME IS UNKNOWN (a reply lost after the send,
        /// `E_TIMEOUT_AMBIGUOUS`, or a code the venue leaves open): the venue may have acted on it.
        SaidOutcomeUnknown { words: String } => outcome OutcomeUnknown,
            "bridge.order.venue_said_outcome_unknown": "{words}",
        /// A call that never reached the venue (a [`VenueApiError`] coded `0`, NOT SENT: a send the transport
        /// refused before the write, a body or a signature that could not be built): the transport's or a
        /// library's words, never the venue's. A sentence of a bridge's own is that bridge's variant
        /// ([`VenueFailure::own`]).
        Unreached { words: String } => outcome NotSent, "bridge.order.venue_unreached": "{words}",
        /// A venue error as `crate::transport::VenueApiError`'s `Display` writes it, its code and its words
        /// ([`RefusalBridgeCoreOrder::coded`]): the carrier where a reason quotes the whole error.
        Coded { code: i64, words: String } => "bridge.order.venue_error": "venue error {code}: {words}",
        /// A modify whose reply was lost after the send (`E_TIMEOUT_AMBIGUOUS`): the venue may have applied it.
        ModifyOutcomeUnknown { words: String } => outcome OutcomeUnknown, "bridge.order.modify_outcome_unknown":
            "modify outcome unknown (timed out after send; the venue may have applied it): {words}",
        /// A cancel whose reply was lost after the send (`E_TIMEOUT_AMBIGUOUS`): the venue may have cancelled it.
        CancelOutcomeUnknown { words: String } => outcome OutcomeUnknown, "bridge.order.cancel_outcome_unknown":
            "cancel outcome unknown (the venue may have cancelled it; the order stays live until the venue's word \
             or a read by its order client id ends it): {words}",
        /// The cancel of an order an EARLIER PROCESS placed, on an exec thread that refuses every command with `why`
        /// (`crate::rest::VenueRestRefusing`): nothing was sent, and the venue may still hold the order. `why` travels
        /// as its own error ([`CarriedReason`]); never [`RefusalBridgeCoreOrder::Unreached`], whose words are a
        /// transport's.
        CancelNotSentEarlierOrder { why: CarriedReason } => outcome NotSent,
            "bridge.order.cancel_not_sent_earlier_order":
            "{why}; this cancel was NOT sent, and an earlier process placed this order, so the venue may still hold it",
        /// A cancel the venue answered "no such order" (`crate::rest::OrderCancelAck::AlreadyGone`): no statement about
        /// how the order ended (`crate::exec_actor::ALREADY_GONE_REASON`).
        AlreadyGone => "bridge.order.cancel_already_gone":
            "the venue no longer holds this order (it may have just filled); its final state follows",
        /// A submit that timed out whose order the venue is PROVEN not to hold (`crate::rest::venue_confirms_absent`).
        SubmitAbsent => outcome NotSent, "bridge.order.submit_absent":
            "submit timed out; venue confirms order absent",
        /// A reconnect replay's order the venue refused while the stream was down (binance's, deribit's resync).
        RejectedInGap => "bridge.order.rejected_in_gap": "reconcile: order rejected during reconnect gap",
        /// A reconnect replay's order the venue closed while the stream was down: a refusal only when the venue
        /// closed it for a post-only cross (binance's, deribit's and okx's resync).
        ClosedInGap => "bridge.order.closed_in_gap": "reconcile: order closed during reconnect gap",
        /// A `CancelBatch` that reached a loop with no bulk-cancel path (`crate::exec_actor::cancel_batch_undeclared`).
        CancelBatchUndeclared => outcome NotSent, "bridge.order.cancel_batch_undeclared":
            "venue declared no bulk-cancel path (ExecutionClientActor::with_bulk_cancel)",
        /// A `SubmitBatch` that reached a loop with no bulk-submit path (`crate::exec_actor::submit_batch_undeclared`).
        SubmitBatchUndeclared => outcome NotSent, "bridge.order.submit_batch_undeclared":
            "this order was NOT sent: the venue declared no bulk-submit path \
             (ExecutionClientActor::with_bulk_submit)",
        /// A command handed to an exec actor whose venue loop has ended.
        ExecThreadUnavailable => outcome NotSent, "bridge.order.exec_thread_unavailable":
            "venue exec thread unavailable",
        /// A command handed to an exec thread that died (`crate::exec_actor::DEAD_THREAD_REASON`): nothing was sent.
        DeadThread => outcome NotSent, "bridge.order.exec_thread_dead":
            "NOT sent: the venue exec thread died (a panic, a bug; the log has its message), so the venue was not \
             asked and nothing changed there. The account trades again once its adapter restarts: set its \
             `account.active` off and on",
        /// The cancel or modify an exec thread was sending when it died (`crate::exec_actor::DIED_SENDING_REASON`).
        DiedSending => outcome OutcomeUnknown, "bridge.order.exec_thread_died_sending":
            "outcome unknown: the venue exec thread died (a panic, a bug; the log has its message) while sending \
             this, so the venue may have acted on it; the order's state comes from its stream or the next reconcile",
        /// An order that waited `waited_s` on the exec queue, past the `max_s` an order may wait
        /// (`crate::exec_actor::too_old_to_send`, `crate::exec_actor::too_old_to_post`).
        TooOldToSend { waited_s: f64, max_s: u64 } => outcome NotSent, "bridge.order.too_old_to_send":
            "this order was NOT sent. It waited {waited_s:.1} s behind earlier calls to the venue, past the {max_s} s \
             an order may wait, so nothing was signed or sent. Send it again if it is still wanted.",
        /// A modify that waited `waited_s`, past the `max_s` a modify may wait
        /// (`crate::exec_actor::too_old_to_modify`).
        TooOldToModify { waited_s: f64, max_s: u64 } => outcome NotSent, "bridge.order.too_old_to_modify":
            "this modify was NOT sent. It waited {waited_s:.1} s behind earlier calls to the venue, past the {max_s} s \
             an modify may wait, so the order keeps its terms. Send it again if it is still wanted.",
        /// A close that waited, on a venue that now holds no position on `symbol`
        /// (`crate::exec_actor::late_close_size`).
        LateCloseFlat { symbol: vike_marketdata::Symbol } => outcome NotSent, "bridge.order.late_close_flat":
            "this close was NOT sent: it waited behind earlier calls to the venue, and the venue now holds nothing \
             it could close (flat on `{symbol}`), so sending it would open a position. Check the position",
        /// A close that waited, on a venue whose position `held` on `symbol` faces the other way
        /// (`crate::exec_actor::late_close_size`).
        LateCloseFacing { held: f64, symbol: vike_marketdata::Symbol }
            => outcome NotSent, "bridge.order.late_close_facing":
            "this close was NOT sent: it waited behind earlier calls to the venue, and the venue now holds nothing \
             it could close ({held} on `{symbol}`), so sending it would open a position. Check the position",
        /// A trigger order asking a trigger price series `venue` cannot take
        /// (`crate::trigger::deny_unsupported_trigger_by`); `source` is the series' `Debug` word (`Last`, `Mark`,
        /// `Index`).
        /// An order on `symbol` while its properties (its grid) are unknown, `why` the fetch's own error
        /// (`crate::venue_adapter::properties_not_loaded`).
        PropertiesNotLoaded { venue: String, symbol: String, why: String }
            => outcome NotSent, "bridge.order.properties_not_loaded":
            "{venue}: {symbol}: properties not loaded ({why}); the order was NOT sent, and the properties are \
             fetched again",
        /// An order on `symbol` whose bridge was started with no grid lender (outside a gatewayhub: a smoke, a tool): a
        /// bridge that signs only on the grid the gatewayhub lends it (decision 0337 item 4) has none, and never takes
        /// one of its own (`crate::grid_cell::GridBookLent::grid_of`).
        GridNoLender { symbol: vike_marketdata::Symbol } => outcome NotSent, "bridge.order.grid_no_lender":
            "this order on `{symbol}` was NOT sent: its bridge was started with no grid lender (it runs outside a \
             gatewayhub), and it signs an order only on the grid the gatewayhub lends it, never on one of its own",
        /// An order on `symbol` the gatewayhub lent no grid for, `why` the lender's words (the venue's list could not
        /// be read, it lists no such symbol, its row has no usable grid); the next order asks again.
        GridNotLent { symbol: vike_marketdata::Symbol, why: String } => outcome NotSent, "bridge.order.grid_not_lent":
            "this order on `{symbol}` was NOT sent: the gatewayhub lent no grid for it ({why}), and its bridge signs \
             an order only on a lent grid, never on one of its own",
        TriggerByUnsupported { source: String, venue: String }
            => outcome NotSent, "bridge.order.trigger_by_unsupported":
            "trigger_by {source} is not supported on {venue} — order refused, never silently coerced to a different \
             trigger price series",
    }
}

impl RefusalBridgeCoreOrder {
    /// `err` as its `Display` writes it ([`RefusalBridgeCoreOrder::Coded`]): what a reason built from
    /// `err.to_string()` carries.
    #[must_use]
    pub fn coded(err: &VenueApiError) -> Self {
        Self::Coded { code: err.code, words: err.msg.clone() }
    }

    /// The words of a failed call by its CODE (decision 0301, never its words), its outcome the one
    /// `VenueApiError::refusal` names: coded `0`, it never reached the venue ([`Self::Unreached`]); a lost reply
    /// ([`E_TIMEOUT_AMBIGUOUS`]) may have landed ([`Self::SaidOutcomeUnknown`]); any other code is the venue's answer
    /// ([`Self::Said`]).
    #[must_use]
    pub fn words_of(err: &VenueApiError) -> Self {
        let words = err.msg.clone();
        match err.code {
            0 => Self::Unreached { words },
            E_TIMEOUT_AMBIGUOUS => Self::SaidOutcomeUnknown { words },
            _ => Self::Said { words },
        }
    }

    /// The refusal of a cancel that failed with `err` (`crate::rest::cancel_rejected`): OUTCOME UNKNOWN in words that
    /// say so when the reply was lost after the send, else [`Self::words_of`].
    #[must_use]
    pub fn cancel_failed(err: &VenueApiError) -> Self {
        if err.code == E_TIMEOUT_AMBIGUOUS {
            Self::CancelOutcomeUnknown { words: err.msg.clone() }
        } else {
            Self::words_of(err)
        }
    }

    /// [`Self::cancel_failed`] for a modify (`crate::rest::modify_rejected`).
    #[must_use]
    pub fn modify_failed(err: &VenueApiError) -> Self {
        if err.code == E_TIMEOUT_AMBIGUOUS {
            Self::ModifyOutcomeUnknown { words: err.msg.clone() }
        } else {
            Self::words_of(err)
        }
    }
}

/// **A failed venue call whose words may be the bridge's OWN sentence** (the shared hook: a bridge's sentence that
/// rides a [`VenueApiError`] into the shared cancel answer is the bridge's refusal, never the venue's
/// [`RefusalBridgeCoreOrder::Said`]). `err` is the error as the call's `VenueApiError` answers it: its code decides the
/// record's catalog id (`VenueApiError::refusal`) and whether a lost reply is read back. `own` is the
/// `checked_error()` of the bridge's typed refusal `err`'s words render from ([`Self::own`]); `None` = the venue's or
/// the transport's words (`From<VenueApiError>`), which the shared answer types by their code
/// (`crate::rest::cancel_rejected`). Words of our own always come typed: since the 4c step an event keeps no words, so
/// a sentence with no variant would reach the operator as nothing (there is no `From<String>`; a per-symbol client
/// factory's refusal is the bridge's own variant). `crate::rest::VenueRest::cancel_order_typed` answers it, and
/// `crate::rest::cancel_rejected_by` answers a cancel from it. `own` is boxed (an event's `error` is a
/// `vike_errors::NestedError` handle; this failure may be held across a retry, so it keeps its code by value): an
/// inline [`ErrorCode`] would make every `Result` carrying this failure large.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenueFailure {
    pub err: VenueApiError,
    pub own: Option<Box<ErrorCode>>,
}

impl VenueFailure {
    /// The failure `why` words, coded `code` as the `VenueApiError` it replaces was (`0` NOT SENT, the sentinel
    /// `E_TIMEOUT_AMBIGUOUS`, a venue's or a bridge-local code): the error's words are `why`'s `Display` byte for byte.
    #[must_use]
    pub fn own(code: i64, why: impl ErrorEnum) -> Self {
        let own = why.checked_error().map(Box::new);
        Self { err: VenueApiError { code, msg: why.to_string(), http_status: None }, own }
    }
}

impl From<VenueApiError> for VenueFailure {
    fn from(err: VenueApiError) -> Self {
        Self { err, own: None }
    }
}

/// The error's words, for the log.
impl fmt::Display for VenueFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.err.msg)
    }
}

/// The bridge's own refusal, `None` for words that are not ([`VenueFailure`]'s doc).
impl ErrorEnum for VenueFailure {
    fn checked_error(&self) -> Option<ErrorCode> {
        self.own.as_deref().copied()
    }
}

/// **A refusal of any enum, carried in another's field** ([`RefusalBridgeCoreOrder::CancelNotSentEarlierOrder`]'s
/// `why`, from `crate::rest::VenueRestRefusing`'s boxed `why`, whose enum is the bridge's): its error travels as the
/// carrier's `Error` param, so a screen renders it from its own id; its words stay in this process, for the log and
/// the gate's comparison. A reason with no error ([`UntypedWords`]) travels as `Text` of its words, as a field with no
/// kind does.
#[derive(Debug, Clone, PartialEq)]
pub struct CarriedReason {
    error: Option<Box<ErrorCode>>,
    words: String,
}

impl CarriedReason {
    /// `why`, its error and its words.
    #[must_use]
    pub fn of(why: &dyn ErrorEnum) -> Self {
        Self { error: why.checked_error().map(Box::new), words: why.to_string() }
    }
}

impl fmt::Display for CarriedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.words)
    }
}

impl ErrorEnum for CarriedReason {
    fn checked_error(&self) -> Option<ErrorCode> {
        self.error.as_deref().copied()
    }
}

impl AsParam for CarriedReason {
    fn as_param(&self) -> ParamValue {
        self.error
            .as_deref()
            .map_or_else(|| ParamValue::text(&self.words), |code| ParamValue::error(*code))
    }
}

/// **A bridge's refusal words that no catalog variant carries yet**: an event built from it carries no `error`
/// (`checked_error()` is `None`) and, since the 4c step, no words either. The errors plan's PRs F1–F4 give each a
/// variant of the bridge's own catalog (or [`RefusalBridgeCoreOrder::Said`] for a venue's words); `git grep
/// UntypedWords` is what is left.
/// shortcut: a stand-in while the bridges' refusals are typed; delete it once no bridge names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntypedWords(pub String);

impl fmt::Display for UntypedWords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl ErrorEnum for UntypedWords {
    fn checked_error(&self) -> Option<ErrorCode> {
        None
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
