//! The delivery seam: where a [`FiredAlert`] goes. An [`AlertSink`] is a fire-and-forget consumer;
//! `AlertEngine` broadcasts each fired alert to every registered sink, and each
//! sink SELF-FILTERS on the alert's `AlertTargets` (so routing lives in the alert, not the
//! dispatcher).
//!
//! Three sinks ship here:
//! - [`LogSink`] — one structured `tracing` record per alert, the sink every daemon that mounts an
//!   engine registers; its level, message prefix and `title` field are the daemon's parameters.
//! - [`InProcessSink`] — an in-memory buffer a GUI could drain for toasts / OS notifications. None
//!   does: the desktop mounts no alert engine, so its callers today are tests.
//! - [`WebhookSink`] — an optional Telegram / generic-webhook POST over the existing `ureq` + rustls
//!   stack (no second HTTP/TLS crate). The blocking POST is done by an injected [`WebhookTransport`]
//!   so the seam is testable with a fake sender and never touches the network in CI.
//!
//! …and one DECORATOR, which is where this seam's only BOUND lives:
//! - [`QueuedSink`] — a bounded queue plus one delivery thread in front of a slow sink, so
//!   `deliver` becomes an enqueue and the caller's loop never waits on the wire. Register a
//!   wire-touching sink through it, not raw: without it the [`AlertSink`] contract's "must NEVER
//!   block the caller for long" is a request rather than a property, and a venue outage parked a
//!   whole daemon inside `AlertEngine::dispatch` for half an hour. The measurement, the overflow
//!   policy and what this deliberately does NOT do are on [`QueuedSink`]'s own doc.
//!
//! Beside the sinks, one send that is no sink: [`SupportWebhook::send_file`] posts ONE file (the support bundle)
//! as a Discord webhook attachment, on the user's click only, capped at [`ATTACHMENT_CAP_BYTES`], built from the
//! caller's map by [`support_webhook_from_env`] and answering a typed [`FileSendOutcome`].
//!
//! Behind each queue [`queued_ureq_webhook_sinks`] puts a target that ASKS AGAIN (`retried`'s `RetriedWebhook`, over
//! `vike_utility::retry::retry_on_pauses`) and counts, in its caller's counter, every alert that failed every ask.
//!
//! **Secrets** (`WebhookKind`'s bot token, a Discord/Slack webhook URL) never reach `Debug` (manual
//! redacting impl) and never reach a log: a failed [`WebhookSink`] delivery logs the target NAME and
//! a coarse error CATEGORY only — never the endpoint URL (a Telegram URL embeds the token) nor the
//! raw transport error (which can echo the request target). Built from a CALLER-SUPPLIED credential
//! map via [`webhook_configs_from_env`], the same absent-credentials-is-the-gate idiom the venues
//! use — this crate never opens the credential store itself, so nothing here can load a Telegram
//! token its caller did not hand it.

mod attachment;
mod in_process;
mod log;
mod queued;
mod retried;
mod targets;
mod telegram;
mod webhook;

use super::rule::AlertTargets;

pub use attachment::{
    ATTACHMENT_CAP_BYTES, FileRefusal, FileSendOutcome, SendFailure, SupportWebhook,
};
pub use in_process::InProcessSink;
pub use log::{LogSink, LogSinkRecord};
pub use queued::{
    DEFAULT_QUEUE_CAPACITY, QueuedSink, QueuedSinkOutcome, QueuedSinkStop, STOP_POLL,
};
pub use targets::{
    SUPPORT_WEBHOOK_KEY, WEBHOOK_KEYS, queued_ureq_webhook_sinks, support_webhook_from_env,
    ureq_webhook_sinks, webhook_configs_from_env,
};
pub use telegram::{telegram_bot_url, telegram_send_message_body, telegram_send_message_url};
pub use webhook::{
    ErrorWords, UreqTransport, WebhookConfig, WebhookFailure, WebhookKind, WebhookSink,
    WebhookTransport,
};

/// One fired alert — the immutable output of the evaluator, handed to every [`AlertSink`]. Carries
/// the rule's delivery `targets` so the dispatcher needs no back-reference to the rule.
///
/// It lives HERE, not in the evaluator that produces it, because it is the one type the evaluator
/// and the sinks share: the sinks below take it, so any consumer can build and deliver one without
/// the evaluator.
#[derive(Debug, Clone, PartialEq)]
pub struct FiredAlert {
    /// the rule that fired (correlation id).
    pub rule_id: String,
    /// the rule's label (its `name`, or `id` when unnamed) — the message title.
    pub title: String,
    /// the specifics that fired it (numbers/context) — the message body.
    pub body: String,
    /// wall-clock ms of the fire (the `now_ms` the caller passed).
    pub ts_ms: i64,
    /// delivery targets, copied from the rule.
    pub targets: AlertTargets,
    /// The refusal the alert reports, typed (an order alert whose event carried one): a webhook target puts it into
    /// words at send ([`WebhookSink::with_error_words`]) in place of [`Self::body`], which every other sink reads.
    pub error: Option<AlertError>,
}

/// A refusal a [`FiredAlert`] reports, as it travels (decision 0319): what a webhook target sends instead of the body
/// when its [`ErrorWords`] can say it, `{head} [<id>]: <words>` as the errors table shows the error.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertError {
    /// The body's words ahead of the refusal (`order c1 on okx denied`).
    pub head: String,
    /// The refusal's catalog id number and typed params, its words kept by value: a queued alert waits for its send
    /// (a target's queue, its retries) while this process's bounded text table may drop the code's own texts.
    pub code: vike_errors::KeptError,
}

/// A fire-and-forget alert consumer. `deliver` must NEVER block the caller for long and must NEVER
/// panic (an alert delivery failure is logged, not propagated) — the engine calls it inline while
/// draining rules off the hot fold.
///
/// ⚠ **"NEVER block the caller for long" is a CONTRACT this trait cannot enforce, and
/// [`WebhookSink`] does not keep it.** That sink performs a BLOCKING HTTP POST whose only bound is
/// [`UreqTransport`]'s 10 s global timeout, `AlertEngine::dispatch` calls every sink inline and
/// serially for every fired alert, and nothing between the two batches or defers. Put a
/// wire-touching sink behind [`QueuedSink`] and the contract becomes a property of the type rather
/// than a hope about the endpoint.
pub trait AlertSink: Send + Sync {
    fn deliver(&self, alert: &FiredAlert);

    /// Would this sink do anything at all with `alert`? The ROUTING predicate, hoisted out of
    /// `deliver` so a decorator can ask before spending a resource on an alert the sink will
    /// discard — [`QueuedSink`] checks it before taking a queue slot, so a target that is not
    /// routed cannot crowd out one that is.
    ///
    /// The default is "yes", which is right for a sink that consumes everything (a log sink, a
    /// test tap). An implementation that filters MUST answer here and have `deliver` consult the
    /// same predicate rather than re-spelling it: two copies of a routing rule is exactly the
    /// duplication that lets a decorator and its inner sink disagree.
    fn accepts(&self, _alert: &FiredAlert) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
