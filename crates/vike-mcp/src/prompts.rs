//! The MCP prompts: the agent skills, one prompt each. A prompt's name, description and text are its skill's
//! (`skills/<name>/SKILL.md`, rendered by `scripts/gen_skills.sh`), embedded at build time, so the procedure a
//! client's prompt menu hands over and the one `npx skills add` installs are ONE text and cannot drift apart. A
//! skill takes no arguments, so neither does its prompt.
//!
//! ⚠ **Scoped by the session's tool access, never filtered, save under `user`.** A prompt executes nothing, and a
//! sheet that VANISHES teaches an agent less than one that says what is missing. So every skill is listed under every
//! operator profile, and a skill declaring a tool this session does not serve (its `metadata.tools`) opens with
//! [`banner`], at the TOP, before the steps that name the tool: an agent reads that it cannot act before planning to.
//! The `user` ring is the exception ([`serves`]): it has no node and no operator's command line, so a sheet walking
//! either is not its procedure, and it is neither listed nor rendered there.

use serde_json::{Value, json};

use super::scope::ToolAccess;

/// Every skill page `skills/` ships, in its directory order. ⚠ A new skill directory is one line here:
/// `every_skill_is_served_as_a_prompt` holds this list equal to the directory.
const SKILLS: [&str; 15] = [
    include_str!("../../../skills/arm-a-venue/SKILL.md"),
    include_str!("../../../skills/arm-the-dead-man-switches/SKILL.md"),
    include_str!("../../../skills/connect-to-a-node/SKILL.md"),
    include_str!("../../../skills/get-market-data/SKILL.md"),
    include_str!("../../../skills/manage-the-credential-store/SKILL.md"),
    include_str!("../../../skills/read-a-backtest-report/SKILL.md"),
    include_str!("../../../skills/record-and-replay-a-session/SKILL.md"),
    include_str!("../../../skills/run-a-backtest/SKILL.md"),
    include_str!("../../../skills/run-a-backtest-locally/SKILL.md"),
    include_str!("../../../skills/stop-liquidate-restart/SKILL.md"),
    include_str!("../../../skills/sweep-and-walk-forward/SKILL.md"),
    include_str!("../../../skills/trade-on-a-node/SKILL.md"),
    include_str!("../../../skills/triage-a-stuck-order/SKILL.md"),
    include_str!("../../../skills/write-a-rhai-strategy/SKILL.md"),
    include_str!("../../../skills/write-a-rust-strategy/SKILL.md"),
];

/// One skill page read: its frontmatter's `name`, `description` and `metadata.tools`, and the procedure after it.
pub(super) struct Skill {
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) tools: Vec<&'static str>,
    pub(super) body: &'static str,
}

/// A skill page split at its frontmatter (the lines between the opening `---` and the next), each field a one-line
/// `key: value` as `crates/vike-mcp/src/tests/manifest_and_skills.rs`'s `every_skill_names_only_tools_this_server_serves`
/// holds them. `None` for a page without one. Line ends may be `\r\n` (a Windows checkout).
fn skill(page: &'static str) -> Option<Skill> {
    let mut front = Vec::new();
    let mut read = 0;
    for (n, line) in page.split_inclusive('\n').enumerate() {
        read += line.len();
        match (n, line.trim_end()) {
            (0, "---") => {}
            (0, _) => return None,
            (_, "---") => {
                let field = |key: &str| {
                    front.iter().copied().find_map(|l: &'static str| {
                        Some(l.trim_start().strip_prefix(key)?.strip_prefix(':')?.trim())
                    })
                };
                return Some(Skill {
                    name: field("name")?,
                    description: field("description")?,
                    tools: field("tools")
                        .unwrap_or_default()
                        .trim_matches('"')
                        .split_whitespace()
                        .collect(),
                    body: page[read..].trim_start(),
                });
            }
            (_, field) => front.push(field),
        }
    }
    None
}

/// Every skill, read.
pub(super) fn skills() -> impl Iterator<Item = Skill> {
    SKILLS.into_iter().filter_map(skill)
}

/// Whether `access` serves `skill` at all: every operator profile serves every skill, and the `user` ring only one
/// that calls tools, each of which it serves. A tool-less skill is an operator's command-line procedure (the store,
/// a local engine) and one calling a tool `user` lacks walks a node.
fn serves(access: &ToolAccess, skill: &Skill) -> bool {
    !access.is_user() || (!skill.tools.is_empty() && skill.tools.iter().all(|t| access.admits(t)))
}

/// The `prompts/list` payload as `access` serves it: each skill's name and description.
pub(super) fn prompts_spec_for(access: &ToolAccess) -> Value {
    let prompts: Vec<Value> = skills()
        .filter(|s| serves(access, s))
        .map(|s| json!({ "name": s.name, "description": s.description }))
        .collect();
    Value::Array(prompts)
}

/// The `description` a `prompts/get` echoes back: the listed one, by construction.
pub(super) fn prompt_description(name: &str) -> Value {
    skills().find(|s| s.name == name).map_or(Value::Null, |s| json!(s.description))
}

/// The line a prompt opens with when this session does not serve every tool its skill calls: which ones, and that
/// only the operator can change it (an agent told only "not available" spends its next turns hunting for a switch).
fn banner(absent: &[&str]) -> String {
    format!(
        "⚠ THIS SESSION DOES NOT SERVE {}: `tools/list` omits them and a call is refused, saying why (the server's \
         tool profile, a `--deny-tool`, or the role this device holds). Only the OPERATOR can change that, so where \
         a step below calls one, READ and REPORT instead, and say plainly what a human would have to run.",
        absent.iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", ")
    )
}

/// One prompt's text: its skill's procedure, under [`banner`] when this session lacks a tool the skill calls. PURE:
/// a prompt describes a flow, it runs none.
pub(crate) fn render_prompt(name: &str, access: &ToolAccess) -> Result<String, String> {
    // Test-only, pinning the `prompts/get` guard (`vike://__test_panic` on the resource side); never listed.
    #[cfg(test)]
    if name == "__test_panic" {
        panic!("kaboom");
    }
    let Some(skill) = skills().find(|s| s.name == name && serves(access, s)) else {
        // not-a-refusal: a name prompts/list never served is the CLIENT's protocol error (-32602)
        return Err(format!(
            "unknown prompt: {name:?} — call prompts/list for what this server serves"
        ));
    };
    let absent: Vec<&str> = skill.tools.iter().copied().filter(|t| !access.admits(t)).collect();
    Ok(if absent.is_empty() {
        skill.body.to_string()
    } else {
        format!("{}\n\n{}", banner(&absent), skill.body)
    })
}
