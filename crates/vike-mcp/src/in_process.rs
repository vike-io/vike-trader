//! **The tool table in THIS process**: the door a chat that drives a model on the user's own key goes through, the
//! desktop Studio's AI chat (`crates/vike-studio/src/panes/chat/mod.rs`'s `converse`). The research-cloud plan's
//! (ц), the owner's "yes" of 2026-12-09: ONE set of AI tools. The chat is offered what Claude is offered (this
//! roster's names, descriptions and `inputSchema`s, and this server's `instructions` as its system prompt), and every
//! call goes through the one router, [`Server::call_tool`]: the scope gate, the preview gate, the tool's own words.
//! What the chat had of its own (`vike-ai`'s Rhai prompt, its `submit_strategy` and `record_learning` tools and the
//! trial ledger on the PC) is deleted: every backtest it runs is a run the backtest server saves under the caller's
//! runs root (`crates/vike-backtesthub/src/backtesthub_server/saved_run.rs`'s module doc), so the attempts are
//! counted there.
//!
//! ⚠ **Every session it builds holds exactly the caller's role** (the owner's ruling of 2026-12-10), judged by the
//! one command table (`crates/vike-hub-protocol/src/access.rs`'s `role_may`, through [`ToolAccess::of_role`]): an
//! `admin`'s chat is shown every tool an `admin` may send, orders, node commands and `delete_series` included, and a
//! `backtester`'s (a cloud user's) the checks, the runs, the strategy files and the data catalog. With no role read
//! yet nothing is withheld by role: each hub judges the call by the key's role, as for the stdio server. It dials
//! the node the desktop dials (its active backend's address) with the same device key, both halves, so the node's
//! access list decides what reaches it, as for every door (`crates/vike-client/src/hubkeys.rs`'s module doc); with
//! no backend connected a node command answers `dial.node.unset`. A person types each message, so the session is
//! ATTENDED: a write passes the preview gate (a `preview_token`, then `confirm: true`) and `set_setting` is never
//! the `--unattended` refusal. It keeps no agent transcript.
//!
//! ⚠ **The desktop's one trading switch is checked ONCE, here** (the owner's ruling of 2026-12-10): with
//! [`InProcessNode::trading`] off the session is READ-ONLY on the node. Every tool that would open the node's write
//! link (`crate::is_node_write`) is withheld, and a call to one answers that trading is switched off in the
//! desktop; the strategy-file save and the series deletion are no node command and stay the role's. On, the chat
//! trades as the desktop's buttons do.
//!
//! **The second door here is a door's session, [`Server::for_user`]** (the cloud plan's row 10.2): the server a door
//! that serves MCP over HTTP builds for each session it opens (`vike-accesshub`, row 10.1), driven through
//! [`crate::serve`] over a pipe. It takes NO node address, so "no trading" holds by three locks rather than a
//! refusal: no trading tool is in its `user` ring's list (`crate::scope::Profile::User`), the session has nothing
//! to dial for one, and the door's key enters no tradehub. It keeps no agent transcript, and its runs are jobs it
//! polls, so a dropped client or a restarted door kills no run.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use serde_json::Value;
use vike_client::hubkeys::HubKeyring;
use vike_client::verbs;
use vike_hub_protocol::access::Role;
use vike_hub_protocol::auth::HubKeys;
use vike_model::orders::client_id::OrderClientIdSource;

use super::Server;
use super::instructions::instructions;
use super::preview::PreviewTokens;
use super::resources::render;
use super::rmcp_wire::EOF_DEADLINE;
use super::scope::{Profile, ToolAccess};

/// The node a chat in this process dials, as its desktop dials it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InProcessNode {
    /// The node's address: the desktop's active backend.
    pub address: String,
    /// The desktop's one trading switch, `flags.tradehub_control` in this PC's settings: off, the session opens
    /// no write link to the node (the module doc).
    pub trading: bool,
}

/// The kind of run a run tool of this roster starts on the backtest server ([`Server::run_tool`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InProcessRun {
    /// `run_backtest`: one backtest.
    Backtest,
    /// `run_sweep`: a parameter search.
    Sweep,
    /// `run_walk_forward`: a walk-forward.
    WalkForward,
}

impl Server {
    /// A session for a chat in this process: the backtest server at `backtest_addr`, the datahub at
    /// `datahub_addr` and `node`, each dialled with `keys` (this PC's device key), and the caller's `role` on the
    /// backtest server when a check read one: the one role its tools are shown by (the module doc).
    pub fn in_process(
        backtest_addr: String,
        datahub_addr: String,
        node: Option<InProcessNode>,
        keys: Option<HubKeys>,
        role: Option<Role>,
    ) -> Server {
        let device = keys.as_ref().and_then(HubKeys::device).cloned();
        // No node: nothing to withhold, a node command answers `dial.node.unset`.
        let trading = node.as_ref().is_none_or(|node| node.trading);
        Server {
            datahub_addr,
            backtest_addr,
            node_addr: node.map(|node| node.address),
            // Direct until the desktop names its proxy ([`Server::with_hub_proxy`]).
            hub_proxy: None,
            control: None,
            observe: None,
            caps: verbs::GuardrailCapabilities::default(),
            ack_wait: Duration::from_millis(u64::from(
                vike_config::config::DEFAULT_NODE_ACK_WAIT_MS,
            )),
            keys: HubKeyring::of_device(device, None),
            order_client_ids: verbs::order_client_id_minter(OrderClientIdSource::Mcp),
            pending: PreviewTokens::default(),
            last_backtest: None,
            access: ToolAccess::of_role(Profile::Full, Vec::new(), role.as_slice(), trading),
            trace: None,
            datahub_keys: keys,
            unattended: false,
            eof_deadline: EOF_DEADLINE,
        }
    }

    /// A door's session (the module doc): the backtest server at `backtest_addr` and the datahub at `datahub_addr`,
    /// each dialled with `keys` (the door's own), under the `user` ring and the role `backtester`. No node, no node
    /// key, no transcript.
    pub fn for_user(backtest_addr: String, datahub_addr: String, keys: HubKeys) -> Server {
        Server {
            datahub_addr,
            backtest_addr,
            node_addr: None,
            // A door runs beside its hubs and dials them directly.
            hub_proxy: None,
            control: None,
            observe: None,
            caps: verbs::GuardrailCapabilities::default(),
            ack_wait: Duration::from_millis(u64::from(
                vike_config::config::DEFAULT_NODE_ACK_WAIT_MS,
            )),
            keys: HubKeyring::of_device(None, None),
            order_client_ids: verbs::order_client_id_minter(OrderClientIdSource::Mcp),
            pending: PreviewTokens::default(),
            last_backtest: None,
            access: ToolAccess::of_role(Profile::User, Vec::new(), &[Role::Backtester], false),
            trace: None,
            datahub_keys: Some(keys),
            unattended: false,
            eof_deadline: EOF_DEADLINE,
        }
    }

    /// This session issuing its previews into `tokens` and confirming from them: what a door gives every session
    /// of ONE user, so a preview in one is confirmed in the next ([`PreviewTokens`]).
    #[must_use]
    pub fn sharing_previews(mut self, tokens: PreviewTokens) -> Server {
        self.pending = tokens;
        self
    }

    /// This session dialling every hub through `hub_proxy`, its PC's `config.hub_proxy` row (decision 0342): the
    /// datahub and backtesthub dials, and the node's through the keyring, so the two carry the one row.
    #[must_use]
    pub fn with_hub_proxy(mut self, hub_proxy: Option<std::net::SocketAddr>) -> Server {
        self.hub_proxy = hub_proxy;
        self.keys = self.keys.with_hub_proxy(hub_proxy);
        self
    }

    /// The tools this session serves, each as `tools/list` advertises it.
    pub fn tools(&self) -> Vec<Value> {
        match self.access.advertised() {
            Value::Array(tools) => tools,
            _ => Vec::new(),
        }
    }

    /// The `instructions` an MCP client is handed at `initialize`, scoped to this session's tools: the chat's
    /// system prompt.
    pub fn instructions(&self) -> String {
        instructions(&self.access)
    }

    /// The Rhai strategy text a call of tool `name` with `args` hands the backtest server: `validate_strategy`'s
    /// `script` and `save_strategy_file`'s `text`, unless its `strategy` names a `.rs` file (a Rust text is no Rhai):
    /// what the Studio chat's Apply writes to its editor. The names are this roster's own, so a rename is an edit
    /// here, beside the table (`authored_rhai_reads_tools_of_this_table` holds the two together).
    #[must_use]
    pub fn authored_rhai<'a>(name: &str, args: &'a Value) -> Option<&'a str> {
        let text = match name {
            "validate_strategy" => "script",
            "save_strategy_file" => "text",
            _ => return None,
        };
        let rust = args["strategy"].as_str().is_some_and(|file| file.ends_with(".rs"));
        args[text].as_str().filter(|_| !rust)
    }

    /// The kind of run the tool `name` is for (it starts one, in the foreground or as a job, or prices one):
    /// `None` for every other tool. What a chat that only proposes (the Studio's:
    /// `crates/vike-studio/src/panes/chat/mod.rs`'s `converse`) leaves to its user's click. The names are this
    /// roster's own, as [`Server::authored_rhai`]'s
    /// (`the_calls_a_proposing_chat_holds_back_are_tools_of_this_table` holds them to the table).
    #[must_use]
    pub fn run_tool(name: &str) -> Option<InProcessRun> {
        match name {
            "run_backtest" => Some(InProcessRun::Backtest),
            "run_sweep" => Some(InProcessRun::Sweep),
            "run_walk_forward" => Some(InProcessRun::WalkForward),
            _ => None,
        }
    }

    /// Whether a call of tool `name` with `args` BUILDS a Rust strategy file on the backtest server, which a
    /// server with a tariff charges in units: `build_strategy_file`, and `validate_strategy` of a `.rs` file (a
    /// `.rs` check is a Build). A Rhai check builds nothing. Held back by a chat that only proposes, as a run is.
    #[must_use]
    pub fn builds(name: &str, args: &Value) -> bool {
        let rust = args["strategy"].as_str().is_some_and(|file| file.ends_with(".rs"));
        name == "build_strategy_file" || (name == "validate_strategy" && rust)
    }

    /// Whether a call of tool `name` writes or deletes a FILE the backtest server holds (a strategy file, a file
    /// of the user's home there): the other half of what a chat that only proposes leaves to its user.
    #[must_use]
    pub fn writes_a_file(name: &str) -> bool {
        matches!(name, "save_strategy_file" | "save_home_file" | "delete_home_file")
    }

    /// Run one tool: `Ok` is the text a `tools/call` answer carries, `Err` the words of an `isError` one (a refusal,
    /// a failure, or a tool that panicked, as `tools/call` answers it).
    pub fn call(&mut self, name: &str, args: &Value) -> Result<String, String> {
        match catch_unwind(AssertUnwindSafe(|| self.call_tool(name, args))) {
            Ok(Ok(answer)) => Ok(render(&answer)),
            Ok(Err(e)) => Err(e.message),
            // not-a-refusal: a tool that panicked is a bug, worded as `tools/call` words it
            Err(_) => Err(format!("tool panicked: {name}")),
        }
    }
}
