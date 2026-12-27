//! The webhook target builders: a caller-supplied credential map -> configs -> raw or queued sinks, and
//! the same map -> the client's support webhook.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use super::retried::{DELIVERY_RETRY_PAUSES, RetriedWebhook};
use super::{
    AlertSink, ErrorWords, QueuedSink, QueuedSinkStop, SupportWebhook, UreqTransport,
    WebhookConfig, WebhookKind, WebhookSink,
};

/// **Every credential name [`webhook_configs_from_env`] can look up** — the declaration a SCOPED
/// credential reader needs in order to ask for these three and nothing else.
///
/// Owner ruling 2026-09-16: restrict what a process materialises.
/// `crates/vike-datahub/src/recorder.rs` mounts alerting on a daemon that trades nothing; it
/// declares THIS constant as its scope. Living here rather than at that call site is the point — a
/// scope restated in the consuming crate could drift from the reader, and the drift's symptom would
/// be alerting silently delivering nowhere.
/// `the_declared_webhook_keys_are_the_ones_the_reader_uses` holds the two together.
pub const WEBHOOK_KEYS: [&str; 3] =
    ["VIKE_ALERT_TELEGRAM_TOKEN", "VIKE_ALERT_TELEGRAM_CHAT_ID", "VIKE_ALERT_WEBHOOK_URL"];

/// Build the available webhook targets from a caller-supplied credential map — the ONLY entry
/// point, and `Layer::Injected` by construction (the same `&HashMap<String, String>` shape
/// `vike_tradehub::reconcile_config` and every venue `config.rs` loader take). A target is built ONLY
/// when its credentials are present, so an operator who configures nothing gets an empty list and
/// every webhook-targeted rule delivers nowhere — byte-identical to the alerting engine being off.
///
/// There is deliberately NO convenience twin that opens the credential store itself: the read
/// belongs to the calling binary — where the rule puts it — and a twin would cost this crate a
/// `vike-bridge-core` edge (this crate's `Cargo.toml` says why there is none).
///
/// Keys (the workspace credential store):
/// - `VIKE_ALERT_TELEGRAM_TOKEN` + `VIKE_ALERT_TELEGRAM_CHAT_ID` ⇒ a `"telegram"` target.
/// - `VIKE_ALERT_WEBHOOK_URL` ⇒ a `"webhook"` (generic) target.
pub fn webhook_configs_from_env(env: &HashMap<String, String>) -> Vec<WebhookConfig> {
    let get = |k: &str| -> Option<String> {
        let v = env.get(k)?.trim();
        (!v.is_empty()).then(|| v.to_string())
    };
    let mut out = Vec::new();
    if let (Some(token), Some(chat_id)) =
        (get("VIKE_ALERT_TELEGRAM_TOKEN"), get("VIKE_ALERT_TELEGRAM_CHAT_ID"))
    {
        out.push(WebhookConfig {
            name: "telegram".to_string(),
            kind: WebhookKind::Telegram { token, chat_id },
        });
    }
    if let Some(url) = get("VIKE_ALERT_WEBHOOK_URL") {
        out.push(WebhookConfig { name: "webhook".to_string(), kind: WebhookKind::Generic { url } });
    }
    out
}

/// **The credential-store name of the client's support webhook** (decision 0306 item 9): the Discord
/// execute-webhook url of THAT client's private channel, which the owner gives and can revoke, so it
/// is never compiled in. Not one of [`WEBHOOK_KEYS`]: no daemon pages through it, and a scoped
/// alerting read must not materialise it.
pub const SUPPORT_WEBHOOK_KEY: &str = "VIKE_SUPPORT_WEBHOOK_URL";

/// The client's [`SupportWebhook`] out of a caller-supplied credential map, or `None` when the map
/// holds no [`SUPPORT_WEBHOOK_KEY`] (the caller's fallback: save the file and open its folder). The
/// same injected shape as [`webhook_configs_from_env`]: the binary reads its store, this reads the map.
pub fn support_webhook_from_env(env: &HashMap<String, String>) -> Option<SupportWebhook> {
    let url = env.get(SUPPORT_WEBHOOK_KEY)?.trim();
    (!url.is_empty()).then(|| SupportWebhook { url: url.to_string() })
}

/// Build boxed [`WebhookSink`]s (real `ureq` transport) from a set of [`WebhookConfig`]s — the
/// RAW registration of every configured webhook target on an engine.
///
/// ⚠ **These sinks BLOCK the caller for as long as the endpoint takes**, up to
/// [`UreqTransport`]'s 10 s global timeout, once per alert per target, inline in
/// `AlertEngine::dispatch`. No daemon registers them any more: the tradehub and the recorder build theirs
/// through [`queued_ureq_webhook_sinks`].
/// It is NOT acceptable on a loop that also polls a stop flag, which is what
/// [`queued_ureq_webhook_sinks`] is for. Reach for that one unless you can write down why this one
/// is safe where you are calling it.
pub fn ureq_webhook_sinks(configs: Vec<WebhookConfig>) -> Vec<Box<dyn AlertSink>> {
    configs
        .into_iter()
        .map(|config| {
            Box::new(WebhookSink::new(config, UreqTransport::new())) as Box<dyn AlertSink>
        })
        .collect()
}

/// The BOUNDED twin of [`ureq_webhook_sinks`]: every configured webhook target as a
/// [`QueuedSink`], plus the stop handle its owner must shut down.
///
/// This is what a caller on a LOOP wants — a daemon tick, a repaint, anything that also has to
/// observe a stop flag — because the sinks it returns cannot park that loop on the wire. The plain
/// twin above stays for a caller that has already decided a blocking POST is acceptable where it
/// stands, and its own doc says which is which.
///
/// Each target ASKS AGAIN: behind its queue is a `RetriedWebhook` (three asks, 1 s then 4 s apart, on the target's
/// own thread), and an alert that failed every ask adds one to `failed`, the caller's counter, shared by every target
/// built here, and is said at `warn`.
///
/// The two `Vec`s are positionally paired by target and both preserve `configs`' order, so a
/// caller that logs an outcome can name the target from either.
///
/// `error_words` is how every target puts an alert's typed error into words at send
/// ([`WebhookSink::with_error_words`]): the tradehub's, whose order alerts carry one; `None` sends the body.
pub fn queued_ureq_webhook_sinks(
    configs: Vec<WebhookConfig>,
    capacity: usize,
    failed: &Arc<AtomicU64>,
    error_words: Option<ErrorWords>,
) -> (Vec<Box<dyn AlertSink>>, Vec<QueuedSinkStop>) {
    let mut sinks: Vec<Box<dyn AlertSink>> = Vec::with_capacity(configs.len());
    let mut stops = Vec::with_capacity(configs.len());
    for config in configs {
        let name = config.name.clone();
        let target = RetriedWebhook::new(
            config,
            UreqTransport::new(),
            error_words,
            &DELIVERY_RETRY_PAUSES,
            Arc::clone(failed),
        );
        let inner: Box<dyn AlertSink> = Box::new(target);
        let (sink, stop) = QueuedSink::spawn(name, capacity, inner);
        sinks.push(Box::new(sink));
        stops.push(stop);
    }
    (sinks, stops)
}
