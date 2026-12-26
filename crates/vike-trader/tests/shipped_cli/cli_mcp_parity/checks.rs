//! The checks: the same operations, the same fields and the same refusals on both doors.

use super::*;

// ---- the checks -----------------------------------------------------------------------------------

#[test]
fn every_operation_is_on_both_doors_or_declared_on_one() {
    let (cli, mcp) = (cli_surface(), mcp_surface());
    let mut findings = Vec::new();

    for tool in mcp.keys() {
        let operation = OPERATIONS.iter().any(|o| o.tool == tool);
        let only = MCP_ONLY_TOOLS.iter().any(|(t, _)| t == tool);
        if operation == only {
            findings.push(format!(
                "MCP tool `{tool}`: {}",
                if only {
                    "an operation AND declared MCP-only"
                } else {
                    "no operation and not declared MCP-only"
                }
            ));
        }
    }
    for (command, args) in &cli {
        let group =
            args.is_empty() && cli.keys().any(|other| other.starts_with(&format!("{command} ")));
        if command.is_empty() || group {
            continue;
        }
        let homes = [
            OPERATIONS.iter().any(|o| o.command == command),
            CLI_ONLY_COMMANDS.iter().any(|(c, _)| c == command),
            CLI_ONLY_SCOPES.iter().any(|(scope, _)| under(command, scope)),
        ];
        if homes.iter().filter(|home| **home).count() != 1 {
            findings.push(format!(
                "`vike-trader {command}` must be exactly one of: an operation, a CLI-only command, under a \
                 CLI-only scope (it is {homes:?})"
            ));
        }
    }
    // A declaration that names nothing is stale.
    for operation in OPERATIONS {
        if !cli.contains_key(operation.command) {
            findings.push(format!(
                "operation `{}`: no `vike-trader {}`",
                operation.tool, operation.command
            ));
        }
        if !mcp.contains_key(operation.tool) {
            findings.push(format!("operation `{}`: no such MCP tool", operation.tool));
        }
    }
    for (tool, _) in MCP_ONLY_TOOLS {
        if !mcp.contains_key(*tool) {
            findings.push(format!("MCP_ONLY_TOOLS names `{tool}`, which MCP does not serve"));
        }
    }
    for (command, _) in CLI_ONLY_COMMANDS {
        if !cli.contains_key(*command) {
            findings.push(format!(
                "CLI_ONLY_COMMANDS names `vike-trader {command}`, which does not exist"
            ));
        }
    }
    for (scope, _) in CLI_ONLY_SCOPES {
        if !cli.keys().any(|command| under(command, scope)) {
            findings.push(format!(
                "CLI_ONLY_SCOPES names `vike-trader {scope}`, which holds no command"
            ));
        }
    }
    assert!(findings.is_empty(), "the two doors' operations: {}", report(&findings));
}

#[test]
fn every_field_agrees_or_its_difference_is_declared() {
    let (cli, mcp) = (cli_surface(), mcp_surface());
    let empty = BTreeMap::new();
    let mut findings = Vec::new();
    let mut compared = 0usize;

    for operation in OPERATIONS {
        let cli_args = cli.get(operation.command).unwrap_or(&empty);
        let mcp_args = mcp.get(operation.tool).unwrap_or(&empty);
        let at = format!("`{}` / `vike-trader {}`", operation.tool, operation.command);
        for pair in pairs_of(operation, cli_args, mcp_args) {
            let declared: BTreeSet<Aspect> = pair
                .differs
                .iter()
                .map(|(aspect, _)| *aspect)
                .filter(|a| *a != Aspect::Meaning)
                .collect();
            match measured(pair, cli_args, mcp_args) {
                Err(why) => findings.push(format!("{at} `{}` <-> `{}`: {why}", pair.cli, pair.mcp)),
                Ok(observed) => {
                    compared += 1;
                    for aspect in observed.difference(&declared) {
                        findings.push(format!(
                            "{at} `{}` <-> `{}`: they differ on {aspect:?}, and no reason is declared",
                            pair.cli, pair.mcp
                        ));
                    }
                    for aspect in declared.difference(&observed) {
                        findings.push(format!(
                            "{at} `{}` <-> `{}`: declared to differ on {aspect:?}, and they agree now — \
                             delete the declaration",
                            pair.cli, pair.mcp
                        ));
                    }
                }
            }
        }
    }

    // Every MCP argument of a tool is a pair of one of its operations, the door's, or declared MCP-only.
    for (tool, args) in &mcp {
        let operations: Vec<&Operation> = OPERATIONS.iter().filter(|o| o.tool == tool).collect();
        if operations.is_empty() {
            continue;
        }
        for name in args.keys() {
            let paired = operations.iter().any(|o| {
                let cli_args = cli.get(o.command).unwrap_or(&empty);
                pairs_of(o, cli_args, args).iter().any(|p| p.mcp == name)
            });
            let homes = [
                paired,
                MCP_DOOR.iter().any(|(n, _)| n == name),
                MCP_ONLY_ARGUMENTS
                    .iter()
                    .any(|(t, names, _)| t == tool && names.contains(&name.as_str())),
            ];
            if homes.iter().filter(|home| **home).count() != 1 {
                findings.push(format!(
                    "MCP `{tool}`'s `{name}` must be exactly one of: paired, the door's, MCP-only \
                     (it is {homes:?}); CLI args: {:?}",
                    operations
                        .iter()
                        .map(|o| (
                            o.command,
                            cli.get(o.command).map(|a| a.keys().collect::<Vec<_>>())
                        ))
                        .collect::<Vec<_>>()
                ));
            }
        }
    }
    // Every CLI flag of a command is a pair of one of its operations, the door's, or declared CLI-only.
    for (command, args) in &cli {
        let operations: Vec<&Operation> =
            OPERATIONS.iter().filter(|o| o.command == command).collect();
        if operations.is_empty() || SHARED_FLAG_SETS.iter().any(|scope| under(command, scope)) {
            continue;
        }
        for name in args.keys() {
            let paired = operations.iter().any(|o| {
                let mcp_args = mcp.get(o.tool).unwrap_or(&empty);
                pairs_of(o, args, mcp_args).iter().any(|p| cli_argument(p.cli) == name)
            });
            let homes = [
                paired,
                CLI_DOOR.iter().any(|(n, _)| n == name),
                CLI_ONLY_FLAGS
                    .iter()
                    .any(|(c, names, _)| c == command && names.contains(&name.as_str())),
            ];
            if homes.iter().filter(|home| **home).count() != 1 {
                findings.push(format!(
                    "`vike-trader {command} --{name}` must be exactly one of: paired, the door's, CLI-only \
                     (it is {homes:?}); help: {:?}",
                    args[name].text
                ));
            }
        }
    }
    // A one-door row that names nothing is stale.
    for (tool, names, _) in MCP_ONLY_ARGUMENTS {
        for name in *names {
            if !mcp.get(*tool).is_some_and(|args| args.contains_key(*name)) {
                findings.push(format!(
                    "MCP_ONLY_ARGUMENTS names `{tool}`'s `{name}`, which MCP does not take"
                ));
            }
        }
    }
    for (command, names, _) in CLI_ONLY_FLAGS {
        for name in *names {
            if !cli.get(*command).is_some_and(|args| args.contains_key(*name)) {
                findings.push(format!(
                    "CLI_ONLY_FLAGS names `vike-trader {command} --{name}`, which the CLI does not take"
                ));
            }
        }
    }
    assert!(findings.is_empty(), "the two doors' fields: {}", report(&findings));
    // Non-vacuity: a surface that stopped reading would compare nothing and pass.
    assert!(compared >= 100, "only {compared} pairs were compared: a surface stopped reading");
}

/// What a refusal says once its door is set aside: the `vike-trader` and `<command>:` / `<tool>:`
/// prefixes each door writes before the sentence, then an argument's spelling (`--produced-by`,
/// `` `produced_by` `` and `produced_by` are one word). Its first line only.
fn body(text: &str, door: &[&str]) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let mut rest = line.strip_prefix("vike-trader ").unwrap_or(line);
    while let Some((head, tail)) = rest.split_once(": ") {
        if !head.split(' ').all(|word| door.contains(&word)) {
            break;
        }
        rest = tail;
    }
    let mut out = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '`' => {}
            '-' if chars.peek() == Some(&'-') && !out.ends_with(|p: char| p.is_alphanumeric()) => {
                chars.next();
                while let Some(&next) = chars.peek() {
                    match next {
                        'a'..='z' | '0'..='9' => out.push(next),
                        '-' => out.push('_'),
                        _ => break,
                    }
                    chars.next();
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[test]
fn the_body_of_a_refusal_sets_each_door_aside() {
    assert_eq!(
        body(
            "vike-trader trade order submit: submit: qty must be > 0\nusage: ...",
            &["trade", "order", "submit"]
        ),
        "qty must be > 0"
    );
    assert_eq!(body("submit_order: qty must be > 0", &["submit_order"]), "qty must be > 0");
    assert_eq!(
        body(
            "vike-trader data: --interval does not apply to --group: no `interval=` segment",
            &["data"]
        ),
        "interval does not apply to group: no interval= segment"
    );
    assert_eq!(
        body("`interval` does not apply to `group`: no `interval=` segment", &["delete_series"]),
        "interval does not apply to group: no interval= segment"
    );
    assert_eq!(body("--produced-by \"a\" looks", &[]), "produced_by \"a\" looks");
}

#[test]
fn every_mcp_refusal_says_what_the_cli_says_or_is_declared() {
    let golden: Value = serde_json::from_str(TOOL_ERRORS).expect("the golden is JSON");
    let mut calls = BTreeMap::new();
    let mut refused = Vec::new();
    for step in golden["transcript"].as_array().expect("the golden is a transcript") {
        let send = &step["send"];
        if send["method"] == "tools/call" {
            let tool = send["params"]["name"].as_str().unwrap_or_default().to_owned();
            calls.insert(send["id"].to_string(), (tool, send["params"]["arguments"].clone()));
        }
        let result = &step["recv"]["result"];
        if result["isError"] == true {
            let text = result["content"][0]["text"].as_str().unwrap_or_default().to_owned();
            refused.push((step["recv"]["id"].to_string(), text));
        }
    }
    let parsed =
        |json: &str| -> Value { serde_json::from_str(json).expect("a row's arguments are JSON") };
    let mut findings = Vec::new();
    let mut matched = BTreeSet::new();
    for (id, mcp_text) in &refused {
        let Some((tool, arguments)) = calls.get(id) else { continue };
        let twins: Vec<&Refusal> = REFUSALS
            .iter()
            .filter(|r| r.tool == tool && parsed(r.arguments) == *arguments)
            .collect();
        let excused =
            NO_CLI_TWIN.iter().filter(|(t, a, _)| t == tool && parsed(a) == *arguments).count();
        if twins.len() + excused != 1 {
            findings.push(format!(
                "MCP refuses `{tool}` {arguments} ({mcp_text:?}): it must be exactly one REFUSALS or \
                 NO_CLI_TWIN row ({} + {excused})",
                twins.len()
            ));
        }
        for twin in twins {
            matched.insert((twin.tool, twin.arguments));
            let out = common::run(twin.argv, &[]);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let door: Vec<&str> = twin
                .argv
                .iter()
                .copied()
                .take_while(|w| {
                    !w.starts_with('-') && w.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                })
                .collect();
            let (cli_body, mcp_body) = (body(&stderr, &door), body(mcp_text, &[tool.as_str()]));
            let at = format!("`{tool}` {arguments} / `vike-trader {}`", twin.argv.join(" "));
            if out.status.success() {
                findings.push(format!(
                    "{at}: the CLI ACCEPTED it (stdout {:?})",
                    String::from_utf8_lossy(&out.stdout)
                ));
            } else if !stderr.contains(twin.cli_says) {
                findings.push(format!(
                    "{at}: the CLI refused something else (no {:?}): {stderr:?}",
                    twin.cli_says
                ));
            } else if twin.differs.is_none() && cli_body != mcp_body {
                findings.push(format!(
                    "{at}: the two refuse apart\n    CLI {cli_body:?}\n    MCP {mcp_body:?}"
                ));
            } else if twin.differs.is_some() && cli_body == mcp_body {
                findings.push(format!(
                    "{at}: declared to differ, and both now say {cli_body:?}: delete `differs`"
                ));
            }
        }
    }
    for refusal in REFUSALS {
        if !matched.contains(&(refusal.tool, refusal.arguments)) {
            findings.push(format!(
                "REFUSALS names `{}` {}, which tools.errors.json does not refuse",
                refusal.tool, refusal.arguments
            ));
        }
    }
    for (tool, arguments, _) in NO_CLI_TWIN {
        let pinned = refused.iter().any(|(id, _)| {
            calls.get(id).is_some_and(|(t, a)| t == tool && *a == parsed(arguments))
        });
        if !pinned {
            findings.push(format!(
                "NO_CLI_TWIN names `{tool}` {arguments}, which tools.errors.json does not refuse"
            ));
        }
    }
    assert!(findings.is_empty(), "the two doors' refusals: {}", report(&findings));
}
