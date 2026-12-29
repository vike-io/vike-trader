//! `crate::diagnostics` on canned cargo output: the rows read off cargo's JSON, and the one path rewrite.

use std::path::PathBuf;

use serde_json::json;
use vike_utility::errors::{DiagnosticSeverity, SourceDiagnostic};

use super::*;
use crate::render::RefusalBuilderBuild;

/// The box's directories, as a deployed builder holds them.
const BUILDS: &str = "/srv/box/user/project/builds";
const SDKS: &str = "/srv/box/user/project/vendor/vike-strategy-source";
const CARGO_HOME: &str = "/srv/box/user/.cargo";

/// One `compiler-message` line of `cargo build --message-format=json`.
fn message(
    level: &str,
    code: Option<&str>,
    text: &str,
    file: &str,
    line: u32,
    rendered: &str,
) -> String {
    json!({
        "reason": "compiler-message",
        "package_id": "path+file:///srv/box/user/project/builds/sdk-3/work-0123abcd#strategy_file@0.1.0",
        "message": {
            "rendered": rendered,
            "level": level,
            "message": text,
            "code": code.map(|code| json!({ "code": code, "explanation": null })),
            "spans": [
                { "file_name": "elsewhere.rs", "line_start": 1, "column_start": 1, "is_primary": false },
                { "file_name": file, "line_start": line, "column_start": 9, "is_primary": true }
            ],
            "children": []
        }
    })
    .to_string()
}

/// A failed build of one strategy file: an unknown name in the file, a type error whose note points into the
/// installed SDK's source and a crate of the registry, and a warning; cargo's own lines on stderr.
fn failed_build() -> (String, String) {
    let sdk_file = format!("{SDKS}/sdk-3/crates/vike-rust-strategy/src/guest.rs");
    let registry_file = format!(
        "{CARGO_HOME}/registry/src/index.crates.io-1949cf8c6b5b557f/itoa-1.0.15/src/lib.rs"
    );
    let stdout = [
        json!({ "reason": "compiler-artifact", "package_id": "itoa" }).to_string(),
        message(
            "error",
            Some("E0425"),
            "cannot find value `x` in this scope",
            "src/strategy.rs",
            12,
            "error[E0425]: cannot find value `x` in this scope\n  --> src/strategy.rs:12:9\n   |\n12 |     let y = x / 2;\n   |             ^ not found in this scope\n\n",
        ),
        message(
            "error",
            Some("E0308"),
            "mismatched types",
            "src/strategy.rs",
            20,
            &format!(
                "error[E0308]: mismatched types\n  --> src/strategy.rs:20:9\n   |\n20 |     f(1)\n   |       ^ expected `&str`, found integer\n   |\nnote: function defined here\n  --> {sdk_file}:40:8\n   |\n   = note: see {registry_file}\n   = note: and /usr/lib/gcc/x86_64-linux-gnu/14/crtbegin.o\n   = help: https://doc.rust-lang.org/error_codes/E0308.html\n\n"
            ),
        ),
        message("warning", None, "unused variable: `z`", "src/strategy.rs", 3, "warning: unused variable: `z`\n"),
        message("failure-note", None, "aborting", "src/strategy.rs", 1, "error: aborting due to 2 previous errors\n"),
        "not json at all".to_string(),
    ]
    .join("\n");
    let stderr = format!(
        "   Compiling strategy_file v0.1.0 ({BUILDS}/sdk-3/work-0123abcd)\nerror: could not compile `strategy_file` (lib) due to 2 previous errors\n"
    );
    (stdout, stderr)
}

/// The paths of the box above, for the strategy file `trend/momentum.rs`.
fn paths() -> UserPaths {
    UserPaths {
        source: UserSource::Strategy("trend/momentum.rs".to_string()),
        builds: vec![PathBuf::from(BUILDS), PathBuf::from("/tmp/vike-rust-strategy-build")],
        sdk_trees: Vec::new(),
        sdk_shelves: vec![PathBuf::from(SDKS)],
        cargo_home: Some(PathBuf::from(CARGO_HOME)),
    }
}

/// No field of a row holds an absolute path, nor any part of the box's own prefix.
fn assert_no_box_path(what: &str) {
    for leak in ["/srv/", "/usr/", "/tmp/", "user/project"] {
        assert!(!what.contains(leak), "{leak:?} left in:\n{what}");
    }
}

#[test]
fn the_rows_are_cargos_json_fields_and_the_text_is_rustcs_rendering_in_order() {
    let (stdout, stderr) = failed_build();
    let failure =
        compile_failure(stdout.as_bytes(), stderr.as_bytes(), Some("pub fn events() {}\n"));
    let row = |severity, line, message: &str, code: Option<&str>| SourceDiagnostic {
        file: Some("src/strategy.rs".to_string()),
        line: Some(line),
        column: Some(9),
        severity,
        message: message.to_string(),
        code: code.map(str::to_string),
    };
    assert_eq!(
        failure.rows,
        vec![
            row(
                DiagnosticSeverity::Error,
                12,
                "cannot find value `x` in this scope",
                Some("E0425")
            ),
            row(DiagnosticSeverity::Error, 20, "mismatched types", Some("E0308")),
            row(DiagnosticSeverity::Warning, 3, "unused variable: `z`", None),
        ]
    );
    // cargo's `Compiling` line, then every message as rustc rendered it, then cargo's closing line.
    let compiling = failure.text.find("   Compiling").expect("cargo's line");
    let first = failure.text.find("error[E0425]").expect("rustc's first message");
    let aborting = failure.text.find("error: aborting").expect("rustc's last message");
    let closing = failure.text.find("error: could not compile").expect("cargo's closing line");
    assert!(compiling < first && first < aborting && aborting < closing, "{}", failure.text);
    assert!(failure.text.contains("12 |     let y = x / 2;\n"), "{}", failure.text);
}

#[test]
fn a_strategys_error_in_the_template_sits_on_the_line_declaring_its_entry() {
    let stdout =
        message("error", Some("E0061"), "wrong arguments", "src/lib.rs", 30, "error[E0061]\n");
    let source = "//! a strategy\nuse vike_model::Strategy;\n\npub fn events(p: &Params) {}\n";
    let failure = compile_failure(stdout.as_bytes(), b"", Some(source));
    assert_eq!(failure.rows[0].file.as_deref(), Some("src/strategy.rs"));
    assert_eq!((failure.rows[0].line, failure.rows[0].column), (Some(4), Some(1)));
    // A study has no entry line: its template's error stays where rustc put it.
    let failure = compile_failure(stdout.as_bytes(), b"", None);
    assert_eq!(
        (failure.rows[0].file.as_deref(), failure.rows[0].line),
        (Some("src/lib.rs"), Some(30))
    );
}

/// A `vector` whose signature does not fit is rustc's error at the template's call of it: the row sits on the
/// file's `pub fn vector` line, and the contract follows rustc's and cargo's text as a `hint:` line. An entry's
/// error on another line of the template keeps the entry's line and draws no such hint.
#[test]
fn a_vectors_error_in_the_template_sits_on_its_line_and_states_the_contract() {
    let call = format!(
        "        let signals: Option<Vec<u8>> = {{ let signals: Vec<Signal> = {}; Some(signals) }};",
        crate::render::VECTOR_CALL
    );
    let at_the_call = |level: &str, text: &str| {
        json!({
            "reason": "compiler-message",
            "message": {
                "rendered": "error[E0308]: mismatched types\n",
                "level": level,
                "message": "mismatched types",
                "code": { "code": "E0308", "explanation": null },
                "spans": [{
                    "file_name": "src/lib.rs", "line_start": 640, "column_start": 70, "is_primary": true,
                    "text": [{ "text": text, "highlight_start": 70, "highlight_end": 99 }]
                }],
                "children": []
            }
        })
        .to_string()
    };
    let source = "pub fn events(p: &Params) {}\n\npub fn vector(bars: &[Bar]) -> Vec<f64> {}\n";
    let stderr = b"error: could not compile `strategy_file` (lib) due to 1 previous error\n";
    let failure = compile_failure(at_the_call("error", &call).as_bytes(), stderr, Some(source));
    assert_eq!(failure.rows[0].file.as_deref(), Some("src/strategy.rs"));
    assert_eq!((failure.rows[0].line, failure.rows[0].column), (Some(3), Some(1)));
    let hint = failure.text.find("hint: a strategy file's `pub fn vector`").expect("the contract");
    assert!(failure.text.find("error: could not compile").is_some_and(|closing| closing < hint));
    assert!(failure.text.contains("-> Vec<vike_tactics::signal::Signal>"), "{}", failure.text);

    // The entry's own error, a warning at the call, and a study's template: no contract line.
    let entry =
        at_the_call("error", "        > = build_entry(strategy::events::<HostBroker>, &params);");
    let failure = compile_failure(entry.as_bytes(), stderr, Some(source));
    assert_eq!(failure.rows[0].line, Some(1), "the entry's line");
    assert!(!failure.text.contains("hint:"), "{}", failure.text);
    let warned = compile_failure(at_the_call("warning", &call).as_bytes(), stderr, Some(source));
    assert!(!warned.text.contains("hint:"), "{}", warned.text);
    let study = compile_failure(at_the_call("error", &call).as_bytes(), stderr, None);
    assert_eq!(study.rows[0].line, Some(640), "a study's template error stays where rustc put it");
    assert!(!study.text.contains("hint:"), "{}", study.text);
}

#[test]
fn a_cargo_that_failed_before_compiling_answers_its_own_words() {
    let failure = compile_failure(b"", b"error: failed to parse manifest", Some(""));
    assert_eq!(failure, CompileFailure::from("error: failed to parse manifest\n"));
}

#[test]
fn the_rewrite_leaves_no_path_of_the_box_and_names_the_users_file() {
    let (stdout, stderr) = failed_build();
    let failure = compile_failure(stdout.as_bytes(), stderr.as_bytes(), Some(""));
    let RefusalBuilderBuild::Compile { diagnostics } =
        paths().refusal(RefusalBuilderBuild::Compile { diagnostics: failure })
    else {
        panic!("a compile stays a compile");
    };
    let text = &diagnostics.text;
    assert_no_box_path(text);
    for row in &diagnostics.rows {
        assert_no_box_path(&format!("{row:?}"));
        assert_eq!(row.file.as_deref(), Some("trend/momentum.rs"));
    }
    for shown in [
        "  --> trend/momentum.rs:12:9\n",
        "   Compiling strategy_file v0.1.0 (<build>)\n",
        "  --> <sdk>/crates/vike-rust-strategy/src/guest.rs:40:8\n",
        "   = note: see <registry>/itoa-1.0.15/src/lib.rs\n",
        "   = note: and <server>/14/crtbegin.o\n",
        "   = help: https://doc.rust-lang.org/error_codes/E0308.html\n",
        // rustc's snippet is the source's own words, its `/` included.
        "12 |     let y = x / 2;\n",
    ] {
        assert!(text.contains(shown), "{shown:?} not in:\n{text}");
    }
}

/// A snippet of the user's own file is their words, a path in them included; a snippet of any other file (the
/// rendered manifest cargo lints after a failed build, whose `path =` lines name this machine's folders) is
/// rewritten like any other line.
#[test]
fn a_snippet_of_the_users_file_is_theirs_and_one_of_the_manifest_is_rewritten() {
    let text = format!(
        "error[E0308]: mismatched types\n --> src/strategy.rs:4:5\n  |\n4 |     let p = \"/data/in.csv\";\n  |\n\
         warning: unused dependency `vike-arbitrage`\n   --> Cargo.toml:150:1\n    |\n\
         150 | vike-arbitrage = {{ path = \"{SDKS}/sdk-3/crates/vike-arbitrage\" }}\n    |\n"
    );
    let shown = paths().text(&text);
    for kept in [
        " --> trend/momentum.rs:4:5\n",
        "4 |     let p = \"/data/in.csv\";\n",
        "150 | vike-arbitrage = { path = \"<sdk>/crates/vike-arbitrage\" }\n",
    ] {
        assert!(shown.contains(kept), "{kept:?} not in:\n{shown}");
    }
    assert_no_box_path(&shown);
}

#[test]
fn each_root_has_its_placeholder_and_the_longest_root_wins() {
    let paths = UserPaths {
        sdk_trees: vec![PathBuf::from("/home/dev/vike")],
        builds: vec![
            PathBuf::from("/home/dev/vike/target/builds"),
            PathBuf::from("/tmp/vike-rust-strategy-build"),
        ],
        ..paths()
    };
    let (shelved, checkout) = (
        format!("{SDKS}/sdk-4/crates/x/src/lib.rs"),
        format!("{CARGO_HOME}/git/checkouts/x/src/lib.rs"),
    );
    for (raw, shown) in [
        ("/home/dev/vike/crates/vike-model/src/lib.rs", "<sdk>/crates/vike-model/src/lib.rs"),
        ("/home/dev/vike/target/builds/sdk-dev/work-ab/src/strategy.rs", "trend/momentum.rs"),
        ("/home/dev/vike/target/builds/sdk-dev/work-ab/src/lib.rs", "<build>/src/lib.rs"),
        ("/home/dev/vike/target/builds/sdk-dev/f/0a.so", "<build>/sdk-dev/f/0a.so"),
        ("/tmp/vike-rust-strategy-build/sdk-dev/work-ab", "<build>"),
        (shelved.as_str(), "<sdk>/crates/x/src/lib.rs"),
        (checkout.as_str(), "<registry>/git/checkouts/x/src/lib.rs"),
        ("/etc/passwd", "<server>/etc/passwd"),
        ("/a", "<server>/a"),
        ("src/strategy.rs", "trend/momentum.rs"),
        ("src/lib.rs", "src/lib.rs"),
    ] {
        assert_eq!(paths.path(raw), shown, "{raw}");
    }
}

#[test]
fn a_studys_files_are_named_by_their_own_names() {
    let paths = UserPaths { source: UserSource::Study, ..paths() };
    assert_eq!(paths.path("src/study/signals.rs"), "signals.rs");
    assert_eq!(
        paths.path(&format!("{BUILDS}/sdk-3/work-ab-study/src/study/my_study.rs")),
        "my_study.rs"
    );
    assert_eq!(paths.text("  --> src/study/signals.rs:3:1\n"), "  --> signals.rs:3:1\n");
}

#[test]
fn every_variant_naming_a_box_path_is_rewritten_and_a_peers_own_string_is_not() {
    let paths = paths();
    let io = RefusalBuilderBuild::Io { why: format!("creating {BUILDS}/sdk-3/f: No space left") };
    assert_eq!(
        paths.refusal(io),
        RefusalBuilderBuild::Io { why: "creating <build>/sdk-3/f: No space left".to_string() }
    );
    let no_artifact = RefusalBuilderBuild::NoArtifact {
        crate_name: "strategy_file".to_string(),
        dir: format!("{BUILDS}/sdk-3/work-ab/target/release"),
    };
    assert_eq!(
        paths.refusal(no_artifact),
        RefusalBuilderBuild::NoArtifact {
            crate_name: "strategy_file".to_string(),
            dir: "<build>/target/release".to_string(),
        }
    );
    let invalid = RefusalBuilderBuild::InvalidPath { path: "/etc/passwd.rs".to_string() };
    assert_eq!(paths.refusal(invalid.clone()), invalid);
}
