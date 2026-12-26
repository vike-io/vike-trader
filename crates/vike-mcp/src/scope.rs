//! The `--profile` scoping rings and the one `ToolAccess` value the roster and the router share.

use serde_json::{Value, json};
use vike_hub_protocol::access::{Hub, Role};

use super::tool_schemas::{Row, roster};
#[cfg(doc)]
use super::{Server, config::parse_config, tool_schemas::tools_spec};
use super::{is_node_write, is_write_tool};

/// The scoping RINGS. `full` ⊃ `read-only` ⊃ `offline`, and `full` ⊃ `user` beside them; each inner ring is a
/// PREDICATE over data this file already had rather than a roster somebody typed — the module doc argues both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    /// Every tool this server implements. The default, so an absent `--profile` is byte-identical
    /// to the surface that shipped before the flag existed.
    Full,
    /// Everything except the mandatory-preview write tools — `!`[`is_write_tool`], so the ring
    /// cannot drift from the roster the gate itself routes on — and a tool whose row declares it needs
    /// a role above `reader` on its daemon (`Row::needs_control`: the Build), which a device a read-only
    /// session is meant for could not use.
    ReadOnly,
    /// Only the tools that declare they open no socket (`annotations.openWorldHint == false`): the
    /// offline authoring set. A tool declaring nothing is WITHHELD, because the promise of this
    /// ring is negative and a missing declaration is not evidence for it. A tool that declares it
    /// answers without its node (`Row::offline_too`) is served too, reads no node here, and is
    /// advertised with `openWorldHint: false`, so the promise holds.
    Offline,
    /// The research surface a person reaches through a door (the cloud plan's row 10.2; the owner's four modes of
    /// 2026-12-09): every tool the role `backtester` may send (`Row::admits_role`) and that sends nothing to the
    /// tradehub (`Row::reaches`). No order, no node read, no node at all: the trading tools are ABSENT, not
    /// refused, and `decode_order_id` decodes from the id alone. Its runs are jobs the session polls
    /// (`crate::backtest_tools`' `tool_run`), and its `instructions` are its own (`crate::instructions`).
    /// Not nested in `read-only`: it saves and builds strategy files, which that ring withholds.
    User,
}

/// The spelling of each ring, and the ONLY place a profile name is parsed or printed.
///
/// An array rather than a `match` in three places: the parse, the usage message and the refusal all
/// read it, so an added ring cannot reach one of them and miss another.
const PROFILES: [(&str, Profile); 4] = [
    ("full", Profile::Full),
    ("read-only", Profile::ReadOnly),
    ("offline", Profile::Offline),
    ("user", Profile::User),
];

impl Profile {
    /// Parse a `--profile` value.
    ///
    /// ⚠ **An unknown name is an ERROR and never a fallback.** A `_ => Full` arm would mean a typo
    /// in an MCP client's launch config silently serves the order-write tools to an agent the
    /// operator believed was scoped down — the exact failure a scoping feature exists to prevent.
    pub(super) fn parse(name: &str) -> Result<Self, String> {
        PROFILES.iter().find(|(n, _)| *n == name).map(|(_, p)| *p).ok_or_else(|| {
            format!("unknown --profile {name:?} — valid profiles: {}", profile_names().join(", "))
        })
    }

    /// The wire/CLI spelling.
    fn as_str(self) -> &'static str {
        PROFILES.iter().find(|(_, p)| *p == self).map(|(n, _)| *n).unwrap_or("full")
    }

    /// Does this ring admit the tool this roster row describes?
    fn admits_row(self, row: &Row) -> bool {
        let tool = &row.spec;
        match self {
            Profile::Full => true,
            Profile::ReadOnly => {
                !is_write_tool(tool["name"].as_str().unwrap_or_default()) && !row.needs_control
            }
            Profile::Offline => {
                tool["annotations"]["openWorldHint"] == json!(false) || row.offline_too
            }
            Profile::User => row.admits_role(Role::Backtester) && !row.reaches(Hub::Tradehub),
        }
    }
}

/// Every profile name, in declaration order — for the parse error and the usage text, which must
/// name the same set the parser accepts.
pub(super) fn profile_names() -> Vec<&'static str> {
    PROFILES.iter().map(|(n, _)| *n).collect()
}

/// WHICH tools this server serves — the one value `tools/list`, `tools/call`, `resources/list` and
/// `resources/read` all consult.
///
/// ⚠ **`allowed` and `withheld` are complements produced by ONE pass** over [`tools_spec`]. That is
/// the whole design: an advertised roster and a routing gate computed separately are two lists that
/// can disagree, and a tool that is advertised but refused — or worse, withheld but routed — is
/// precisely the bug a scoping feature must not ship with.
#[derive(Debug, Clone)]
pub(crate) struct ToolAccess {
    profile: Profile,
    /// The roles the session holds (decision 0288's amendment of 2026-12-10): a tool whose hub commands any of them
    /// may not send is withheld, by THE command table (`Row::admits_role`). Empty (the local server, whose role is
    /// the hubs' to judge per call) withholds nothing by role; the in-process chat holds the caller's own
    /// (`crate::in_process`).
    roles: Vec<Role>,
    /// Whether the node's write link is served: `false` only for a desktop chat whose desktop has trading switched
    /// off (`crate::in_process`), which withholds every `is_node_write` tool.
    trading: bool,
    /// The `--deny-tool` names, each already validated against the served roster.
    denied: Vec<String>,
    /// Served ∧ admitted.
    allowed: Vec<String>,
    /// Served ∧ NOT admitted — the complement, from the same pass.
    withheld: Vec<String>,
}

impl ToolAccess {
    /// Resolve a profile plus a deny list into the served/withheld split.
    ///
    /// A `denied` name this server does not serve is the CALLER's problem to reject (see
    /// [`parse_config`]): a silently-ignored `--deny-tool` is an operator believing a tool is gone.
    pub(crate) fn new(profile: Profile, denied: Vec<String>) -> Self {
        Self::of_role(profile, denied, &[], true)
    }

    /// [`ToolAccess::new`] for a session that holds `roles`: the same ONE pass, a tool any of them may not send
    /// withheld beside the profile's and the deny list's, and with `trading` off every tool that would open the
    /// node's write link too.
    pub(crate) fn of_role(
        profile: Profile,
        denied: Vec<String>,
        roles: &[Role],
        trading: bool,
    ) -> Self {
        let (mut allowed, mut withheld) = (Vec::new(), Vec::new());
        for row in roster() {
            let name = row.spec["name"].as_str().unwrap_or_default().to_string();
            let by_role = roles.iter().all(|role| row.admits_role(*role));
            let by_trading = trading || !is_node_write(&name);
            if profile.admits_row(&row) && by_role && by_trading && !denied.contains(&name) {
                allowed.push(name);
            } else {
                withheld.push(name);
            }
        }
        Self { profile, roles: roles.to_vec(), trading, denied, allowed, withheld }
    }

    /// The unrestricted access — the default, and what every test that predates the flag means by
    /// "a server".
    pub(crate) fn full() -> Self {
        Self::new(Profile::Full, Vec::new())
    }

    /// The profile's name, for a refusal message and for the transcript record.
    pub(crate) fn profile_name(&self) -> &'static str {
        self.profile.as_str()
    }

    /// Does this server serve `name`?
    ///
    /// A name this server does not implement at all is admitted here so that [`Server::call_tool`]'s
    /// own `unknown tool` arm answers it: telling an agent that a nonexistent tool is "withheld by
    /// the profile" would be a lie, and one that sends it looking for a flag to set.
    pub(crate) fn admits(&self, name: &str) -> bool {
        !self.withheld.iter().any(|t| t == name)
    }

    /// The `tools/list` payload for this access — [`tools_spec`] filtered by the SAME set
    /// [`ToolAccess::admits`] reads. Under `offline` a `Row::offline_too` tool says
    /// `openWorldHint: false`, because here it reads no node ([`ToolAccess::reads_no_node`]).
    pub(super) fn advertised(&self) -> Value {
        let tools: Vec<Value> = roster()
            .into_iter()
            .filter(|row| self.admits(row.spec["name"].as_str().unwrap_or_default()))
            .map(|row| {
                let mut spec = row.spec;
                if row.offline_too && self.reads_no_node() {
                    spec["annotations"]["openWorldHint"] = json!(false);
                }
                spec
            })
            .collect();
        Value::Array(tools)
    }

    /// Whether a `Row::offline_too` tool reads no node in this session: the `offline` ring's promise, and the `user`
    /// ring's, which has no node at all.
    pub(crate) fn reads_no_node(&self) -> bool {
        matches!(self.profile, Profile::Offline | Profile::User)
    }

    /// Whether this is the `user` ring ([`Profile::User`]): its runs are polled jobs, its prompts and
    /// `instructions` name no node.
    pub(crate) fn is_user(&self) -> bool {
        self.profile == Profile::User
    }

    /// Why `name` is not available, and what to do about it.
    ///
    /// It names the profile, the tools that ARE served, and the fact that this server cannot widen
    /// its own scope — an agent that reads "not available" without the last clause otherwise spends
    /// its next three turns hunting for the tool that turns it on.
    pub(super) fn refusal(&self, name: &str) -> String {
        // No operator's restart to point at: the person behind a door cannot widen it, and no tool here trades.
        if self.is_user() {
            return format!(
                "tool `{name}` is not served: this is the research surface, which reaches no node and trades \
                 nothing. Tools served in this session: {}.",
                self.allowed.join(", ")
            );
        }
        let by_deny = self.denied.iter().any(|t| t == name);
        let by_role = self.roles.iter().find(|role| {
            roster().iter().any(|row| row.spec["name"] == name && !row.admits_role(**role))
        });
        let cause = if by_deny {
            format!("it was withheld by `--deny-tool {name}`")
        } else if let Some(role) = by_role {
            format!("the role `{role}` this session holds may not send its commands")
        } else if !self.trading && is_node_write(name) {
            // Not the operator's restart below: the switch is the desktop's, and the chat holds no write link.
            return format!(
                "tool `{name}` is not available: trading is switched off in the desktop \
                 (`flags.tradehub_control` is off in this PC's settings), so this chat reads the node and sends \
                 it nothing. Tools served in this session: {}.",
                self.allowed.join(", ")
            );
        } else {
            format!("this server is running under the `{}` tool profile", self.profile_name())
        };
        format!(
            "tool `{name}` is not available: {cause}. Tools served in this session: {}. Only the \
             OPERATOR can widen this, by restarting the server with `--profile full` (and without \
             that `--deny-tool`) in the MCP client's launch command — this server cannot widen its \
             own scope, and asking again will not change the answer.",
            self.allowed.join(", ")
        )
    }
}
