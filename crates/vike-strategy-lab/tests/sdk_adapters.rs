//! **Every adapter of this boundary builds its SDK at the SDK's REAL tag, and the artifact loads here**
//! (decision 0296's verdict 8, "an ABI change (to check the adapters)", the owner's yes of 2026-11-20).
//!
//! For each adapter this binary carries (`vike_rust_strategy::sdk::built_in_adapters`, compiled in from this
//! checkout's `crates/vike-rust-strategy/adapters/sdk-N/`, as a deployed vike carries its own): the tag
//! `sdk-N` is read out of git (fetched from `origin` when the checkout lacks it), its strategy closure packed
//! into a snapshot as `scripts/package_strategy_source.sh` packs one (the root manifest and lock, and the
//! crates the strategy template reaches, at that tag) with its marker, and the adapter's marker held to that
//! tree's boundary as this vike hashes it (`vike_rust_strategy::sdk::usable`'s comparison). Beside it, a
//! snapshot that holds THIS checkout's boundary, the glue's source. Then one fixture file pinned to
//! SDK N is resolved as the daemon resolves it (`vike_strategy_builder::render::InstalledSdks`), built through
//! the adapter (`vike_strategy_builder::render`'s `Adapted`), loaded by this host's loader (its
//! compatibility record must state this boundary) and RUN: it places, re-prices and pulls through this host's broker
//! and hears every error a strategy hears as the host lent it (`heard_as_sent`), and its `vector` answers what its
//! SDK's own template knows of the export ("none" for an SDK cut before sdk-24). A missing tag, an adapter recording
//! another boundary, a refusal, a failed build, a refused load or a value heard otherwise is red, in words.
//!
//! **When it runs.** It is a test of this crate, the strategy lab, which a pull request plans only when a
//! changed file is strategy-visible: the lab, the strategy boundary or an adapter
//! (`xtask/src/ci/tables/roster.rs`'s `STRATEGY_SURFACE_TREES`, `xtask/src/ci/selection.rs`'s
//! `strategy_lab_touched`); and on every `push` run.
//!
//! **What it costs.** One small fixture per adapter. The snapshots live under this crate's
//! `CARGO_TARGET_TMPDIR` and the builds under the builder's scratch root, both at FIXED paths and written only
//! where their bytes change, so a runner that kept them builds warm (an SDK's closure compiles once). A runner
//! keeps them between jobs, so a snapshot folder another commit left is emptied and every marker written
//! afresh; each SDK's locked crates are fetched before its offline build, as the daemon fetches them; and the
//! artifacts are deleted once loaded (their work directory stays).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use vike_rust_strategy::sdk::{self, SdkAdapter, SdkMarker, TemplateKind};
use vike_strategy_builder::render::{self, InstalledSdks, Profile};

/// What of `vike-rust-strategy` a snapshot holding this boundary needs: the glue the builder copies, and its
/// manifest, which the glue's is read off.
const HOST_PARTS: [&str; 7] =
    ["build.rs", "build", "src", "template", "tests/boundary", "adapters", "Cargo.toml"];

fn checkout() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// `git` at this checkout, its stdout; a failure is `Err` with git's words.
fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(checkout())
        .args(args)
        .output()
        .map_err(|e| format!("git {args:?} could not run: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// The commit tagged `tag`, fetched from `origin` when this checkout lacks it.
fn tagged(tag: &str) -> String {
    let commit = format!("refs/tags/{tag}^{{commit}}");
    if let Ok(sha) = git(&["rev-parse", "--verify", "--quiet", &commit]) {
        return sha.trim().to_string();
    }
    let refspec = format!("refs/tags/{tag}:refs/tags/{tag}");
    let fetched = git(&["fetch", "--quiet", "origin", &refspec]);
    git(&["rev-parse", "--verify", "--quiet", &commit]).map(|sha| sha.trim().to_string()).unwrap_or_else(
        |_| {
            panic!(
                "this checkout holds an adapter for {tag} (crates/vike-rust-strategy/adapters/{tag}/), and the \
                 tag {tag} is neither here nor fetchable ({}): fetch the tags, or retire the adapter",
                fetched.err().unwrap_or_default()
            )
        },
    )
}

/// Extract `paths` of `tag`'s tree into `into` (emptied first).
fn extract(tag: &str, paths: &[&str], into: &Path) {
    let _ = fs::remove_dir_all(into);
    fs::create_dir_all(into).expect("the extraction folder");
    let tar = into.with_extension("tar");
    let mut args = vec!["archive".to_string(), "--format=tar".to_string()];
    args.push(format!("--output={}", tar.display()));
    args.push(format!("refs/tags/{tag}"));
    args.push("--".to_string());
    args.extend(paths.iter().map(|p| (*p).to_string()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    git(&args).unwrap_or_else(|e| panic!("packing {tag}'s tree: {e}"));
    let untar = Command::new("tar").arg("-xf").arg(&tar).arg("-C").arg(into).status();
    assert!(untar.is_ok_and(|s| s.success()), "unpacking {tag}'s tree from {}", tar.display());
    let _ = fs::remove_file(&tar);
}

/// Copy the file or folder `from` to `to`, writing a file only where its bytes differ (cargo's mtimes stay).
fn mirror(from: &Path, to: &Path) {
    if from.is_dir() {
        for entry in fs::read_dir(from).expect("a folder to copy").flatten() {
            mirror(&entry.path(), &to.join(entry.file_name()));
        }
        return;
    }
    let bytes = fs::read(from).expect("a file to copy");
    if fs::read(to).is_ok_and(|held| held == bytes) {
        return;
    }
    fs::create_dir_all(to.parent().expect("a parent")).expect("the folder");
    fs::write(to, bytes).expect("the copy");
}

/// Install SDK `number` from its tag under `sdk_root`, as the packer packs it, and answer its marker.
fn install_tagged(sdk_root: &Path, number: u32, work: &Path) -> SdkMarker {
    let tag = format!("sdk-{number}");
    let commit = tagged(&tag);
    // The manifests first, to walk the tag's own closure; then that closure whole.
    let manifests = work.join(format!("{tag}-manifests"));
    extract(
        &tag,
        &["Cargo.toml", ":(glob)crates/**/Cargo.toml", "crates/vike-rust-strategy/template"],
        &manifests,
    );
    // Both strategy kinds' crates, as the packer packs them: the fixture names no network and compiles the plain
    // kind's alone, and the prefetch below fetches each kind an adapted SDK serves (the ONNX one's too).
    let crates = sdk::closure(&manifests, TemplateKind::StrategyOnnx);
    let tree = work.join(&tag);
    let mut paths = vec!["Cargo.toml", "Cargo.lock"];
    paths.extend(crates.iter().map(String::as_str));
    extract(&tag, &paths, &tree);
    let snapshot = sdk::snapshot_dir(sdk_root, number);
    // The folder survives between runs (a runner keeps `target/`): one another commit left, an earlier
    // host snapshot of the same number say, or one with no marker, is emptied, never written over.
    if SdkMarker::read(&snapshot).map_or(snapshot.exists(), |held| held.commit != commit) {
        fs::remove_dir_all(&snapshot).expect("a stale snapshot folder");
    }
    mirror(&tree, &snapshot);
    // Written afresh every run: the marker states this binary's interface version too, which a bump moves.
    let _ = fs::remove_file(snapshot.join(sdk::SDK_MARKER_FILE));
    let marker =
        SdkMarker::of_snapshot(&snapshot, number, &commit, vike_rust_strategy::abi::ABI_VERSION);
    marker.write(&snapshot).unwrap_or_else(|e| panic!("{tag}'s marker: {e}"));
    let _ = fs::remove_dir_all(&manifests);
    let _ = fs::remove_dir_all(&tree);
    marker
}

/// Install SDK `number` as the one holding THIS checkout's boundary (the glue's source).
fn install_host(sdk_root: &Path, number: u32) {
    let dir = sdk::snapshot_dir(sdk_root, number);
    let _ = fs::remove_dir_all(&dir);
    let crate_dir = Path::new(sdk::RUST_STRATEGY_CRATE_DIR);
    for part in HOST_PARTS {
        mirror(&checkout().join(crate_dir).join(part), &dir.join(crate_dir).join(part));
    }
    // The root manifest: the glue reads there the versions its crate's `workspace = true` lines pin.
    mirror(&checkout().join("Cargo.toml"), &dir.join("Cargo.toml"));
    let marker =
        SdkMarker::of_snapshot(&dir, number, "this checkout", vike_rust_strategy::abi::ABI_VERSION);
    assert_eq!(marker.boundary_hash, sdk::BOUNDARY_HASH, "the host's snapshot holds this boundary");
    marker.write(&dir).expect("the host's marker");
}

/// The fixture, on the API every SDK inside the window has: the live maker's shape where it meets the boundary
/// (`strategies/market_making/spread_maker.rs`: it rests a limit, re-prices it and pulls it by the id its place
/// returned, and hears its order events). Every error it hears it hands straight back through `deny`, so the host
/// reads what the file read: its SDK's `vike_errors` and this host's compared value for value ([`heard_as_sent`]). It
/// saves and loads its state, as the maker does: the errors it heard and its first quote's price.
const FIXTURE: &str = r#"//! The adapter check's fixture (`crates/vike-strategy-lab/tests/sdk_adapters.rs`).
//! ```toml
//! [strategy]
//! sdk = SDK_NUMBER
//! ```
use vike_marketdata::Bar;
use vike_model::{OrderBroker, OrderEvent, OrderEventKind, OrderPlacement, OrderStrategyId, Strategy, SymbolId};

pub struct Maker {
    quote: Option<OrderStrategyId>,
    heard: u32,
    price: f64,
}

impl<B: OrderBroker> Strategy<B> for Maker {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        match self.quote.take() {
            None => {
                self.price = bar.close - 1.0;
                let order = OrderPlacement::Limit { price: self.price };
                self.quote = Some(broker.place(SymbolId::OWN, "bid", 1, 1.0, order, false));
            }
            Some(quote) => {
                broker.modify(quote, Some(2.0), Some(bar.close - 2.0), None);
                broker.cancel(quote);
            }
        }
    }

    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        let error = match event.kind {
            OrderEventKind::Rejected { error, .. }
            | OrderEventKind::Denied { error, .. }
            | OrderEventKind::ModifyDenied { error, .. }
            | OrderEventKind::ModifyRejected { error } => Some(error.written()),
            OrderEventKind::Canceled { error, .. } => error.map(vike_errors::NestedError::written),
            OrderEventKind::Accepted | OrderEventKind::Expired | OrderEventKind::Filled => None,
        };
        if let Some(error) = error {
            self.heard += 1;
            broker.deny(SymbolId::OWN, "heard", 1.0, error);
        }
    }

    fn save_state(&self) -> Option<vike_model::StrategyState> {
        vike_model::StrategyState::of(&(self.heard, self.price)).ok()
    }

    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        let (heard, price) = state.read::<(u32, f64)>().map_err(vike_model::StrategyStateRefusal::new)?;
        (self.heard, self.price) = (heard, price);
        Ok(())
    }
}

pub fn events<B: OrderBroker + 'static>(
    _params: &vike_model::params::Params,
) -> Box<dyn Strategy<B> + Send> {
    Box::new(Maker { quote: None, heard: 0, price: 0.0 })
}

/// Long on every bar: the file's vector export since sdk-24, and a function of the file's own before it.
pub fn vector(
    bars: &[Bar],
    _params: &vike_model::params::Params,
) -> Vec<vike_tactics::signal::Signal> {
    vec![vike_tactics::signal::Signal::Long; bars.len()]
}
"#;

/// [`FIXTURE`] pinned to SDK `number`.
fn fixture(number: u32) -> String {
    FIXTURE.replace("SDK_NUMBER", &number.to_string())
}

/// **SDK `number`'s fixture, loaded here, runs as the live maker does and hears its errors as this host sent them**
/// (the sdk-12 adapter's claim, the typed list param spec §5.5): through this host's broker it rests one limit,
/// re-prices it and pulls it by the id the place answered; then it hears the order events a strategy hears today,
/// each kind that carries an error, with every param kind but a list (none reaches a strategy:
/// `vike_rust_strategy::host::StrategyFileHost`'s `on_order_event` asserts it) and a carried error, and hands each
/// back through `deny`: the host reads back exactly what it lent, so the file's own `vike_errors` (its SDK's) read
/// every value, and no hook failed. Its STATE crosses both ways: the bytes its SDK's `StrategyState` saved read into
/// this host's types, and a state this host encoded (our types' numbers since decision 0296's amendment of 2026-12-20;
/// a plain tuple's bytes are the same either way) loads into the file, which saves back what it loaded.
fn heard_as_sent(number: u32, vtable: vike_rust_strategy::host::StrategyVTableAbi) {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    use vike_model::events::{CancelCause, RejectCause};
    use vike_model::strategy::OrderBrokerMock;
    use vike_model::{
        OrderEvent, OrderEventKind as K, OrderStrategyIds, RefusalOrderDenial, Strategy,
    };
    let mut strategy: Box<dyn Strategy<OrderBrokerMock>> =
        Box::new(vike_rust_strategy::host::StrategyFileHost::new(vtable, "", "{}"));
    let mut broker = OrderBrokerMock::default();
    let bar = vike_marketdata::Bar::ohlcv(60_000, 100.0, 100.5, 99.5, 100.0, 10.0);
    strategy.on_bar(&mut broker, &bar);
    strategy.on_bar(&mut broker, &bar);
    let quote = OrderStrategyIds::default().mint();
    assert_eq!(broker.placed.len(), 1, "SDK {number}: one limit rests");
    assert_eq!(
        broker.modified,
        vec![(quote, Some(2.0), Some(98.0))],
        "SDK {number}: re-priced by its id"
    );
    assert_eq!(broker.cancelled, vec![quote], "SDK {number}: pulled by its id");

    let venue = ErrorCode::new(
        ErrorId(0x5eed),
        &[
            ParamValue::Venue(vike_model::Venue::Bybit.code()),
            ParamValue::text("110007: ab not enough for new order"),
            ParamValue::float(0.125),
            ParamValue::Int(-3),
            ParamValue::Uint(u64::MAX),
        ],
    )
    .expect("five params");
    let carried =
        ErrorCode::new(ErrorId(0xca11), &[ParamValue::error(venue), ParamValue::text("ä ✓")])
            .expect("two params");
    // The typed kinds: the glue names each against the SDK's own kit (`vike_rust_strategy::abi`'s `LentError`).
    let typed = ErrorCode::new(
        ErrorId(0x7e57),
        &[
            ParamValue::symbol("BTCUSDT"),
            ParamValue::account("bybit#DEMO"),
            ParamValue::mount("maker-1"),
            ParamValue::order("o-1"),
            ParamValue::Enum(vike_errors::EnumCode(3, 1)),
        ],
    )
    .expect("five params");
    let halted = RefusalOrderDenial::Halted;
    let kinds = [
        K::Accepted,
        K::Rejected {
            error: vike_errors::NestedError::new(venue),
            cause: Some(RejectCause::PostOnlyWouldCross),
        },
        K::Denied { error: vike_errors::NestedError::new(halted.error_code()), denial: halted },
        K::Canceled {
            cause: CancelCause::Refused,
            error: Some(vike_errors::NestedError::new(carried)),
        },
        K::ModifyDenied { error: vike_errors::NestedError::new(carried), denial: halted },
        K::ModifyRejected { error: vike_errors::NestedError::new(venue) },
        K::Rejected { error: vike_errors::NestedError::new(typed), cause: None },
        K::Filled,
    ];
    let mut sent = Vec::new();
    for kind in kinds {
        sent.extend(vike_rust_strategy::abi::order_event_error(&kind));
        let event =
            OrderEvent { order_strategy_id: Some(quote), rebalance_strategy_id: None, kind };
        strategy.on_order_event(&mut broker, &event);
    }
    let heard: Vec<ErrorCode> = broker.denied.iter().map(|(_, error)| *error).collect();
    assert_eq!(heard, sent, "SDK {number}'s file hears every error as this host lent it");
    let saved =
        strategy.save_state().unwrap_or_else(|| panic!("SDK {number}'s file saves a state"));
    let read: (u32, f64) = saved.read().unwrap_or_else(|e| panic!("SDK {number}'s state: {e}"));
    assert_eq!(
        read,
        (sent.len() as u32, 99.0),
        "SDK {number}'s state reads into this host's types"
    );
    let ours = vike_model::StrategyState::of(&(7_u32, 1.5)).expect("encodes");
    strategy
        .load_state(&ours)
        .unwrap_or_else(|e| panic!("SDK {number} loads this host's state: {e}"));
    let back = strategy.save_state().map(|state| state.read::<(u32, f64)>());
    assert_eq!(back, Some(Ok((7, 1.5))), "SDK {number}'s file saves back the state it loaded");
    let failures = strategy.failures();
    assert_eq!(failures.count, 0, "SDK {number}: no hook failed: {:?}", failures.messages);
}

#[test]
fn every_adapter_builds_its_sdk_at_its_tag_and_loads_here() {
    let set = sdk::built_in_adapters();
    assert!(set.broken.is_empty(), "this binary's adapters that do not read: {:?}", set.broken);
    let adapters = set.adapters;
    if adapters.is_empty() {
        eprintln!("no adapter in crates/vike-rust-strategy/adapters/: nothing to check");
        return;
    }
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("sdk-adapters");
    let (sdk_root, work) = (base.join("vike-strategy-source"), base.join("work"));
    // The builds OUTSIDE this checkout: cargo reads every `.cargo/config.toml` above its work directory,
    // which the build jail does not grant inside a checkout.
    let builds = render::scratch_root().join("sdk-adapters-check");
    for adapter in &adapters {
        install_tagged(&sdk_root, adapter.number, &work);
        let tree = sdk::boundary_hash(&sdk::snapshot_dir(&sdk_root, adapter.number));
        assert_eq!(
            adapter.boundary_hash,
            tree,
            "crates/vike-rust-strategy/adapters/sdk-{n}/ADAPTER records the boundary {}, and this vike hashes \
             the tag sdk-{n}'s tree {tree}: correct the adapter's marker",
            adapter.boundary_hash,
            n = adapter.number
        );
    }
    let host = adapters.iter().map(|a| a.number).max().unwrap_or_default() + 1;
    install_host(&sdk_root, host);

    let sdks = InstalledSdks::open(&sdk_root).unwrap_or_else(|e| panic!("the snapshots: {e}"));
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let child_env = render::child_env(&std::env::vars().collect());
    for SdkAdapter { number, .. } in &adapters {
        let text = fixture(*number);
        // The build runs offline, as the builder's does: the crates this SDK locks are fetched first, as the
        // daemon fetches every SDK it serves at its start, never left to what the runner's cargo home holds.
        let snapshot = sdks.resolve(None, render::pin_of(&text)).unwrap_or_else(|e| {
            panic!(
                "a file pinned to SDK {number} is refused on this boundary: {e}\n{}",
                sdks.report().join("\n")
            )
        });
        if let Err(why) = render::prefetch(&snapshot, &cargo, &child_env) {
            eprintln!(
                "SDK {number}: fetching its crates failed, the build reads the cargo home: {why}"
            );
        }
        let artifact = render::build_strategy_file(
            &text,
            &format!("sdk_adapter_check_{number}.rs"),
            &builds,
            &snapshot,
            &cargo,
            &child_env,
            Profile::of_this_binary(),
            &render::CargoHomePin::disabled(),
        )
        .unwrap_or_else(|e| {
            panic!("SDK {number} does not build through its adapter at its tag:\n{e}")
        });
        let loaded = vike_rust_strategy::loader::load(&artifact).unwrap_or_else(|e| {
            panic!(
                "this host refuses the artifact SDK {number} built through its adapter ({}): {e}",
                artifact.display()
            )
        });
        heard_as_sent(*number, loaded.vtable);
        // The fixture states a `vector`. An SDK cut before the export (its own template has no placeholder for it,
        // its `Signal` no byte) still builds, ran its events above, and answers "no `vector`"; one cut with the
        // export answers a byte a bar (1 is `Signal::Long`'s).
        let own_template = snapshot.join(sdk::RUST_STRATEGY_CRATE_DIR).join("template/lib.rs.in");
        let knows = fs::read_to_string(own_template).is_ok_and(|text| text.contains("{{VECTOR}}"));
        let bars = [vike_marketdata::Bar::ohlcv(60_000, 100.0, 100.5, 99.5, 100.0, 10.0)];
        assert_eq!(
            vike_rust_strategy::host::vector(&loaded.vtable, &bars, ""),
            Ok(knows.then(|| vec![1])),
            "SDK {number}'s `vector`, as its own template knows the export"
        );
        eprintln!(
            "SDK {number}: built at its tag through its adapter, loaded and run: {}",
            artifact.display()
        );
        // The artifact's folder goes (the builder's retention never sweeps this root); its work directory
        // beside it stays, so the next run builds warm.
        if let Some(folder) = artifact.parent() {
            fs::remove_dir_all(folder).expect("the check's artifacts");
        }
    }
    let _ = fs::remove_dir_all(&work);
}

/// A snapshot folder an earlier run left is replaced, never refused: one holding another commit's snapshot
/// (here a marker naming another commit, and a file the tag does not have) is emptied first, and one of
/// this tag whose marker another interface version wrote is re-marked. The SDK is an adapter's, or
/// [`RETIRED_SDK`] while this boundary carries none, so it never passes for want of one.
#[test]
fn an_install_over_a_stale_folder_takes_the_tag() {
    let number = sdk::built_in_adapters().adapters.first().map_or(RETIRED_SDK, |a| a.number);
    // A root of its own: nextest runs each test in a process of its own, beside the check above.
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("sdk-adapters-stale");
    let (sdk_root, work) = (base.join("vike-strategy-source"), base.join("work"));
    let snapshot = sdk::snapshot_dir(&sdk_root, number);
    let _ = fs::remove_dir_all(&base);
    let stray = snapshot.join("crates/vike-model/src/stray.rs");
    fs::create_dir_all(stray.parent().expect("a parent")).expect("the stale folder");
    fs::write(&stray, "// left by another commit\n").expect("a stray file");
    let mut stale = SdkMarker::of_snapshot(&snapshot, number, "another commit", 1);
    stale.write(&snapshot).expect("a stale marker");

    let marker = install_tagged(&sdk_root, number, &work);
    assert_eq!(marker.commit, tagged(&format!("sdk-{number}")), "the tag's snapshot");
    assert!(!stray.exists(), "another commit's file is gone");
    assert_eq!(SdkMarker::read(&snapshot).as_ref(), Ok(&marker));

    // The same tag, marked by another interface version (an `ABI_VERSION` bump): re-marked in place.
    let _ = fs::remove_file(snapshot.join(sdk::SDK_MARKER_FILE));
    stale = marker.clone();
    stale.abi_version += 1;
    stale.write(&snapshot).expect("an older binary's marker");
    assert_eq!(install_tagged(&sdk_root, number, &work), marker);
    let _ = fs::remove_dir_all(&base);
}

/// The newest SDK cut before the trading status's interface move (decision 0305, `ABI_VERSION` 16; the owner's "Б" of
/// 2026-11-25), which retired it with no adapter: [`a_file_pinned_to_the_retired_sdk_is_refused_at_its_build`]'s, and
/// the stale-folder install's while this boundary carries no adapter.
const RETIRED_SDK: u32 = 4;

/// The retirement holds at the build (0305's claim for it): a file pinned to SDK [`RETIRED_SDK`], installed from its
/// REAL tag beside a snapshot of THIS boundary, is REFUSED when the build resolves its SDK, in words that say why no
/// adapter carries it (since `ABI_VERSION` 17 its lent closed row is laid out otherwise, `SdkUnusable::RowsMoved`, the
/// first reason `sdk::usable` reads) and name the fix. Nothing is compiled.
#[test]
fn a_file_pinned_to_the_retired_sdk_is_refused_at_its_build() {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("sdk-retired");
    let (sdk_root, work) = (base.join("vike-strategy-source"), base.join("work"));
    install_tagged(&sdk_root, RETIRED_SDK, &work);
    let host = RETIRED_SDK + 1;
    install_host(&sdk_root, host);
    let sdks = InstalledSdks::open(&sdk_root).unwrap_or_else(|e| panic!("the snapshots: {e}"));
    let pinned = fixture(RETIRED_SDK);
    let refused =
        sdks.resolve(None, render::pin_of(&pinned)).expect_err("a retired SDK builds nothing");
    let words = refused.to_string();
    assert!(
        words.contains(&format!("SDK {RETIRED_SDK}"))
            && (words.contains("no adapter") || words.contains("lends in place otherwise"))
            && words.contains(&format!("--to {host}")),
        "{words}"
    );
    let _ = fs::remove_dir_all(&base);
}
