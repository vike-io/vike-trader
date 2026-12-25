//! A live or demo daemon runs only a FROZEN SDK (decision 0296): a build against the builder's
//! development tree is refused there in words with the fix (`crate::config::sandboxed::frozen_for_live`),
//! and a paper daemon or a numbered SDK runs.

use crate::config::OpenRefusal;
use crate::config::sandboxed::frozen_for_live;

#[test]
fn a_live_daemon_refuses_a_development_trees_build_and_names_the_fix() {
    let Err(OpenRefusal::Refused(why)) = frozen_for_live("trend/momentum.rs", true, None) else {
        panic!("a development tree's build on a live daemon is refused for good");
    };
    assert_eq!(
        vike_utility::errors::Declared::declared_id(&why),
        Some("tradehub.profile.strategy.development_sdk_on_live"),
        "the mount row's id"
    );
    let why = why.to_string();
    assert!(why.starts_with("strategy file trend/momentum.rs: NOT RUNNING:"), "{why}");
    assert!(why.contains("not a numbered SDK") && why.contains("--sdk-root"), "{why}");
    assert!(why.contains("paper daemon"), "the other way out is named: {why}");
}

/// `held_sdk`/`hold_sdk` over a `.rs` file whose header is `header`, on a mount of bybit `BTCUSDT.P`, live or not.
fn held_case(
    header: &str,
    live: bool,
    settings: Option<&std::path::Path>,
    built: Option<u32>,
) -> (Result<Option<u32>, OpenRefusal>, Result<(), OpenRefusal>) {
    use crate::config::sandboxed::{SandboxOpen, held_sdk, hold_sdk};
    let header = vike_strategy::file::StrategyFileHeader::parse(header).expect("a header");
    let mount =
        vike_tradehub_core::MountPlacement::new(vike_model::Venue::Bybit, "BTCUSDT.P", 1000.0, 0.1);
    let params = vike_model::params::Params::default();
    let request = SandboxOpen {
        strategies: std::path::Path::new("strategies"),
        file: "trend/live.rs",
        path: std::path::Path::new("strategies/trend/live.rs"),
        source: "",
        sha256: "",
        header: &header,
        params: &params,
        mount: &mount,
        maker_round_trip_commission: None,
        live,
    };
    let held = held_sdk(&request, settings);
    let kept = hold_sdk(&request, settings, held.clone().ok().flatten(), built);
    (held, kept)
}

// The node's live gate is what holds a mount (`SandboxOpen::live`), never the header's `runs_on`.
const UNPINNED: &str = "//! ```toml\n//! [strategy]\n//! ```\n";
const PINNED: &str = "//! ```toml\n//! [strategy]\n//! sdk = 3\n//! ```\n";

/// **A live-traded file builds on a FIXED SDK** (the owner's ruling of 2026-12-10): a live mount whose file pins
/// none asks for nothing at its first build and records the SDK the build answered; from then on it asks for that
/// SDK, and a build of another one is refused for good, never run (no silent move). A file's own pin is its SDK, a
/// paper mount is held to nothing, and neither records anything.
#[test]
fn a_live_mount_is_held_to_the_sdk_it_first_built_on() {
    let store = tempfile::tempdir().expect("tempdir");
    vike_secrets::plant_settings_rows(store.path(), &vike_secrets::StoredSettings::default())
        .expect("a store");
    let settings = Some(store.path());

    let (held, kept) = held_case(UNPINNED, true, settings, Some(7));
    assert_eq!(held, Ok(None), "nothing recorded yet: the first build asks for none");
    assert_eq!(kept, Ok(()), "and records SDK 7");
    let (held, kept) = held_case(UNPINNED, true, settings, Some(7));
    assert_eq!(held, Ok(Some(7)), "every later build asks for SDK 7");
    assert_eq!(kept, Ok(()));
    let (_, moved) = held_case(UNPINNED, true, settings, Some(8));
    let Err(OpenRefusal::Refused(why)) = moved else { panic!("another SDK is refused: {moved:?}") };
    assert_eq!(
        vike_utility::errors::Declared::declared_id(&why),
        Some("tradehub.profile.strategy.other_sdk_than_held")
    );
    assert!(why.to_string().contains("SDK 7") && why.to_string().contains("migrate"), "{why}");

    let (held, kept) = held_case(PINNED, true, settings, Some(3));
    assert_eq!((held, kept), (Ok(None), Ok(())), "a pinned file's pin is its SDK");
    let (held, kept) = held_case(UNPINNED, false, settings, Some(9));
    assert_eq!((held, kept), (Ok(None), Ok(())), "a paper mount is held to nothing");
    assert_eq!(
        vike_secrets::mount_sdk::read_mount_sdks(store.path()).expect("read").len(),
        1,
        "only the live unpinned mount recorded its SDK"
    );
}

/// **A live mount's SDK store that does not answer** holds the build back (asked again), never builds on a guess.
#[test]
fn a_held_sdk_the_store_cannot_answer_is_asked_again() {
    let store = tempfile::tempdir().expect("tempdir");
    let db = vike_secrets::db_path_in(store.path());
    std::fs::create_dir_all(db.parent().expect("a parent")).expect("mkdir");
    std::fs::write(&db, b"this is not an sqlite database, and it is there")
        .expect("a damaged store");
    let (held, _) = held_case(UNPINNED, true, Some(store.path()), Some(7));
    assert!(matches!(held, Err(OpenRefusal::BuilderUnanswered(_))), "{held:?}");
}

/// **A `.rs` mount's refusal shows ONE id, the one it carries**: the sandboxed child's declared refusal and the
/// builder client's show through the profile's carriers (`RefusalTradehubMountProfile::SandboxNotRunning`, `BuilderUnanswered`),
/// their words bare inside, and free words (a model run that cannot be read) show the carrier's own id.
#[test]
fn a_sandboxed_mounts_refusal_shows_the_id_it_carries() {
    use crate::refusals::RefusalTradehubMountProfile::{BuilderUnanswered, SandboxNotRunning};
    use vike_utility::errors::CarriedRefusal;
    let file = || "trend/momentum.rs".to_string();
    let child = CarriedRefusal::new(
        Some("strategy.sandbox.not_created".into()),
        "refused: `trend/momentum.rs` did not build from its params and mount facts".into(),
    );
    assert_eq!(
        SandboxNotRunning { file: file(), why: child }.carried().rendered(),
        "error [strategy.sandbox.not_created]: strategy file trend/momentum.rs: NOT RUNNING: refused: \
         `trend/momentum.rs` did not build from its params and mount facts"
    );
    assert_eq!(
        SandboxNotRunning { file: file(), why: "model run `r1` cannot be read".into() }.rendered(),
        "error [tradehub.profile.strategy.not_running]: strategy file trend/momentum.rs: NOT RUNNING: model run \
         `r1` cannot be read"
    );
    let unanswered = BuilderUnanswered {
        file: file(),
        why: CarriedRefusal::new(
            Some("strategy.builder.unreachable".into()),
            "connect to the strategy builder failed: connection refused".into(),
        ),
    };
    assert_eq!(unanswered.shown_id(), "strategy.builder.unreachable");
    assert_eq!(
        unanswered.id().word(),
        "tradehub.profile.strategy.builder_unanswered",
        "its type stays its own"
    );
}

/// The SDK a `.rs` file's build answered (`BuildOk`'s `sdk`, through `SandboxOpened::sdk`) is what the journal
/// records for its mount (`JournalStrategyFile::sdk`, decision 0296's verdict 3); a `.rhai` file records none.
#[test]
fn a_built_files_sdk_is_what_its_journal_record_names() {
    use crate::config::{ProfileDaemon, SandboxOpen, SandboxOpened};
    use vike_strategy_lab::makers::spread_maker::SpreadMaker;
    let dir = super::strategies();
    let built_on_four = |_: &SandboxOpen<'_>| -> Result<SandboxOpened, String> {
        Ok(SandboxOpened {
            strategy: vike_tradehub_core::StrategyHosted::InProcess(Box::new(SpreadMaker::new(
                1.0, 0.5,
            ))),
            echo: Vec::new(),
            remote: None,
            sdk: Some(4),
        })
    };
    let profile = |file: &str| {
        ProfileDaemon::from_toml_str(&format!(
            "venue = \"hyperliquid\"\nsymbol = \"BTC\"\n[strategy]\nfile = \"{file}\"\n"
        ))
        .expect("a profile")
    };
    let rust = profile("grid.rs").resolve_mount_with(dir.path(), false, &built_on_four);
    assert_eq!(rust.expect("the .rs file mounts").strategy_file().sdk, Some(4));
    let rhai = profile("buy_hold.rhai").resolve_mount_with(dir.path(), false, &built_on_four);
    assert_eq!(rhai.expect("the .rhai file mounts").strategy_file().sdk, None);
}

#[test]
fn a_numbered_sdk_runs_live_and_a_paper_daemon_runs_either() {
    assert_eq!(frozen_for_live("trend/momentum.rs", true, Some(3)), Ok(()));
    assert_eq!(frozen_for_live("trend/momentum.rs", false, None), Ok(()));
    assert_eq!(frozen_for_live("trend/momentum.rs", false, Some(3)), Ok(()));
}
