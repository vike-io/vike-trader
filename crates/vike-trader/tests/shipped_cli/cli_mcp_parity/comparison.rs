//! The comparison: how one pair's two sides are measured against each other.

use super::*;

// ---- the comparison -------------------------------------------------------------------------------

/// The CLI side of a pair: the argument, and the slot of a token list when it names one.
fn cli_side<'a>(
    args: &'a BTreeMap<String, Arg>,
    cli: &'a str,
) -> Option<(&'a Arg, Option<&'a str>)> {
    match cli.split_once('#') {
        Some((id, slot)) => args
            .get(id)
            .filter(|arg| arg.positional && arg.text.contains(slot))
            .map(|arg| (arg, Some(slot))),
        None => args.get(cli).map(|arg| (arg, None)),
    }
}

/// The argument a pair's CLI side is, with its slot set aside.
pub(super) fn cli_argument(cli: &str) -> &str {
    cli.split_once('#').map_or(cli, |(id, _)| id)
}

/// The words of a text a value word is compared against: runs of letters, digits, `_` and `-`.
fn words_of(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .filter(|w| !w.is_empty())
}

/// A value word, in either door's spelling: `stop-limit` is `stop_limit`.
fn spelled(word: &str) -> String {
    word.to_ascii_lowercase().replace('-', "_")
}

/// Does the door name `word` for this argument: in its closed list when it publishes one, else in its
/// text?
fn names(arg: &Arg, word: &str) -> bool {
    let want = spelled(word);
    if arg.words.is_empty() {
        words_of(&arg.text).any(|w| spelled(w) == want)
    } else {
        arg.words.iter().any(|w| spelled(w) == want)
    }
}

/// Does the door publish `value` as this argument's default: as data, or in a sentence that says so?
fn publishes_default(arg: &Arg, value: &str) -> bool {
    let text = arg.text.to_ascii_lowercase();
    let value = value.to_ascii_lowercase();
    arg.default.as_deref().is_some_and(|d| d.to_ascii_lowercase().starts_with(&value))
        || [
            format!("default {value}"),
            format!("{value} (default"),
            format!("{value} (the default"),
            format!("default: {value}"),
            format!("default is {value}"),
            format!("omitted: {value}"),
        ]
        .iter()
        .any(|says| text.contains(says.as_str()))
}

/// The aspects on which the two sides of `pair` differ, measured; `Err` when a side is not there.
pub(super) fn measured(
    pair: &Pair,
    cli_args: &BTreeMap<String, Arg>,
    mcp_args: &BTreeMap<String, Arg>,
) -> Result<BTreeSet<Aspect>, String> {
    let (cli, slot) = cli_side(cli_args, pair.cli).ok_or_else(|| {
        format!("the CLI has no `{}` (a slot must appear in the positional's help)", pair.cli)
    })?;
    let mcp = mcp_args.get(pair.mcp).ok_or_else(|| format!("MCP has no `{}`", pair.mcp))?;
    let mut out = BTreeSet::new();
    let word: String = match slot {
        Some(slot) => slot.chars().filter(|c| !"<>@[]".contains(*c)).collect(),
        None => pair.cli.to_owned(),
    };
    if word.replace('-', "_") != pair.mcp {
        out.insert(Aspect::Name);
    }
    if slot.is_none() && cli.switch != mcp.switch {
        out.insert(Aspect::Kind);
    }
    let cli_required = match slot {
        Some(slot) => !cli.text.contains(&format!("[{slot}")),
        None => cli.required,
    };
    if cli_required != mcp.required {
        out.insert(Aspect::Required);
    }
    if let Some(value) = pair.default {
        match (publishes_default(cli, value), publishes_default(mcp, value)) {
            (false, false) => {
                return Err(format!("neither door publishes the declared default `{value}`"));
            }
            (a, b) if a != b => {
                out.insert(Aspect::Default);
            }
            _ => {}
        }
    }
    if let Some(vocabulary) = pair.words {
        let vocabulary = vocabulary();
        if let Some(word) = vocabulary.iter().find(|w| !names(cli, w) && !names(mcp, w)) {
            return Err(format!(
                "neither door publishes `{word}`, a word of the declared vocabulary"
            ));
        }
        let outside = |arg: &Arg| {
            arg.words.iter().any(|w| !vocabulary.iter().any(|v| spelled(v) == spelled(w)))
        };
        if vocabulary.iter().any(|w| names(cli, w) != names(mcp, w)) || outside(cli) || outside(mcp)
        {
            out.insert(Aspect::Words);
        }
    }
    Ok(out)
}

/// The pairs that hold for one operation: its own, and every door pair both of its sides have.
pub(super) fn pairs_of<'a>(
    operation: &'a Operation,
    cli_args: &BTreeMap<String, Arg>,
    mcp_args: &BTreeMap<String, Arg>,
) -> Vec<&'a Pair> {
    let door =
        DOOR_PAIRS.iter().filter(|p| cli_args.contains_key(p.cli) && mcp_args.contains_key(p.mcp));
    operation.pairs.iter().chain(door).collect()
}

pub(super) fn under(command: &str, scope: &str) -> bool {
    command == scope || command.starts_with(&format!("{scope} "))
}

/// One finding per line, for the assertion message.
pub(super) fn report(findings: &[String]) -> String {
    format!("{} finding(s):\n  {}", findings.len(), findings.join("\n  "))
}
