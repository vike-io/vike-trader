//! StudioChatPane: the in-app AI chat, a model on the user's own key (`vike_ai::make_client`) driven over the
//! `vike-mcp` tool table in this process ([`converse`]): the tools, their schemas and the system prompt Claude is
//! given, through the one router (the research-cloud plan's (ц), the owner's "yes" of 2026-12-09: one set of AI
//! tools). Its session holds exactly this PC's role on the backtest server (`vike_mcp::Server::in_process`, the
//! owner's ruling of 2026-12-10): a `backtester` checks and reads strategies there, an `admin` is shown every
//! tool an `admin` may send and reaches the node the desktop dials, and each node write still passes `vike-mcp`'s
//! preview gate.
//!
//! ⚠ **The chat only PROPOSES** (decision 0335, the owner's "yes" of 2026-12-19: the site's way). The roster is
//! not forked; what differs is how [`converse`] answers three kinds of call. A call of a run tool
//! (`vike_mcp::Server::run_tool`) is not sent: it becomes [`StudioChatReply::run`], a button the Studio draws with
//! its price, and the model is told so ([`RUN_IS_PROPOSED`]). A call that would BUILD a Rust file
//! (`vike_mcp::Server::builds`: a build is charged in units on a server with a tariff) is not sent: it sets
//! [`StudioChatReply::build`], a "Build it" button ([`BUILD_IS_PROPOSED`]). A call that would write or delete a file on the
//! server (`vike_mcp::Server::writes_a_file`) is not sent either ([`FILE_IS_PROPOSED`]). The Rhai text it handed a
//! tool is [`StudioChatReply::code`], a change the user applies or discards. Every other call (a Rhai check, a
//! read) runs as before and is listed in [`StudioChatReply::steps`]. So nothing runs, nothing is charged and no
//! file or buffer changes without the user's click.
//!
//! The
//! chat's own Rhai prompt, its two tools and the trial ledger it kept on this PC (`ai_trials.json` and its learnings
//! file, left on disk and read by nothing) are deleted: every backtest it runs is a run the backtest server saves
//! under the caller's runs root, where the attempts are counted. `send()` spawns a worker thread and returns a
//! receiver through `vike_studio_core::spawn_outcome`; `StudioState` owns the `Receiver<StudioChatOutcome>` (the
//! `chat_rx` field, drained by `poll()`) the way it owns `run_rx`. egui paint is not unit-tested here (SP2
//! discipline); the pure helpers and [`converse`] are.
//!
//! ⚠ This pane reads NO credential store and NO environment (split-plane I8). It used to call the
//! workspace `.env` loader twice — once at construction to decide which providers to offer, once
//! per `send()` for the key itself — which made a GUI pane the thing that opened
//! `<project>/settings/secrets.env`, dragged `vike-bridge-core` (and vike-execution behind it) into a
//! crate that is meant to become a thin client, and put `crates/vike-studio/src/panes/chat/mod.rs` on
//! `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `CREDENTIAL_STORE_PIN`. The keys arrive as a
//! [`StudioChatApiKeys`] parameter now, resolved by the composition root from the sweep it already owns.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use vike_ai::{LlmClient, Provider, ToolSpec, make_client};
use vike_hub_protocol::access::Role;
use vike_hub_protocol::auth::HubKeys;

/// What one chat turn answered: the model's last words, and the last Rhai strategy text it handed a tool
/// (`validate_strategy`'s `script`, `save_strategy_file`'s `text`), which the pane offers to Apply to the editor.
/// `code` is empty when it handed none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StudioChatReply {
    pub text: String,
    pub code: String,
    /// The titles of the tools it called that ran (a check, a read), each once, in call order.
    pub steps: Vec<String>,
    /// The last run it asked for: PROPOSED, never started (the module doc).
    pub run: Option<StudioChatRun>,
    /// Whether it asked for a Build of a Rust file: PROPOSED, never started (the module doc).
    pub build: bool,
}

/// A run the model asked for and the chat did not start: the kind of run, and the profile it wrote, shown to the
/// user as what it asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioChatRun {
    pub kind: vike_mcp::InProcessRun,
    pub profile: String,
}

/// What the model is answered when it calls a run tool: the run is a button now, and what that button runs.
pub(crate) const RUN_IS_PROPOSED: &str = "Shown to the user as a button with its price. NOT started and not \
     priced here: the run starts only if they click it. The button runs the strategy in the Studio's editor on the \
     data and settings the Studio holds (the Context above), not this profile: when the run needs another market, \
     other dates or other parameters, say which to set in the run setup. A change to the code is applied by the \
     user first.";

/// What the model is answered when it calls a tool that builds a Rust strategy file.
pub(crate) const BUILD_IS_PROPOSED: &str = "Shown to the user as a Build button. NOT built: a build is charged in \
     units, so it starts only if they click it. The button builds the Rust file in the Studio's editor, not this \
     text. Its answer is shown to the user, not to you.";

/// What the model is answered when it calls a tool that writes or deletes a file on the server.
pub(crate) const FILE_IS_PROPOSED: &str = "NOT written: in the Studio you change no file. A Rhai text you handed \
     this tool or validate_strategy is shown to the user as a proposed change to the editor, which they apply or \
     discard, and they save the file themselves.";

/// The transcript role of a line the Studio wrote itself: what a click on a proposal did.
pub(crate) const NOTE: &str = "note";

/// Outcome of one chat round trip on the worker thread: the reply, or a human-readable failure (no API key, or
/// the worker panicked — surfaced by `poll()`'s disconnect arm).
pub(crate) type StudioChatOutcome = Result<StudioChatReply, String>;

/// The AI-provider keys the StudioChatPane needs — resolved by the BINARY and handed in, never read here.
///
/// These are NOT venue credentials: they buy strategy generation from a third-party model, and
/// absent, the pane simply offers no provider and the Send button stays disabled. Nothing about
/// trading changes.
///
/// # Where they come from
///
/// The credential store — the same store every venue credential lives in (the settings database;
/// the `secrets.env` file store was removed on 2026-10-07), resolved by the same `vike_secrets`
/// walk. An operator writes them with `vike-trader secrets set ANTHROPIC_API_KEY` (or
/// `CEREBRAS_API_KEY`), the value on stdin. It arrives as a PARAMETER ([`StudioChatApiKeys::resolve`])
/// because this is a library: only the binary reads global configuration state. The app root
/// resolves it from the one credential map it loads.
///
/// Resolved ONCE, at construction: a key added to the store afterwards needs a restart. That was
/// already true before the injection — the provider list `has_key()` gates Send on was computed at
/// construction, so a later `send()`'s second store read could never enable a provider the picker
/// was not already offering.
///
/// ⚠ A present-but-BLANK value counts as PRESENT, deliberately preserving the pre-injection
/// behaviour exactly: the old gate was `contains_key`, so an `ANTHROPIC_API_KEY=` line offered the
/// provider and handed the empty string to `make_client`. Blank and absent differ here — blank is
/// offered and fails at the provider — and silently changing which providers the picker lists is
/// not this type's business.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StudioChatApiKeys {
    /// `ANTHROPIC_API_KEY`.
    pub anthropic: Option<String>,
    /// `CEREBRAS_API_KEY`.
    pub cerebras: Option<String>,
}

impl StudioChatApiKeys {
    /// Resolve both keys from an already-loaded credential map.
    ///
    /// PURE — no environment read, no file read, so the provider-availability rule is unit-testable
    /// without a store on disk or a mutated process global.
    pub fn resolve(store: &HashMap<String, String>) -> Self {
        Self {
            anthropic: store.get(Provider::Anthropic.credential_key()).cloned(),
            cerebras: store.get(Provider::Cerebras.credential_key()).cloned(),
        }
    }

    /// This provider's key, if one was supplied.
    fn key(&self, provider: Provider) -> Option<String> {
        match provider {
            Provider::Anthropic => self.anthropic.clone(),
            Provider::Cerebras => self.cerebras.clone(),
        }
    }

    /// Which providers have a usable key — the provider selector only ever offers these (computed
    /// once at `StudioChatPane::new`, not per frame).
    pub(crate) fn providers(&self) -> Vec<Provider> {
        [Provider::Anthropic, Provider::Cerebras]
            .into_iter()
            .filter(|p| self.key(*p).is_some())
            .collect()
    }
}

/// Redacts. A key is a secret, and this type is the only place one is NAMED rather than living as
/// an anonymous local — so it gets the same manual `Debug` every credential type in this workspace
/// has.
impl std::fmt::Debug for StudioChatApiKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = |v: &Option<String>| if v.is_some() { "<set>" } else { "<unset>" };
        f.debug_struct("StudioChatApiKeys")
            .field("anthropic", &shown(&self.anthropic))
            .field("cerebras", &shown(&self.cerebras))
            .finish()
    }
}

/// What the chat asks each provider for and how long it waits — the three `preferences.ai_*` rows,
/// resolved by the BINARY and handed in like [`StudioChatApiKeys`], never read here.
///
/// `vike-ai` is a library with no model id or timeout of its own (`vike_ai::make_client` takes
/// both), so THIS is where a default is needed for a pane that was handed nothing; it is
/// [`vike_config::Preferences::default`]'s, the one place the defaults are written. The model ids
/// were validated where the row is written and loaded (1 to 100 characters of ASCII letters,
/// digits and `._:/-`); whether a provider KNOWS an id is its answer, and a wrong one comes back as
/// an HTTP error line in the chat pane — the chat generates and backtests strategies and places no
/// order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioChatConfig {
    /// `preferences.ai_anthropic_model` — the model id sent to Anthropic.
    pub anthropic_model: String,
    /// `preferences.ai_cerebras_model` — the model id sent to Cerebras.
    pub cerebras_model: String,
    /// `preferences.ai_timeout_secs` — the bound on one provider request.
    pub timeout: Duration,
}

impl Default for StudioChatConfig {
    /// The values a box with no `preferences.ai_*` row runs: the model ids and the timeout this
    /// pane has always used.
    fn default() -> Self {
        let p = vike_config::Preferences::default();
        Self {
            anthropic_model: p.ai_anthropic_model,
            cerebras_model: p.ai_cerebras_model,
            timeout: Duration::from_secs(u64::from(p.ai_timeout_secs)),
        }
    }
}

impl StudioChatConfig {
    /// The model id this provider is asked for.
    fn model(&self, provider: Provider) -> &str {
        match provider {
            Provider::Anthropic => &self.anthropic_model,
            Provider::Cerebras => &self.cerebras_model,
        }
    }
}

/// Apply the chat's script into the editor buffer. The Studio shows a line-level diff
/// ([`diff_rows`]) of `editor_source` -> `reply.code` first, so Apply is a reviewed action rather
/// than a blind clobber; the write itself is still a whole-buffer replace once the user accepts.
pub(crate) fn apply_result(editor_source: &mut String, reply: &StudioChatReply) {
    *editor_source = reply.code.clone();
}

/// One line of a rendered diff: whether it's unchanged, inserted (in `new`), or deleted (from `old`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StudioChatDiffKind {
    Equal,
    Insert,
    Delete,
}

/// A single diff line: its change kind plus the line text (newline stripped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudioChatDiffRow {
    pub kind: StudioChatDiffKind,
    pub text: String,
}

/// The Studio's context for the chat, prepended to the user's words: the slice its picker holds, the code in its
/// editor (`file`, empty for a buffer no file holds yet), and that here the model only proposes. Only what the
/// Studio knows and the tools do not; how to write and check a strategy is the tools' and the system prompt's, the
/// ones Claude is given (no API contract is written here: that would be the second prompt the owner's (ц) ruled
/// out). Pure/testable.
pub(crate) fn grounding_preamble(
    venue: &str,
    symbol: &str,
    interval: &str,
    file: &str,
    code: &str,
) -> String {
    let file = if file.is_empty() { "a strategy not saved yet" } else { file };
    format!(
        "# Context\n\
         The user's Studio has {symbol} on {venue} at the {interval} interval selected: a backtest the \
         request needs runs on that slice unless it says otherwise.\n\
         In this Studio you only PROPOSE. A run tool you call is shown to the user as a button with its price \
         and starts only on their click; the strategy text you hand validate_strategy is shown as a change to \
         the editor that they apply or discard; you write no file. Never say that you ran or changed something.\n\
         The editor holds {file}:\n```\n{code}\n```"
    )
}

/// Line-level diff of the current editor buffer (`old`) against the AI-generated script (`new`),
/// for the StudioChatPane "review changes" view. A pure transform over the two strings (unit-tested);
/// the egui rendering that colors these rows is not (SP2 discipline).
pub(crate) fn diff_rows(old: &str, new: &str) -> Vec<StudioChatDiffRow> {
    let diff = similar::TextDiff::from_lines(old, new);
    diff.iter_all_changes()
        .map(|change| {
            let kind = match change.tag() {
                similar::ChangeTag::Equal => StudioChatDiffKind::Equal,
                similar::ChangeTag::Insert => StudioChatDiffKind::Insert,
                similar::ChangeTag::Delete => StudioChatDiffKind::Delete,
            };
            StudioChatDiffRow { kind, text: change.value().trim_end_matches('\n').to_string() }
        })
        .collect()
}

/// One assistant transcript line for a chat outcome: the model's words, or a hard failure (no key / worker
/// disconnect).
pub(crate) fn summary_of(outcome: &StudioChatOutcome) -> String {
    match outcome {
        Ok(reply) => reply.text.clone(),
        Err(e) => format!("Error: {e}"),
    }
}

/// **One chat turn over the `vike-mcp` tool table**: `client` is offered `tools`' roster with its instructions as
/// the system prompt, and each tool it calls runs through `tools`' router ([`vike_mcp::Server::call`]); a refusal
/// or failure is handed back in words, as an MCP client is handed an `isError` answer. A provider failure (an HTTP
/// error, the turn bound) is the reply's text, so a script the model handed a tool before it still reaches Apply.
///
/// ⚠ **Nothing here starts a run or writes a file** (the module doc): a call that would is answered
/// [`RUN_IS_PROPOSED`], [`BUILD_IS_PROPOSED`] or [`FILE_IS_PROPOSED`] and never reaches the router.
pub(crate) fn converse(
    client: &dyn LlmClient,
    tools: &mut vike_mcp::Server,
    prompt: &str,
) -> StudioChatReply {
    let system = tools.instructions();
    let offered = tools.tools();
    let titles: HashMap<&str, &str> = offered
        .iter()
        .filter_map(|tool| Some((tool["name"].as_str()?, tool["title"].as_str()?)))
        .collect();
    let specs: Vec<ToolSpec> = offered
        .iter()
        .map(|tool| ToolSpec {
            name: tool["name"].as_str().unwrap_or_default().to_string(),
            description: tool["description"].as_str().unwrap_or_default().to_string(),
            input_schema: tool["inputSchema"].clone(),
        })
        .collect();
    let (mut code, mut steps, mut run, mut build) = (String::new(), Vec::new(), None, false);
    let text = client
        .run(&system, prompt, &specs, &mut |call| {
            if let Some(script) = vike_mcp::Server::authored_rhai(&call.name, &call.input) {
                code = script.to_string();
            }
            if let Some(kind) = vike_mcp::Server::run_tool(&call.name) {
                let profile = call.input["profile"].as_str().unwrap_or_default().to_string();
                run = Some(StudioChatRun { kind, profile });
                return RUN_IS_PROPOSED.to_string();
            }
            if vike_mcp::Server::builds(&call.name, &call.input) {
                build = true;
                return BUILD_IS_PROPOSED.to_string();
            }
            if vike_mcp::Server::writes_a_file(&call.name) {
                return FILE_IS_PROPOSED.to_string();
            }
            let title = titles.get(call.name.as_str()).copied().unwrap_or(&call.name).to_string();
            if !steps.contains(&title) {
                steps.push(title);
            }
            tools.call(&call.name, &call.input).unwrap_or_else(|e| format!("tool error: {e}"))
        })
        .unwrap_or_else(|e| format!("Error: {e}"));
    StudioChatReply { text, code, steps, run, build }
}

/// The in-app chat: transcript + provider selector + the last reply, rendered by `StudioState::ui` (it needs the
/// picker's selected slice and the editor buffer, neither of which `StudioChatPane` itself owns).
pub struct StudioChatPane {
    pub input: String,
    /// (role, text) transcript rows — role is "user", "assistant" or [`NOTE`].
    pub(crate) history: Vec<(String, String)>,
    pub(crate) provider: Provider,
    pub last: Option<StudioChatReply>,
    pub(crate) running: bool,
    /// The caller-supplied provider keys (see [`StudioChatApiKeys`]) — the pane opens no store of its own.
    keys: StudioChatApiKeys,
    /// The model ids and the request timeout the next `send` uses — [`StudioChatConfig`]. The defaults
    /// until the composition root assigns the `preferences.ai_*` rows (`vike-desktop` does, right
    /// after it builds the Studio, as it seeds the Research host).
    pub settings: StudioChatConfig,
    /// Providers whose key was present at construction — the picker's "refresh is a one-shot
    /// maintenance walk" pattern, not a per-frame read.
    available: Vec<Provider>,
}

/// A KEYLESS pane: no provider is offered and Send stays disabled. The honest default for a
/// constructor that was handed nothing, and what the headless capture harness wants.
impl Default for StudioChatPane {
    fn default() -> Self {
        Self::new(StudioChatApiKeys::default())
    }
}

impl StudioChatPane {
    /// `keys` is resolved by the CALLER — see [`StudioChatApiKeys`] for where they come from and why the
    /// pane no longer opens the credential store itself.
    pub(crate) fn new(keys: StudioChatApiKeys) -> Self {
        let available = keys.providers();
        let provider = available.first().copied().unwrap_or_default();
        Self {
            input: String::new(),
            history: Vec::new(),
            provider,
            last: None,
            running: false,
            keys,
            settings: StudioChatConfig::default(),
            available,
        }
    }

    /// Providers the selector may offer (key present at construction time).
    pub(crate) fn available_providers(&self) -> &[Provider] {
        &self.available
    }

    /// The current provider has a usable key — gates the Send button alongside `!running`.
    pub(crate) fn has_key(&self) -> bool {
        self.available.contains(&self.provider)
    }

    /// Spawn the worker thread and return its receiver — no-op-shaped: the caller (`StudioState`)
    /// checks `!running && has_key()` before calling this, matching `start_run`'s `if self.running {
    /// return; }` guard at the call site rather than duplicating it here. Consumes `self.input` into
    /// the transcript as the user turn immediately (so it shows up in the panel before the worker
    /// replies).
    ///
    /// `context` is the Studio's ([`grounding_preamble`]). The tools are the `vike-mcp` table in this process
    /// ([`converse`]), dialling the backtest server at
    /// `backtest_address`, the datahub at `datahub_address` and `node` (the desktop's active backend, read-only while
    /// its trading switch is off) with `keys` (this PC's device key) through `hub_proxy` (`config.hub_proxy`, decision
    /// 0342; `None` dials directly), and shown by `role`, this PC's role on the backtest server when a check read one
    /// (`vike_mcp::Server::in_process`).
    pub(crate) fn send(
        &mut self,
        context: &str,
        backtest_address: String,
        datahub_address: String,
        node: Option<vike_mcp::InProcessNode>,
        keys: Option<HubKeys>,
        hub_proxy: Option<std::net::SocketAddr>,
        role: Option<Role>,
    ) -> Receiver<StudioChatOutcome> {
        let prompt = self.input.clone();
        self.history.push(("user".to_string(), prompt.clone()));
        self.input.clear();
        self.running = true;

        // The Studio's context before the request. The transcript keeps the raw user turn.
        let prompt = format!("{context}\n\n# Request\n{prompt}");

        let provider = self.provider;
        let key = self.keys.key(provider);
        // The model id and the request bound travel into the worker with the key: the settings are
        // read on THIS thread, so the worker holds values and not the pane.
        let model = self.settings.model(provider).to_string();
        let timeout = self.settings.timeout;

        // Same worker-thread spawn shape as the Run pipeline — routed through the shared
        // `vike_studio_core::spawn_outcome` so this `channel()` + `thread::spawn` + `send` wrapper
        // lives in exactly one place.
        vike_studio_core::spawn_outcome(move || match make_client(provider, key, model, timeout) {
            None => {
                let name = provider.credential_key();
                Err(format!("no {name} in the store; run `vike-trader secrets set {name}`"))
            }
            Some(client) => {
                let mut tools = vike_mcp::Server::in_process(
                    backtest_address,
                    datahub_address,
                    node,
                    keys,
                    role,
                )
                .with_hub_proxy(hub_proxy);
                Ok(converse(client.as_ref(), &mut tools, &prompt))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_ai::ToolCall;

    #[test]
    fn apply_overwrites_editor_source() {
        let mut source = "old".to_string();
        let reply = StudioChatReply { code: "new script".into(), ..Default::default() };
        apply_result(&mut source, &reply);
        assert_eq!(source, "new script");
    }

    #[test]
    fn provider_options_hide_absent_keys() {
        let mut vars = HashMap::new();
        vars.insert("ANTHROPIC_API_KEY".to_string(), "k".to_string());
        let options = StudioChatApiKeys::resolve(&vars).providers();
        assert!(options.contains(&Provider::Anthropic));
        assert!(!options.contains(&Provider::Cerebras)); // no CEREBRAS_API_KEY
    }

    /// The injection's whole point: an EMPTY map is a complete answer, and it is the one a pane
    /// that opens no store gets when the caller has nothing to give it.
    #[test]
    fn no_keys_means_no_providers_and_no_send() {
        let pane = StudioChatPane::default();
        assert!(pane.available_providers().is_empty());
        assert!(!pane.has_key());
        assert_eq!(StudioChatApiKeys::resolve(&HashMap::new()), StudioChatApiKeys::default());
    }

    /// A present-but-BLANK value counts as present — the pre-injection `contains_key` behaviour,
    /// pinned so a later "tidy-up" cannot silently change which providers the picker lists.
    #[test]
    fn a_blank_key_still_offers_the_provider() {
        let mut vars = HashMap::new();
        vars.insert("CEREBRAS_API_KEY".to_string(), String::new());
        assert_eq!(StudioChatApiKeys::resolve(&vars).providers(), vec![Provider::Cerebras]);
    }

    /// A key must never reach a log line or a panic message through the derived formatter.
    #[test]
    fn debug_redacts_the_keys() {
        let mut vars = HashMap::new();
        vars.insert("ANTHROPIC_API_KEY".to_string(), "sk-secret".to_string());
        let shown = format!("{:?}", StudioChatApiKeys::resolve(&vars));
        assert!(!shown.contains("sk-secret"), "the key itself must not render: {shown}");
        assert!(shown.contains("<set>") && shown.contains("<unset>"), "{shown}");
    }

    /// A pane handed no `preferences.ai_*` rows runs what it always ran: the two model ids and the
    /// 120-second request bound. The defaults are `Preferences::default()`'s, so there is exactly
    /// one place they are written — this pin is the values the owner's "no behaviour change" rests on.
    #[test]
    fn a_pane_with_no_rows_asks_for_the_models_and_timeout_it_always_did() {
        let pane = StudioChatPane::default();
        assert_eq!(pane.settings, StudioChatConfig::default());
        assert_eq!(pane.settings.model(Provider::Anthropic), "claude-opus-4-8");
        assert_eq!(pane.settings.model(Provider::Cerebras), "llama-3.3-70b");
        assert_eq!(pane.settings.timeout, Duration::from_secs(120));
    }

    /// The rows, once assigned, are what the next send names — each provider its OWN model id, and
    /// one timeout for both.
    #[test]
    fn each_provider_is_asked_for_its_own_configured_model() {
        let pane = StudioChatPane {
            settings: StudioChatConfig {
                anthropic_model: "claude-sonnet-4-5".into(),
                cerebras_model: "llama-3.1-8b".into(),
                timeout: Duration::from_secs(45),
            },
            ..StudioChatPane::default()
        };
        assert_eq!(pane.settings.model(Provider::Anthropic), "claude-sonnet-4-5");
        assert_eq!(pane.settings.model(Provider::Cerebras), "llama-3.1-8b");
        assert_eq!(pane.settings.timeout, Duration::from_secs(45));
    }

    #[test]
    fn summary_of_a_reply_is_its_text() {
        let ok: StudioChatOutcome = Ok(StudioChatReply {
            text: "Sharpe 1.25 over 7 trades".into(),
            code: "x".into(),
            ..Default::default()
        });
        assert_eq!(summary_of(&ok), "Sharpe 1.25 over 7 trades");
    }

    #[test]
    fn summary_of_error_includes_the_message() {
        let err: StudioChatOutcome = Err("no ANTHROPIC_API_KEY in the credential store".into());
        assert!(summary_of(&err).contains("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn diff_rows_marks_inserts_deletes_and_equals() {
        let rows = diff_rows("a\nb\nc\n", "a\nX\nc\n");
        assert_eq!(
            rows,
            vec![
                StudioChatDiffRow { kind: StudioChatDiffKind::Equal, text: "a".into() },
                StudioChatDiffRow { kind: StudioChatDiffKind::Delete, text: "b".into() },
                StudioChatDiffRow { kind: StudioChatDiffKind::Insert, text: "X".into() },
                StudioChatDiffRow { kind: StudioChatDiffKind::Equal, text: "c".into() },
            ]
        );
    }

    #[test]
    fn diff_rows_all_equal_when_identical() {
        let rows = diff_rows("one\ntwo\n", "one\ntwo\n");
        assert!(rows.iter().all(|r| r.kind == StudioChatDiffKind::Equal));
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn diff_rows_from_empty_buffer_is_all_inserts() {
        let rows = diff_rows("", "fn on_bar() {}\n");
        assert!(rows.iter().all(|r| r.kind == StudioChatDiffKind::Insert));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "fn on_bar() {}");
    }

    #[test]
    fn grounding_preamble_names_the_slice() {
        let code = "fn on_bar(strategy) {}";
        let g = grounding_preamble("binance", "BTCUSDT", "1m", "trend/x.rhai", code);
        assert!(g.contains("BTCUSDT") && g.contains("binance") && g.contains("1m"), "{g}");
        assert!(g.contains("trend/x.rhai") && g.contains(code), "the editor's code: {g}");
        assert!(g.contains("only PROPOSE"), "the model is told it proposes: {g}");
        let unsaved = grounding_preamble("binance", "BTCUSDT", "1m", "", "");
        assert!(unsaved.contains("a strategy not saved yet"), "{unsaved}");
    }

    /// A model stand-in: records what it was offered, calls each scripted tool, then answers `done`.
    struct Scripted {
        calls: Vec<(&'static str, serde_json::Value)>,
        offered: std::cell::RefCell<(String, Vec<String>, Vec<String>)>,
    }

    impl LlmClient for Scripted {
        fn run(
            &self,
            system: &str,
            _user: &str,
            tools: &[ToolSpec],
            dispatch: &mut dyn FnMut(ToolCall) -> String,
        ) -> Result<String, vike_ai::LlmError> {
            let names = tools.iter().map(|t| t.name.clone()).collect();
            let answers = self
                .calls
                .iter()
                .map(|(name, input)| {
                    let call = ToolCall {
                        id: String::new(),
                        name: name.to_string(),
                        input: input.clone(),
                    };
                    dispatch(call)
                })
                .collect();
            *self.offered.borrow_mut() = (system.to_string(), names, answers);
            Ok("done".to_string())
        }
    }

    /// **The chat runs the `vike-mcp` tool table by the caller's role**: a `backtester`'s chat is offered that
    /// table's research tools and its instructions, never a node command, an `admin`'s the trading tools too; a
    /// check or an order goes through its router (a check no server answers is a tool error, an order is refused
    /// by role), and the Rhai it handed a tool is what Apply writes, a `.rs` file's text never.
    ///
    /// **And it only proposes**: a save and a run never reach the router. Port 1 refuses every dial, so a call
    /// that was sent answers a tool error; the save and the two runs answer the proposal's words instead, the
    /// last run asked for is the reply's proposed run, a Build (the tool, or a `.rs` check) is a proposed build,
    /// and the steps list only what ran, each once.
    #[test]
    fn the_chat_runs_the_mcp_tool_table_and_keeps_the_rhai_it_handed_a_tool() {
        let rhai = "fn on_bar(strategy) {}";
        let client = Scripted {
            calls: vec![
                ("validate_strategy", serde_json::json!({ "script": rhai })),
                (
                    "save_strategy_file",
                    serde_json::json!({ "strategy": "x.rs", "text": "pub fn x() {}" }),
                ),
                ("submit_order", serde_json::json!({})),
                ("run_backtest", serde_json::json!({ "profile": "[data]", "background": true })),
                ("run_walk_forward", serde_json::json!({ "profile": "[walkforward]" })),
                ("validate_strategy", serde_json::json!({ "script": rhai })),
                ("build_strategy_file", serde_json::json!({ "strategy": "x.rs", "text": "" })),
                ("validate_strategy", serde_json::json!({ "strategy": "x.rs", "script": "" })),
            ],
            offered: Default::default(),
        };
        // Port 1: nothing binds it, so every dial is refused at once.
        let session = |role| {
            vike_mcp::Server::in_process(
                "127.0.0.1:1".into(),
                "127.0.0.1:1".into(),
                Some(vike_mcp::InProcessNode { address: "127.0.0.1:1".into(), trading: true }),
                None,
                Some(role),
            )
        };
        let admin: Vec<_> =
            session(Role::Admin).tools().into_iter().map(|t| t["name"].clone()).collect();
        for tool in ["submit_order", "node_snapshot", "delete_series"] {
            assert!(
                admin.iter().any(|t| t == tool),
                "an admin's chat is offered {tool}: {admin:?}"
            );
        }
        let mut tools = session(Role::Backtester);
        let instructions = tools.instructions();
        let reply = converse(&client, &mut tools, "write me a strategy");
        let run = StudioChatRun {
            kind: vike_mcp::InProcessRun::WalkForward,
            profile: "[walkforward]".into(),
        };
        let steps = vec!["Check a strategy".to_string(), "submit_order".to_string()];
        let expected = StudioChatReply {
            text: "done".into(),
            code: rhai.into(),
            steps,
            run: Some(run),
            build: true,
        };
        assert_eq!(reply, expected);
        let (system, offered, answers) = client.offered.into_inner();
        assert_eq!(system, instructions);
        for tool in ["validate_strategy", "save_strategy_file", "run_backtest", "list_templates"] {
            assert!(offered.iter().any(|t| t == tool), "{tool} offered: {offered:?}");
        }
        for tool in ["submit_order", "node_snapshot", "set_setting", "delete_series"] {
            assert!(!offered.iter().any(|t| t == tool), "{tool} withheld: {offered:?}");
        }
        assert!(answers[0].starts_with("tool error: "), "no server checks it: {}", answers[0]);
        assert_eq!(answers[1], FILE_IS_PROPOSED, "a save is not sent");
        assert_eq!(answers[3], RUN_IS_PROPOSED, "a run as a job is not sent");
        assert_eq!(answers[4], RUN_IS_PROPOSED, "a walk-forward is not sent");
        assert_eq!(answers[6], BUILD_IS_PROPOSED, "a Build is not sent");
        assert_eq!(answers[7], BUILD_IS_PROPOSED, "nor a .rs check, which is a Build");
        assert!(
            answers[2].starts_with("tool error: ") && answers[2].contains("the role `backtester`"),
            "{}",
            answers[2]
        );
    }
}
