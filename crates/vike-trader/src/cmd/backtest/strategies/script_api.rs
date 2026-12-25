//! `backtest script-api`'s two renderings of the language reference's Rhai half (`crates/vike-rhai/src/reference.rs`'s
//! `rhai_rows`: the Rhai host's rows then `vike_tactics`' order language, each held to the roster it describes in its
//! own crate), and the block headings, which are this listing's. The Rust half is the catalog's and the
//! `write-a-rust-strategy` skill's (`crates/vike-trader/tests/fixtures/skill_facts.tsv`), not this listing's: a Rust file calls no
//! indicator spelling of the server's, which is what this verb dials the server for.

use vike_backtesthub_client::proto::WireStrategyCatalog;
use vike_tactics::reference::ReferenceKind;

/// The block heading of `kind` in the human listing.
pub(super) fn heading(kind: ReferenceKind) -> &'static str {
    match kind {
        ReferenceKind::Hook => "hooks you define (each optional)",
        ReferenceKind::Read => "reads",
        ReferenceKind::Knob => "knobs",
        // No Rhai row is of these two (a script's indicators are the block below; the low level is Rust's).
        ReferenceKind::Indicator => "indicator reads",
        ReferenceKind::LowLevel => "the low level, below the order language",
        ReferenceKind::StrategyVerb => {
            "the strategy object's order verbs, a script's only orders (buy, sell, market and \
             limit were removed and are refused at load); a name is Long or Short (the side), \
             Long.part(2), or one `names Guard;` declares"
        }
        ReferenceKind::StrategyOption => {
            "their options, chained onto the verb that made the order: \
             strategy.exit(Long).percent_stop(1.0).percent_take(2.0)"
        }
        ReferenceKind::StrategyRead => "the strategy object's reads",
    }
}

/// Every INDICATOR spelling a script can actually type on the server whose `catalog` this is,
/// built-ins then the server's own `user_data/indicators`.
///
/// ⚠ **Spellings, not indicator names, and the difference is the whole point.** `bollinger` is
/// absent from `vike_rhai::RHAI_INDICATORS` — its bare name is refused, because line 0 is the
/// upper band — while `bollinger_mid(20)` is perfectly callable. So a bare name is printed only
/// when the host binds it (a row's `bare_call`), and every per-line accessor (its `accessors[].call`)
/// is printed beside it. Printing a name the host does not bind is the one failure this listing must
/// not have: rhai resolves a function name when the line RUNS, so a script naming an unbound
/// indicator compiles, raises on every bar and self-disables after the consecutive-error cap —
/// mounted, and silently never trading.
///
/// The rows are `vike_rhai::indicator_rows`' `detail_row` and `user_detail_row`, which the server
/// renders into `Request::StrategyCatalog`'s answer and MCP's `list_indicators` reads too. What this
/// listing deliberately does NOT carry is the parameters and the categories: that is
/// `vike-trader indicators`' product, and a second rendering of it here would be the copy both modules'
/// docs argue against.
pub(crate) fn callable_indicator_spellings(catalog: &WireStrategyCatalog) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for row in catalog.indicators.iter().chain(&catalog.user_indicators) {
        if row["bare_call"] == true
            && let Some(name) = row["name"].as_str()
        {
            out.push(name.to_string());
        }
        for accessor in row["accessors"].as_array().into_iter().flatten() {
            if let Some(call) = accessor["call"].as_str() {
                out.push(call.to_string());
            }
        }
    }
    out
}

/// `{ functions: [{ name, kind, call, returns, note }], indicators: { count, callable } }`.
///
/// ONE array with a `kind` discriminator rather than four keyed blocks — `crate::cmd::backtest::params`'
/// `source` field is the in-crate precedent: one document a consumer can iterate beats several
/// nobody can tell apart.
pub(crate) fn host_api_json(indicators: &[String]) -> String {
    let functions: Vec<serde_json::Value> = vike_rhai::reference::rhai_rows()
        .map(|(f, rhai)| {
            serde_json::json!({
                "name": f.name,
                "kind": f.kind.word(),
                "call": rhai.call,
                "returns": rhai.returns,
                "note": rhai.note,
            })
        })
        .collect();
    let doc = serde_json::json!({
        "functions": functions,
        "indicators": { "count": indicators.len(), "callable": indicators },
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// The human listing. PURE (returns the text rather than printing it), the shape
/// `crate::cmd::indicators`' `render_user_rows` has, so a test reads what a user reads.
pub(crate) fn render_host_api(indicators: &[String]) -> String {
    let mut out = String::new();
    for kind in ReferenceKind::ALL {
        let rows: Vec<_> = vike_rhai::reference::rhai_rows()
            .filter_map(|(f, rhai)| (f.kind == kind).then_some(rhai))
            .collect();
        if rows.is_empty() {
            continue;
        }
        out.push_str(heading(kind));
        out.push('\n');
        let width = rows.iter().map(|rhai| rhai.call.len()).max().unwrap_or(0).min(28);
        for rhai in rows {
            let (call, returns, note) = (rhai.call, rhai.returns, rhai.note);
            out.push_str(&format!("  {call:<width$}  {returns}  {note}"));
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(&format!(
        "indicators — {} callable spellings. `vike-trader indicators` prints their parameters, their \
         defaults and why a registry name that is missing is missing.\n",
        indicators.len()
    ));
    out.push_str(&wrap_names(indicators, 92, "  "));
    // ⚠ The three language-level facts a reader needs and no roster above can carry. They are rhai
    // properties rather than rows of ours, which is why they are prose here and not a table: they
    // cannot rot when a host function is added or withdrawn.
    out.push_str(
        "\nrhai's own standard library is available on top of this (arithmetic, `abs`, `to_int`, \
         `is_nan`, …) and is the LANGUAGE rather than this host's surface, so it is not listed \
         here.\n`print`/`debug` are redirected to the log, never to stdout — the host's stdout is a \
         protocol.\n`import` is REFUSED outright: a script may not read a file, and the settings \
         tree is what it would be reading.\n",
    );
    out
}

/// Comma-join `names` into lines no wider than `width`, each prefixed with `indent`.
///
/// Written rather than reached for: this crate carries no text-wrapping dependency, deliberately,
/// and the alternative — one name per line — turns a near-whole indicator catalog into a listing
/// nobody scrolls to the end of.
pub(super) fn wrap_names(names: &[String], width: usize, indent: &str) -> String {
    let mut out = String::new();
    let mut line = String::new();
    for (i, name) in names.iter().enumerate() {
        let last = i + 1 == names.len();
        let piece = if last { name.clone() } else { format!("{name},") };
        if !line.is_empty() && indent.len() + line.len() + 1 + piece.len() > width {
            out.push_str(indent);
            out.push_str(&line);
            out.push('\n');
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&piece);
    }
    if !line.is_empty() {
        out.push_str(indent);
        out.push_str(&line);
        out.push('\n');
    }
    out
}
