//! The strategy STATE's signature changes of `ABI_VERSION` 15 and 17, as text EDITS on a user strategy
//! file, and the builder's one-line hint for a file that still has an old signature.
//!
//! Until 15 a `Strategy` impl wrote `fn save_state(&self) -> Option<serde_json::Value>` and
//! `fn load_state(&mut self, state: &serde_json::Value)`. Since 15 the state is
//! `crate::StrategyState` (msgpack with field names); since 17 (sdk-7) `load_state` answers
//! `Result<(), crate::StrategyStateRefusal>`, `Ok(())` accepting the state. A file still on an old
//! signature fails its Build with rustc's bare "incompatible type for trait". No path moved, so no SDK
//! step's rename table can carry this (`super::source_edits`); it is a rule of its own. `vike-trader strategy
//! migrate` applies it to every `.rs` file, pinned or not.
//!
//! What is EDITED, inside an `impl … Strategy<…> for …` block only (an inherent helper of the same name
//! is the file's own), is the shapes the two shipped makers had and the idiom they moved to:
//! - the signature's `serde_json::Value` (any path ending in `Value`) becomes `vike_model::StrategyState`;
//! - in `save_state`, `serde_json::to_value(X).ok()` becomes `vike_model::StrategyState::of(X).ok()`, and
//!   `Some(serde_json::json!(…))` becomes `Some(vike_model::StrategyState::from_json_value(&…))`;
//! - in `load_state`, `serde_json::from_value(state.clone())` becomes `state.read()` (a turbofish kept);
//! - a `load_state` that returns nothing (the JSON one, or 15's) returns
//!   `Result<(), vike_model::StrategyStateRefusal>`: each `return;` becomes `return Ok(());` and the body
//!   ends with `Ok(())`, so it accepts every state it accepted before (a file that refuses one returns its
//!   own `Err`, by hand).
//!
//! A body is edited only WHOLE: a `save_state` whose every `serde_json`, `json`, `to_value` and `Value`
//! token is inside one of those shapes, and a `load_state` whose every use of its parameter is (or which
//! never names it) and whose every `return` is a bare `return;`. Any other body is left as it is and
//! draws a HINT naming its line and the new signature, so the file still fails its build there instead
//! of building on a guess.
//!
//! ⚠ A text walk is not a compiler (`super::source_edits`'s module doc): every caller builds the result
//! before it keeps it, so a wrong edit is a build error, never a silent change. A rewritten signature
//! no longer names `Value` and returns a `Result`, so a second pass finds nothing: the rule is
//! idempotent by construction.
//!
//! Pure: no file, no environment and no clock.

use std::ops::Range;

use super::moved_name;
use super::source_edits::{SourceEdit, SourceEdits};

/// The state's type since `ABI_VERSION` 15, as a file names it.
const STATE_TYPE: &str = "vike_model::StrategyState";

/// The refusal `load_state` answers since 17, as a file names it.
const REFUSAL_TYPE: &str = "vike_model::StrategyStateRefusal";

/// What a `load_state` signature returns since 17, as a file writes it after its parameters.
const LOAD_RETURNS: &str = " -> Result<(), vike_model::StrategyStateRefusal>";

/// The two signatures as a file writes them (`save_state`'s since 15, `load_state`'s since 17).
const NEW_SAVE: &str = "fn save_state(&self) -> Option<vike_model::StrategyState>";
const NEW_LOAD: &str = "fn load_state(&mut self, state: &vike_model::StrategyState) -> \
                        Result<(), vike_model::StrategyStateRefusal>";

/// Every edit's one line: the state's type (15), and `load_state`'s answer (17).
const EDIT_WORDS: &str = "the strategy state is `vike_model::StrategyState` since ABI 15";
const RESULT_WORDS: &str =
    "`load_state` answers `Result<(), vike_model::StrategyStateRefusal>` since ABI 17";

/// One edit: the bytes it replaces and their new text.
type Edit = (Range<usize>, String);

/// The edits that move `source`'s `Strategy` impls onto the state signatures of 15 and 17, sorted, and a
/// hint per hook whose body is no shape the module doc names (that hook is then not edited at all).
pub fn state_edits(source: &str) -> SourceEdits {
    let (_, spans) = moved_name::lex(source);
    let w: Vec<&str> = spans.iter().map(|s| &source[s.clone()]).collect();
    let mut found = SourceEdits::default();
    for (open, close) in strategy_impls(&w) {
        for f in open..close {
            let hook = match (w[f], w.get(f + 1)) {
                ("fn", Some(&name)) if name == "save_state" || name == "load_state" => name,
                _ => continue,
            };
            let Some(body) = (f..close).find(|&k| w[k] == "{") else { continue };
            let Some(end) = matching(&w, body) else { continue };
            let sig = f + 2..body;
            let inner = body + 1..end;
            let old = old_type(&w, sig.clone());
            // a `load_state` that returns something already returns 17's `Result` (or nothing this rule knows)
            let result =
                hook == "load_state" && !w[sig.clone()].windows(2).any(|p| p == ["-", ">"]);
            if old.is_none() && !result {
                continue;
            }
            let line = || source[..spans[f].start].matches('\n').count() + 1;
            let mut words = Vec::new();
            if let Some(ty) = old {
                let edits = if hook == "save_state" {
                    save_body(&w, &spans, inner.clone())
                } else {
                    parameter(&w, sig.clone())
                        .and_then(|p| load_body(source, &w, &spans, inner.clone(), p))
                };
                let Some(edits) = edits else {
                    found.hints.push(hint(line(), hook));
                    continue;
                };
                let signature = (spans[ty.start].start..spans[ty.end - 1].end, STATE_TYPE.into());
                words.extend(std::iter::once(signature).chain(edits).map(|e| (e, EDIT_WORDS)));
            }
            if result {
                let Some(edits) = result_body(source, &w, &spans, body, end) else {
                    found.hints.push(result_hint(line()));
                    continue;
                };
                words.extend(edits.into_iter().map(|e| (e, RESULT_WORDS)));
            }
            found.edits.extend(words.into_iter().map(|((at, new), hint)| SourceEdit {
                at,
                new,
                hint: hint.to_string(),
            }));
        }
    }
    found.edits.sort_by_key(|e| (e.at.start, e.at.end));
    found
}

/// The builder's line for a source whose `Strategy` impl still has an old state signature: what changed
/// and the command that rewrites it (`super::moved_name`'s `source_hints` prints it after rustc's text).
pub fn state_hint(source: &str) -> Option<String> {
    let found = state_edits(source);
    (!found.edits.is_empty() || !found.hints.is_empty()).then(|| {
        format!(
            "`save_state` and `load_state` carry the strategy state as `{STATE_TYPE}` (msgpack) \
             since ABI 15, no longer `serde_json::Value`, and `load_state` answers \
             `Result<(), {REFUSAL_TYPE}>` since ABI 17 (`Ok(())` accepts the state): `vike-trader \
             strategy migrate <file>` rewrites the common shapes and names the line of any other, \
             or write `{NEW_SAVE}` and `{NEW_LOAD}` by hand"
        )
    })
}

/// The hint for hook `hook` declared on line `line`, on the JSON signature, whose body no edit carries.
fn hint(line: usize, hook: &str) -> String {
    if hook == "save_state" {
        format!(
            "line {line}: `save_state` returns `Option<{STATE_TYPE}>` since ABI 15, no longer \
             `Option<serde_json::Value>`, and migrate rewrites no body of this shape: write \
             `{NEW_SAVE}` and build the state with `{STATE_TYPE}::of(&your_state).ok()`"
        )
    } else {
        format!(
            "line {line}: `load_state` takes `&{STATE_TYPE}` since ABI 15, no longer \
             `&serde_json::Value`, and migrate rewrites no body of this shape: write `{NEW_LOAD}` \
             and read it with `state.read::<YourState>()`, or `state.to_json_value()` for the JSON \
             document, ending it with `Ok(())`"
        )
    }
}

/// The hint for a `load_state` declared on line `line` that returns nothing and whose body no edit carries
/// (a `return` with a value, a signature that does not end at its parameters).
fn result_hint(line: usize) -> String {
    format!(
        "line {line}: `load_state` answers `Result<(), {REFUSAL_TYPE}>` since ABI 17, no longer \
         nothing, and migrate rewrites no body of this shape: write `{NEW_LOAD}`, end it with \
         `Ok(())` and write each `return;` as `return Ok(());` (`Err({REFUSAL_TYPE}::new(why))` \
         refuses the state)"
    )
}

/// The edits that make the `load_state` whose body runs from the brace at `open` to the one at `close`
/// return 17's `Result`: the return type after its parameters, `return Ok(())` for each bare `return`, and
/// `Ok(())` after its last statement. `None` when the signature does not end at its parameters (`)` before
/// the body) or a `return` carries a value.
fn result_body(
    source: &str,
    w: &[&str],
    spans: &[Range<usize>],
    open: usize,
    close: usize,
) -> Option<Vec<Edit>> {
    if w[open - 1] != ")" {
        return None;
    }
    let mut edits = vec![(spans[open - 1].end..spans[open - 1].end, LOAD_RETURNS.to_string())];
    for k in (open + 1..close).filter(|&k| w[k] == "return") {
        if w.get(k + 1) != Some(&";") {
            return None;
        }
        edits.push((spans[k].clone(), "return Ok(())".to_string()));
    }
    let last = close - 1;
    let tail = if last == open {
        (spans[open].end..spans[open].end, " Ok(()) ".to_string())
    } else {
        // a tail expression of type `()` becomes a statement
        let sep = if matches!(w[last], ";" | "}") { "" } else { ";" };
        let gap = &source[spans[last].end..spans[close].start];
        let new = match gap.rfind('\n') {
            Some(n) => format!("{sep}\n{}    Ok(())", &gap[n + 1..]),
            None => format!("{sep} Ok(())"),
        };
        (spans[last].end..spans[last].end, new)
    };
    edits.push(tail);
    Some(edits)
}

/// `(open, close)` token indices of the braces of every `impl … Strategy<…> for … { … }` block.
fn strategy_impls(w: &[&str]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut k = 0;
    while k < w.len() {
        if w[k] == "impl"
            && let Some(open) = (k..w.len()).find(|&o| w[o] == "{")
            && w[k..open].windows(2).any(|pair| pair == ["Strategy", "<"])
            && w[k..open].contains(&"for")
            && let Some(close) = matching(w, open)
        {
            found.push((open, close));
            k = close;
        }
        k += 1;
    }
    found
}

/// The index of the bracket closing the one at `open`, counting `(`, `{` and `[` alike; `None` when
/// `open` is no opening bracket or nothing closes it.
fn matching(w: &[&str], open: usize) -> Option<usize> {
    if !matches!(w.get(open), Some(&("(" | "{" | "["))) {
        return None;
    }
    let mut depth = 0usize;
    for (k, t) in w.iter().enumerate().skip(open) {
        match *t {
            "(" | "{" | "[" => depth += 1,
            ")" | "}" | "]" => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// The token range of the path ending in `Value` in signature `sig` (`serde_json::Value`,
/// `::serde_json::Value`, a bare `Value`), or `None` when the signature names none.
fn old_type(w: &[&str], sig: Range<usize>) -> Option<Range<usize>> {
    let v = sig.clone().find(|&k| w[k] == "Value")?;
    let mut start = v;
    while start >= sig.start + 2 && w[start - 1] == "::" && is_ident(w[start - 2]) {
        start -= 2;
    }
    if start > sig.start && w[start - 1] == "::" {
        start -= 1;
    }
    Some(start..v + 1)
}

/// `load_state`'s parameter name, the plain identifier after `self,` in signature `sig`.
fn parameter<'a>(w: &[&'a str], mut sig: Range<usize>) -> Option<&'a str> {
    let s = sig.find(|&k| w[k] == "self")?;
    match *w.get(s + 1..s + 4)? {
        [",", name, ":"] if is_ident(name) && name != "mut" => Some(name),
        _ => None,
    }
}

/// `save_state`'s body `inner` as byte edits, or `None` when it is no shape the module doc names.
fn save_body(
    w: &[&str],
    spans: &[Range<usize>],
    inner: Range<usize>,
) -> Option<Vec<(Range<usize>, String)>> {
    let mut edits = Vec::new();
    let mut i = inner.start;
    while i < inner.end {
        let path = i + usize::from(w[i] == "::");
        // `serde_json::to_value(X).ok()`
        if at(w, path, &["serde_json", "::", "to_value", "("])
            && let Some(e) = matching(w, path + 3)
            && at(w, e + 1, &[".", "ok", "(", ")"])
        {
            edits.push((spans[i].start..spans[path + 2].end, format!("{STATE_TYPE}::of")));
            i = e + 5;
            continue;
        }
        // `Some(serde_json::json!(…))`, the path optional
        if w[i] == "Some" && w.get(i + 1) == Some(&"(") {
            let mut m = i + 2;
            m += usize::from(w.get(m) == Some(&"::"));
            if at(w, m, &["serde_json", "::"]) {
                m += 2;
            }
            if at(w, m, &["json", "!"])
                && let Some(e) = matching(w, m + 2)
                && w.get(e + 1) == Some(&")")
            {
                let from = spans[i + 2].start;
                edits.push((from..from, format!("{STATE_TYPE}::from_json_value(&")));
                edits.push((spans[e].end..spans[e].end, ")".to_string()));
                i = e + 2;
                continue;
            }
        }
        if matches!(w[i], "serde_json" | "json" | "to_value" | "Value") {
            return None;
        }
        i += 1;
    }
    (!edits.is_empty()).then_some(edits)
}

/// `load_state`'s body `inner`, whose parameter is `p`, as byte edits (none when it never names `p`),
/// or `None` when it is no shape the module doc names.
fn load_body(
    source: &str,
    w: &[&str],
    spans: &[Range<usize>],
    inner: Range<usize>,
    p: &str,
) -> Option<Vec<(Range<usize>, String)>> {
    let mut edits = Vec::new();
    if p == "_" {
        return Some(edits);
    }
    let mut i = inner.start;
    while i < inner.end {
        let path = i + usize::from(w[i] == "::");
        if at(w, path, &["serde_json", "::", "from_value"]) {
            let mut k = path + 3;
            // `::<T>`, kept as the file wrote it
            let mut turbofish = "";
            if at(w, k, &["::", "<"]) {
                let mut depth = 0usize;
                let close = (k + 1..inner.end).find(|&g| {
                    match w[g] {
                        "<" => depth += 1,
                        ">" => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                })?;
                turbofish = &source[spans[k].start..spans[close].end];
                k = close + 1;
            }
            if let Some(&["(", name, ".", "clone" | "to_owned", "(", ")", ")"]) = w.get(k..k + 7)
                && name == p
            {
                edits.push((spans[i].start..spans[k + 6].end, format!("{p}.read{turbofish}()")));
                i = k + 7;
                continue;
            }
        }
        let field_or_path = i > 0 && matches!(w[i - 1], "." | "::");
        if w[i] == p && !field_or_path {
            return None;
        }
        i += 1;
    }
    Some(edits)
}

/// Whether the tokens from `k` on are `want`.
fn at(w: &[&str], k: usize, want: &[&str]) -> bool {
    w.get(k..k + want.len()) == Some(want)
}

/// Whether a token is an identifier (a keyword too: the callers only skip over paths).
fn is_ident(t: &str) -> bool {
    t.starts_with(|c: char| c.is_alphabetic() || c == '_')
}
