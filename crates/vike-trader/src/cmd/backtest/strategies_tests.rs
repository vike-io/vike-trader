use super::*;

// The address ladder is `crates/vike-client/src/resolved.rs`'s `backtesthub_dial_address`, the ONE
// implementation every backtesthub dialer calls, and is pinned beside it. The verbs' dials, against a
// real backtesthub, are `crates/vike-trader/tests/cli_verbs/backtest_read_cli.rs`'s.

/// A context that names no project and no address: every case that uses it is refused before a dial.
fn no_project() -> Context<'static> {
    Context {
        runs_root: None,
        marks_root: None,
        configured_address: None,
        hub_proxy: None,
        keys: None,
        scratch_root: None,
    }
}

#[test]
fn the_json_document_is_the_roster_and_the_address_it_came_from() {
    let doc: serde_json::Value =
        serde_json::from_str(&strategies_json("127.0.0.1:17880", &["buy_hold".to_string()]))
            .unwrap();
    assert_eq!(doc["addr"], serde_json::json!("127.0.0.1:17880"));
    assert_eq!(doc["strategies"], serde_json::json!(["buy_hold"]));
    assert_eq!(doc["count"], serde_json::json!(1));
}

/// The catalogue a backtesthub of THIS build answers `StrategyCatalog` with over the source tree's library, built
/// from the same rows `crates/vike-backtesthub/src/backtesthub_server/dispatch.rs`'s `strategy_catalog` renders.
fn catalog_of_this_build() -> WireStrategyCatalog {
    use vike_rhai::indicator_rows::{bound_metas, detail_row, user_detail_row, user_rows};
    WireStrategyCatalog {
        templates: served_starters(),
        indicators: bound_metas().into_iter().map(detail_row).collect(),
        held_back: Vec::new(),
        user_indicators: user_rows().iter().map(user_detail_row).collect(),
        reference: Vec::new(),
        proto_version: vike_backtesthub_client::proto::PROTO_VERSION,
    }
}

/// The starters a backtesthub over this checkout serves: its library's files marked `starter = true`, as its
/// `StrategyCatalog` reads them (`vike_strategy::file::scan::starters`). Never none, so no test below passes vacuously.
fn served_starters() -> Vec<(String, String)> {
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let rows = vike_strategy::file::scan::starters(&library);
    assert!(!rows.is_empty(), "{} holds no file marked `starter = true`", library.display());
    rows
}

/// ⚠ **Every served starter is reachable by the name it is listed under**, and that name is a path a
/// shell types bare (no space) and `--strategy` runs: a starter listed and unfetchable is the shape of
/// over-advertising this module exists to avoid.
#[test]
fn every_served_starter_resolves_by_the_library_path_it_is_listed_under() {
    let rows = served_starters();
    for (name, code) in &rows {
        assert!(!name.contains(' '), "`{name}` has a space in it and cannot be typed bare");
        assert!(
            name.contains('/') && name.ends_with(".rhai"),
            "`{name}` is not a `.rhai` path under a folder of the library"
        );
        let found = find_template(&rows, name).expect("a listed name resolves");
        assert_eq!(&found.1, code, "`{name}` resolved to a different starter");
    }
    assert!(find_template(&rows, "sma_cross").is_none(), "only the whole name resolves");
}

/// An unknown name names the roster rather than shrugging, and the roster it names is the one the
/// verb serves — `crate::cmd::backtest::params`' `the_refusal_roster_and_the_resolver_cover_the_same_names`
/// is the shape.
#[test]
fn an_unknown_starter_is_a_usage_refusal_that_names_every_id() {
    let rows = served_starters();
    let e = answer_templates(&rows, Some("no-such-starter"), None, false).expect_err("unknown");
    assert_eq!(e.exit, Exit::Usage);
    assert!(e.message.contains("no-such-starter"), "{}", e.message);
    for (name, _) in &rows {
        assert!(e.message.contains(name.as_str()), "the refusal omits `{name}`: {}", e.message);
    }
}

/// ⚠ A `--write-strategy` with no starter named is a REFUSAL, not a roster print. Printing the
/// listing and exiting 0 is indistinguishable from a write that happened.
#[test]
fn a_write_with_no_starter_named_is_refused_rather_than_listing() {
    let e = answer_templates(&served_starters(), None, Some("out.rhai"), false)
        .expect_err("no starter");
    assert_eq!(e.exit, Exit::Usage);
    assert!(e.message.contains("out.rhai"), "it names the path asked for: {}", e.message);
    assert!(e.message.contains("templates <id>"), "…and the shape that works: {}", e.message);
}

/// Every served starter COMPILES on the same offline path `script-check` answers with, so the roster
/// cannot hand out a starter this binary would refuse.
#[test]
fn every_served_starter_is_a_file_a_compiler_would_accept() {
    for (name, code) in served_starters() {
        vike_rhai::discover_params(&code)
            .unwrap_or_else(|e| panic!("the served starter {name} does not compile: {e}"));
    }
}

/// The `--json` document carries the name under both keys, `name` being the agent surface's
/// spelling, and the file's text verbatim.
#[test]
fn the_templates_document_carries_the_id_and_the_agent_surfaces_name() {
    let rows = served_starters();
    let doc: serde_json::Value = serde_json::from_str(&templates_json(&rows)).unwrap();
    assert_eq!(doc["count"], serde_json::json!(rows.len()));
    let first = &doc["templates"][0];
    assert_eq!(first["id"], serde_json::json!(rows[0].0));
    assert_eq!(
        first["name"],
        serde_json::json!(rows[0].0),
        "`name` is what `list_templates` emits under that key"
    );
    assert_eq!(first["code"], serde_json::json!(rows[0].1), "the file's text, verbatim");
}

// The rows' own checks (each row against the roster it describes, both ways; a call form, a return and a note
// each; every block populated) are `crates/vike-rhai/src/reference_tests.rs`' and
// `crates/vike-tactics/src/reference_tests.rs`', beside the rosters.

/// ⚠ The indicator half prints SPELLINGS that resolve, never registry names. `bollinger` is the
/// witness in both directions: its bare name is refused and `bollinger_mid` is callable. The rows
/// are the ones a backtesthub of this build serves, read through the catalogue's JSON.
#[test]
fn the_indicator_half_prints_only_spellings_that_resolve() {
    let spellings = callable_indicator_spellings(&catalog_of_this_build());
    assert!(!spellings.is_empty(), "the host binds a catalog, so this cannot be empty");
    let mut printed = std::collections::BTreeSet::new();
    for s in &spellings {
        assert!(printed.insert(s.clone()), "`{s}` is printed twice");
    }
    // Every bare name the host binds IS printed...
    for name in vike_rhai::RHAI_INDICATORS.iter() {
        assert!(printed.contains(*name), "`{name}` binds bare and is not printed");
    }
    // ...and so is every per-line accessor, which is the half a bare-name roster loses:
    // `bollinger` is absent above while `bollinger_mid` is callable.
    for m in vike_indicators::registry() {
        for (_, call) in vike_rhai::line_accessors(m.name) {
            assert!(printed.contains(&call), "`{call}` is callable and is not printed");
        }
    }
    // ⚠ A registry name reachable by NO spelling must not be printed. `is_callable` is the
    // authority for that question, so this asks it rather than naming a witness that could
    // later become bound.
    for m in vike_indicators::registry() {
        if !vike_rhai::is_callable(m.name) {
            assert!(!printed.contains(m.name), "`{}` is unreachable and is printed", m.name);
        }
    }
}

/// The rendering carries every block heading and every call form, so a reader is not handed a
/// listing with a family missing.
#[test]
fn the_rendering_carries_every_block_and_every_call_form() {
    // ONE derivation, bound once: the user-indicator half reads a process-wide `OnceLock`, so
    // asking twice in one test is a way to compare two different answers.
    let spellings = callable_indicator_spellings(&catalog_of_this_build());
    let text = render_host_api(&spellings);
    for (f, rhai) in vike_rhai::reference::rhai_rows() {
        assert!(text.contains(heading(f.kind)), "the listing omits the {:?} block", f.kind);
        assert!(text.contains(rhai.call), "the listing omits `{}`", rhai.call);
    }
    // The three language-level facts a roster cannot carry.
    assert!(text.contains("vike-trader indicators"), "it does not say where the detail lives");
    assert!(text.contains("import"), "it does not say a script cannot read a file");
    assert!(text.contains("stdout"), "it does not say where print goes");
    // No number is written down: the count is rendered from the derived list.
    assert!(
        text.contains(&format!("{} callable", spellings.len())),
        "the count must be the derived one"
    );
}

/// ⚠ The `--json` document's `kind` is the discriminator a consumer branches on, so every value
/// it can carry is asserted to be one of the six.
#[test]
fn the_host_api_document_discriminates_by_kind() {
    let doc: serde_json::Value =
        serde_json::from_str(&host_api_json(&["sma".to_string()])).unwrap();
    let rows = doc["functions"].as_array().expect("an array");
    assert_eq!(rows.len(), vike_rhai::reference::rhai_rows().count());
    for row in rows {
        let kind = row["kind"].as_str().expect("a string");
        assert!(
            ["hook", "read", "knob", "strategy-verb", "strategy-option", "strategy-read"]
                .contains(&kind),
            "the document carries the unknown kind {kind:?}"
        );
    }
    assert_eq!(doc["indicators"]["count"], serde_json::json!(1));
    assert_eq!(doc["indicators"]["callable"], serde_json::json!(["sma"]));
}

/// ⚠ **`script-api`'s two outputs, byte for byte**, over three spellings (`tests/fixtures/script_api.txt` and
/// `script_api.json`): pinned when the describing table left this binary for the crates that own the rosters it
/// describes, so that move is proven to have changed no byte a user reads. A row changed on purpose changes these
/// files in the same commit, the diff in view.
#[test]
fn the_script_api_outputs_are_pinned_byte_for_byte() {
    let spellings: Vec<String> = ["sma", "bollinger_mid", "rsi"].map(String::from).to_vec();
    assert_eq!(render_host_api(&spellings), include_str!("../../../tests/fixtures/script_api.txt"));
    assert_eq!(host_api_json(&spellings), include_str!("../../../tests/fixtures/script_api.json"));
}

/// [`the_script_api_outputs_are_pinned_byte_for_byte`]'s writer, for a row changed on purpose (as
/// `skill_facts_tests`' `bless_skill_facts`): in a lane, `cargo test -p vike-trader --lib -- --ignored
/// bless_script_api`, then read the diff.
#[test]
#[ignore = "writes into the source tree: run it deliberately, then read the diff"]
fn bless_script_api() {
    let spellings: Vec<String> = ["sma", "bollinger_mid", "rsi"].map(String::from).to_vec();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    std::fs::write(format!("{dir}/script_api.txt"), render_host_api(&spellings)).expect("write");
    std::fs::write(format!("{dir}/script_api.json"), host_api_json(&spellings)).expect("write");
}

/// A missing `--script` is the ONE rung-2 this verb produces: the command line is what has to
/// change, and nothing was compiled.
#[test]
fn script_check_without_a_script_is_a_usage_refusal() {
    let ctx = no_project();
    let e = run_script_check(&ctx, None, None, false).expect_err("no script");
    assert_eq!(e.exit, Exit::Usage);
    assert!(e.message.contains("--script"), "{}", e.message);
    // A blank value is treated as absent rather than as a path named `""`, which would report
    // an io error about nothing.
    let e = run_script_check(&ctx, None, Some("   "), false).expect_err("blank");
    assert_eq!(e.exit, Exit::Usage);
}

/// ⚠ **A compile error is `Failed` (1), not `Usage` (2) and not `Breach` (6)** — the rung
/// argument is on [`answer_check`], and this is what would catch it being re-classified.
/// One compile error, one number, shared with `backtest params --script`. The verdicts are the
/// ones the server's `CheckRhai` gives (`vike_rhai::discover_params`, its error rendered).
#[test]
fn a_bad_script_answers_on_the_failed_rung_with_the_diagnostic_in_the_document() {
    let verdict = |src: &str| vike_rhai::discover_params(src).map_err(|e| e.to_string());
    let path = "bad.rhai";

    let rung = answer_check(path, &verdict("fn on_bar( {"), true);
    assert_eq!(rung, Exit::Failed, "a script that does not compile is the Failed rung");

    // The DOCUMENT is what carries the diagnostic — the reason this verb prints to stdout and
    // returns a rung instead of routing through `CliError`.
    let doc: serde_json::Value = serde_json::from_str(&check_json(path, Some("boom"), 0))
        .expect("the document is valid JSON");
    assert_eq!(doc["ok"], serde_json::json!(false));
    assert_eq!(doc["error"], serde_json::json!("boom"));
    assert_eq!(doc["script"], serde_json::json!(path));

    assert_eq!(
        answer_check(path, &verdict("let n = param(\"n\", 3.0);\nfn on_bar() { }\n"), false),
        Exit::Ok,
        "a script that compiles is the Ok rung"
    );

    // A removed order function parses as Rhai and is still a refusal: the check answers what
    // loading would.
    assert_eq!(
        answer_check(path, &verdict("fn on_bar() { buy(1.0); }\n"), false),
        Exit::Failed,
        "buy() is refused at load, so the check must refuse it too"
    );
}

/// An unreadable file is NOT a verdict about a script: nothing was compiled, so there is no
/// diagnostic to print and the failure goes through `CliError` like every other io failure —
/// before any dial.
#[test]
fn an_unreadable_script_is_a_failure_rather_than_a_verdict() {
    let e =
        run_script_check(&no_project(), None, Some("no-such-file-for-script-check.rhai"), false)
            .expect_err("unreadable");
    assert_eq!(e.exit, Exit::Failed);
    assert!(e.message.contains("cannot read script"), "{}", e.message);
}

/// ⚠ The `ok`/`error` keys are the MCP tool's, byte for byte, because the two surfaces answer
/// one question off one compile path.
#[test]
fn the_check_document_spells_ok_and_error_the_way_the_agent_surface_does() {
    let doc: serde_json::Value = serde_json::from_str(&check_json("s.rhai", None, 2)).unwrap();
    assert_eq!(doc["ok"], serde_json::json!(true));
    assert_eq!(doc["error"], serde_json::Value::Null);
    assert_eq!(doc["params"], serde_json::json!(2), "the COUNT, never the list");
}

/// The wrapper keeps every name and adds no separator a reader would mistake for one.
#[test]
fn the_name_wrapper_loses_nothing() {
    let names: Vec<String> = (0..40).map(|i| format!("name_{i}")).collect();
    let text = wrap_names(&names, 40, "  ");
    for n in &names {
        assert!(text.contains(n), "the wrapper dropped `{n}`");
    }
    assert!(!text.contains(",,"), "a doubled separator: {text}");
    assert!(text.lines().all(|l| l.starts_with("  ")), "every line is indented: {text}");
    assert!(!text.trim_end().ends_with(','), "the last name carries no trailing comma");
}
