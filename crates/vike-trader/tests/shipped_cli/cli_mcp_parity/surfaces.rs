//! The published surfaces: the CLI's `cli.json` and MCP's `tools/list`, read into one shape.

use super::*;

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map_or_else(Vec::new, |items| {
        items.iter().filter_map(Value::as_str).map(str::to_owned).collect()
    })
}

/// The CLI's `cli.json`, as the binary renders it.
pub(super) fn cli_surface() -> Surface {
    let files = vike_trader::surface::rendered_files();
    let doc: Value = serde_json::from_str(files.get("cli.json").expect("the CLI renders cli.json"))
        .expect("cli.json is JSON");
    let flags = doc["flags"].as_array().expect("cli.json carries the backtest plane's flags");
    let rosters = doc["rosters"].as_array().expect("cli.json carries the backtest plane's rosters");
    let commands = doc["commands"].as_array().expect("cli.json carries every command");
    let mut out = Surface::new();
    for command in commands {
        let path = strings(&command["path"]);
        // The `backtest` plane publishes which sub-verb takes which flag: its read verbs share one set.
        let backtest_sub = match path.as_slice() {
            [plane, sub, ..] if plane == "backtest" => Some(sub.clone()),
            _ => None,
        };
        let mut args = BTreeMap::new();
        for arg in command["args"].as_array().expect("a command row lists its args") {
            let name = arg["name"].as_str().expect("an arg row is named").to_owned();
            let positional = arg["positional"] == true;
            let row =
                flags.iter().find(|f| f["long"].as_str() == Some(format!("--{name}").as_str()));
            let mut words = strings(&arg["possible_values"]);
            let mut default = strings(&arg["default"]).into_iter().next();
            if let (Some(sub), Some(row), false) = (&backtest_sub, row, positional) {
                if !strings(&row["applies_to"]).contains(sub) {
                    continue;
                }
                if words.is_empty()
                    && let Some(id) = row["roster_id"].as_str()
                {
                    let roster = rosters.iter().find(|r| r["id"] == id);
                    words = roster.map_or_else(Vec::new, |r| strings(&r["members"]));
                }
                if default.is_none() {
                    default = row["default"]["value"].as_str().map(str::to_owned);
                }
            }
            let text = arg["help"].as_str().unwrap_or_default().to_owned();
            let required = arg["required"] == true;
            let switch = arg["value"] == "none";
            args.insert(name, Arg { switch, required, positional, text, words, default });
        }
        out.insert(path.join(" "), args);
    }
    out
}

/// MCP's `tools/list`, as the golden holds it.
pub(super) fn mcp_surface() -> Surface {
    let golden: Value = serde_json::from_str(TOOLS_LIST).expect("the golden is JSON");
    let tools = golden["transcript"]
        .as_array()
        .expect("the golden is a transcript")
        .iter()
        .find_map(|step| step["recv"]["result"]["tools"].as_array())
        .expect("the golden carries the tools/list answer");
    let mut out = Surface::new();
    for tool in tools {
        let schema = &tool["inputSchema"];
        let required = strings(&schema["required"]);
        let mut args = BTreeMap::new();
        for (name, property) in schema["properties"].as_object().into_iter().flatten() {
            args.insert(
                name.clone(),
                Arg {
                    switch: property["type"] == "boolean",
                    required: required.contains(name),
                    positional: false,
                    text: property["description"].as_str().unwrap_or_default().to_owned(),
                    words: strings(&property["enum"]),
                    default: None,
                },
            );
        }
        out.insert(tool["name"].as_str().expect("a named tool").to_owned(), args);
    }
    out
}
