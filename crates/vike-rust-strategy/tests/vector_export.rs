//! **A strategy file's `vector` export, from the file to the host** (sdk-24: `template/lib.rs.in`'s
//! `vike_strategy_vector`, `vike_rust_strategy::host::vector`), each file built by the REAL builder from the REAL
//! template and loaded by this host's loader, as `load_refusals.rs`'s template probes are (not `#[ignore]`d: CI
//! runs it).
//!
//! - a file that states `vector` hands the host its signals, one byte a bar, exactly the function's own;
//! - a file that states none answers "none", and so does an artifact of a template older than the export
//!   (`load_refusals.rs`'s `a_well_formed_strategy_file_loads_successfully`, the hand-written `good`);
//! - another number of signals than bars, a panic and a params document that does not parse are each refused at
//!   the host in words, and the file stays callable;
//! - a `vector` of another return type or arity is refused at its BUILD: rustc's own error, placed on the file's
//!   `pub fn vector` line, with the contract in a `hint:` line.
//!
//! ONE test, its builds one after another: every `render::build_strategy_file` caller owns a builds directory
//! under `CARGO_TARGET_TMPDIR` and all of them share one locked work directory, so a test a build would compile
//! nothing more and wait on its siblings.

use std::path::PathBuf;

use vike_marketdata::Bar;
use vike_rust_strategy::host::{self, VectorError};
use vike_rust_strategy::loader;
use vike_strategy_builder::render::{self, RefusalBuilderBuild};
use vike_tactics::signal::Signal;

/// The fixture compiled INTO this binary, its `vector` called directly: the signals the artifact's are held to.
/// Its `events` is the strategy file's entry, the builder's half, so it goes unused in this binary.
#[allow(dead_code)]
#[path = "fixtures/vector_export/level_signals.rs"]
mod level_signals;

/// The SAME bytes the module above was compiled from, handed to the builder.
const WITH_VECTOR: &str = include_str!("fixtures/vector_export/level_signals.rs");

/// A file that states no `vector`: its events alone.
const WITHOUT_VECTOR: &str = r#"
use vike_marketdata::Bar;
use vike_model::{OrderBroker, Strategy};

pub struct Idle;

impl<B: OrderBroker> Strategy<B> for Idle {
    fn on_bar(&mut self, _broker: &mut B, _bar: &Bar) {}
}

pub fn events<B: OrderBroker + 'static>(
    _params: &vike_model::params::Params,
) -> Box<dyn Strategy<B> + Send> {
    Box::new(Idle)
}
"#;

/// [`WITHOUT_VECTOR`] with a `vector` that answers closes, not signals.
const WRONG_RETURN: &str = r#"
pub fn vector(bars: &[Bar], _params: &vike_model::params::Params) -> Vec<f64> {
    bars.iter().map(|bar| bar.close).collect()
}
"#;

/// [`WITHOUT_VECTOR`] with a `vector` that takes the bars alone.
const WRONG_ARITY: &str = r#"
pub fn vector(bars: &[Bar]) -> Vec<vike_tactics::signal::Signal> {
    bars.iter().map(|_| vike_tactics::signal::Signal::Hold).collect()
}
"#;

/// `src` built as the strategy file `name` by the real builder, against this checkout (SDK dev).
fn build(src: &str, name: &str) -> Result<PathBuf, RefusalBuilderBuild> {
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("vector-export-strategy-file");
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let child_env = render::child_env(&std::env::vars().collect());
    render::build_strategy_file(
        src,
        name,
        &out_dir,
        &workspace_root,
        &cargo,
        &child_env,
        render::Profile::of_this_binary(),
        &render::CargoHomePin::disabled(),
    )
}

/// `src` built and loaded: its vtable.
fn loaded(src: &str, name: &str) -> host::StrategyVTableAbi {
    let so = build(src, name).unwrap_or_else(|e| panic!("the template must build {name}:\n{e}"));
    let file = loader::load(&so)
        .unwrap_or_else(|e| panic!("the artifact the builder just produced must load: {e}"));
    file.vtable
}

/// The 1-based line of `src` that starts with `start`.
fn line_of(src: &str, start: &str) -> u32 {
    let at = src.lines().position(|line| line.starts_with(start)).expect("the line");
    u32::try_from(at + 1).expect("a line number")
}

/// `src`'s build is refused as a compile failure whose error `code` sits on the file's `pub fn vector` line, in
/// rustc's own words and with the contract's `hint:` line.
fn refused_at_its_build(src: &str, name: &str, code: &str) {
    let refused = build(src, name).expect_err("a `vector` of another signature builds nothing");
    let RefusalBuilderBuild::Compile { diagnostics } = &refused else {
        panic!("{name}: refused, but not as a compile failure: {refused}")
    };
    let text = &diagnostics.text;
    assert!(text.contains(&format!("error[{code}]")), "{name}: rustc's own error:\n{text}");
    assert!(
        text.contains("hint: ") && text.contains("-> Vec<vike_tactics::signal::Signal>"),
        "{name}: the contract in words:\n{text}"
    );
    let row = diagnostics
        .rows
        .iter()
        .find(|row| row.code.as_deref() == Some(code))
        .unwrap_or_else(|| panic!("{name}: a row for {code}: {:?}", diagnostics.rows));
    assert_eq!(
        (row.file.as_deref(), row.line),
        (Some("src/strategy.rs"), Some(line_of(src, "pub fn vector("))),
        "{name}: the error sits on the line that declares the file's `vector`"
    );
}

#[test]
fn a_files_vector_reaches_the_host_one_byte_a_bar_or_is_refused_in_words() {
    // Every kind of signal among them: long, short, close, hold (no volume), long.
    let bars = [
        Bar::ohlcv(60_000, 100.0, 101.5, 99.5, 101.0, 4.0),
        Bar::ohlcv(120_000, 101.0, 101.0, 98.5, 99.0, 3.0),
        Bar::ohlcv(180_000, 99.0, 100.5, 98.0, 100.0, 2.0),
        Bar::ohlcv(240_000, 100.0, 105.5, 100.0, 105.0, 0.0),
        Bar::ohlcv(300_000, 105.0, 105.0, 100.0, 100.5, 1.0),
    ];
    let bytes = |params_toml: &str| -> Vec<u8> {
        let params: vike_model::params::Params = toml::from_str(params_toml).expect("a document");
        level_signals::vector(&bars, &params).into_iter().map(Signal::byte).collect()
    };

    // A file that states `vector`: the host reads exactly the function's own signals, under each params table.
    let with = loaded(WITH_VECTOR, "vector_level_signals.rs");
    assert_eq!(bytes(""), [1, 2, 3, 0, 1], "the fixture's own signals: every kind");
    assert_eq!(host::vector(&with, &bars, ""), Ok(Some(bytes(""))));
    let raised = "level = 100.75\n";
    assert_eq!(bytes(raised), [1, 2, 2, 0, 2], "the params reach the function");
    assert_eq!(host::vector(&with, &bars, raised), Ok(Some(bytes(raised))));
    assert_eq!(host::vector(&with, &[], ""), Ok(Some(Vec::new())), "no bars, no signals");

    // Another number of signals than bars, a panic and an unparsable document: refused in words, and the file
    // answers again after each.
    let long = host::vector(&with, &bars, "extra = 2\n").expect_err("seven signals for five bars");
    assert_eq!(long, VectorError::Length { given: 7, bars: 5 });
    assert!(long.to_string().contains("7 signals for 5 bars"), "{long}");
    assert_eq!(host::vector(&with, &bars, "panics = true\n"), Err(VectorError::Failed));
    assert_eq!(host::vector(&with, &bars, "level = = 1\n"), Err(VectorError::Failed));
    assert_eq!(
        host::vector(&with, &bars, ""),
        Ok(Some(bytes(""))),
        "callable after a caught panic"
    );

    // It is still a strategy on the event route: created and destroyed as any file.
    let handle = (with.create)("".as_ptr(), 0, "{}".as_ptr(), 2);
    assert!(!handle.is_null(), "the same file builds its strategy for the events");
    (with.destroy)(handle);

    // A file that states none answers "none".
    let without = loaded(WITHOUT_VECTOR, "vector_none.rs");
    assert_eq!(host::vector(&without, &bars, ""), Ok(None));

    // Another return type, another arity: refused at the build, on the file's own line.
    let wrong_return = format!("{WITHOUT_VECTOR}{WRONG_RETURN}");
    refused_at_its_build(&wrong_return, "vector_wrong_return.rs", "E0308");
    let wrong_arity = format!("{WITHOUT_VECTOR}{WRONG_ARITY}");
    refused_at_its_build(&wrong_arity, "vector_wrong_arity.rs", "E0061");
}
