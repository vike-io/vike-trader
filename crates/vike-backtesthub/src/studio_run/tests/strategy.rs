//! The strategy files' lookup directory and their listing's `edited` mark (the Studio pipeline's runs went with
//! its verbs, the research-cloud plan's row 5.4).

use std::path::PathBuf;

use crate::studio_run::strategy::strategy_files_dir_from;
use crate::studio_run::strategy_files_dir;

/// [`strategy_files_dir`] resolves the PROJECT's `user_data/strategy-builds`, which is where the builder
/// service's artifacts land and therefore the only place the host may look.
///
/// ⚠ **The leaf assertion alone could not fail for its stated reason**, and that is what this
/// test used to be: both branches of [`strategy_files_dir`] end in `user_data/strategy-builds`, so a WALK
/// that resolved nothing — the fallback, a bare relative path — passed it identically to a
/// walk that found the project. The distinguishing property is ABSOLUTENESS plus the PROJECT
/// ROOT: only the resolved branch answers an absolute path under the project this test runs
/// in. Both are asserted, and the sibling below drives the FALLBACK branch through the same
/// function so the two are shown to differ rather than assumed to.
#[test]
fn the_strategy_file_lookup_directory_is_the_resolved_projects_user_data_strategy_files() {
    let dir = strategy_files_dir();
    let rendered = dir.to_string_lossy().replace('\\', "/");
    assert!(rendered.ends_with("user_data/strategy-builds"), "{rendered}");
    // The resolved branch, distinguished from the fallback: an ABSOLUTE path whose parent
    // chain is the project this test runs in. A `cargo test -p` runs with the CWD at the
    // crate directory, so a walk that found nothing would answer the bare relative literal.
    assert!(
        dir.is_absolute(),
        "the walk must have RESOLVED a project, not fallen through to the relative default: \
             {rendered}"
    );
    let cwd = std::env::current_dir().expect("cwd");
    assert!(
        cwd.starts_with(dir.parent().and_then(std::path::Path::parent).expect("<project>")),
        "the resolved project must be an ANCESTOR of the working directory: {rendered} vs {}",
        cwd.display()
    );
}

/// ...and BOTH branches of [`strategy_files_dir_from`], driven through the production function.
///
/// ⚠ **The fallback assertion used to sit behind an `if let Some(..)`**, so on any box where
/// the resolver answered — which is every box — it asserted nothing at all, and the sibling
/// above claimed the fallback was "exercised separately below" when it was exercised by
/// nothing. It cannot be made unconditional through the filesystem: the walk climbs to `/`
/// and no test can promise that no ancestor of a temp directory carries a project marker.
/// `None` is the one input that reaches the fallback on every box, which is why
/// [`strategy_files_dir_from`] takes the working directory as a parameter.
#[test]
fn both_branches_of_the_strategy_file_directory_resolution_are_reachable_and_differ() {
    // THE FALLBACK, unconditionally: no working directory, so nothing to walk from.
    let fallback = strategy_files_dir_from(None);
    assert_eq!(fallback, PathBuf::from("user_data").join("strategy-builds"));
    assert!(!fallback.is_absolute(), "the fallback is the bare relative default: {fallback:?}");

    // THE RESOLVED BRANCH, over a planted project — an ABSOLUTE answer under that project.
    let tmp = tempfile::tempdir().expect("scratch");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    std::fs::create_dir_all(a.join("settings")).expect("plant marker a");
    std::fs::create_dir_all(b.join("settings")).expect("plant marker b");
    let ra = strategy_files_dir_from(Some(&a));
    let rb = strategy_files_dir_from(Some(&b));
    assert_eq!(ra, a.join("user_data").join("strategy-builds"));
    assert!(ra.is_absolute());

    // The two branches genuinely differ, and the resolver is a FUNCTION OF ITS START PATH:
    // two projects cannot answer one directory, which is what stops a run loading a strategy file
    // from one project while writing its run into another.
    assert_ne!(ra, fallback, "the two branches must not produce the same answer");
    assert_ne!(ra, rb, "two projects must not share one strategy file directory");
}

/// The user's folder (`users/local/strategies`) comes first and the library behind it: the list shows a
/// library file the user holds no copy of, unmarked, and the user's edited copy marked `edited`; a read
/// falls back to the library; a save lands in the user's folder and leaves the library as it is.
#[test]
fn the_users_folder_comes_first_then_the_library_and_a_save_lands_in_the_users() {
    use vike_paths::state_path::{
        LOCAL_USER_ID, PROJECT_STRATEGIES_DIR, library_strategies_dir, user_home,
    };
    let project = tempfile::tempdir().expect("scratch");
    let library = library_strategies_dir(project.path());
    let mine =
        user_home(project.path(), LOCAL_USER_ID).expect("a plain id").join(PROJECT_STRATEGIES_DIR);
    for (dir, file, text) in [
        (&library, "buy_hold.rhai", "let x = 1;\n"),
        (&library, "other.rhai", "let y = 1;\n"),
        (&mine, "buy_hold.rhai", "let x = 2;\n"),
    ] {
        std::fs::create_dir_all(dir).expect("its folder");
        std::fs::write(dir.join(file), text).expect("the file");
    }
    let files = crate::studio_run::StrategyFiles::hub(vike_strategy::file::scan::StrategyRoots {
        mine: mine.clone(),
        library: Some(library.clone()),
    });
    let listed: Vec<(String, bool)> =
        files.listing().into_iter().map(|f| (f.file, f.edited)).collect();
    assert_eq!(
        listed,
        [("buy_hold.rhai".to_string(), true), ("other.rhai".to_string(), false)],
        "the user's edited copy is marked; the library file is listed once, unmarked"
    );
    assert_eq!(
        files.read_text("other.rhai").as_deref(),
        Ok("let y = 1;\n"),
        "read from the library"
    );
    files.save_text("other.rhai", "let y = 2;\n").expect("saved");
    assert_eq!(std::fs::read_to_string(mine.join("other.rhai")).unwrap(), "let y = 2;\n");
    assert_eq!(std::fs::read_to_string(library.join("other.rhai")).unwrap(), "let y = 1;\n");
    let no_library = crate::studio_run::StrategyFiles::hub(
        vike_strategy::file::scan::StrategyRoots::mine_only(mine),
    );
    assert!(no_library.listing().iter().all(|f| !f.edited), "no library, no mark");
}

/// A Studio DRAFT's save prunes the drafts folder (`vike_strategy::file::draft::prune_drafts`): old drafts past the
/// kept count go, the one just saved and a file of the user's stay, and the listing shows no draft.
#[test]
fn a_drafts_save_prunes_old_drafts_and_the_listing_shows_none() {
    use std::time::{Duration, SystemTime};
    use vike_strategy::file::draft::{DRAFTS_FOLDER, DRAFTS_KEPT, draft_of};

    let root = tempfile::tempdir().expect("scratch");
    let drafts = root.path().join(DRAFTS_FOLDER);
    std::fs::create_dir_all(&drafts).expect("the drafts folder");
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    for i in 0..DRAFTS_KEPT + 3 {
        let path = drafts.join(format!("{i:016x}.rhai"));
        std::fs::write(&path, "fn on_bar(strategy) {}\n").expect("an old draft");
        let file = std::fs::File::options().write(true).open(&path).expect("open");
        file.set_modified(long_ago + Duration::from_secs(i as u64)).expect("stamp");
    }
    std::fs::write(root.path().join("mine.rhai"), "fn on_bar(strategy) {}\n").expect("a user file");
    let files = crate::studio_run::StrategyFiles::hub(
        vike_strategy::file::scan::StrategyRoots::mine_only(root.path().to_path_buf()),
    );

    let draft = draft_of("fn on_bar(strategy) {}\n", &[]).expect("a draft");
    files.save_text(&draft.file, &draft.text).expect("saved");
    assert_eq!(std::fs::read_dir(&drafts).expect("the folder").count(), DRAFTS_KEPT);
    assert!(root.path().join(&draft.file).is_file(), "the draft just saved stays");
    let listed: Vec<String> = files.listing().into_iter().map(|f| f.file).collect();
    assert_eq!(listed, ["mine.rhai"]);
}

/// **A build state crosses as its mirror, in the same words** (backtesthub protocol 10): every
/// `StrategyFileBuildState` becomes the `StrategyFileBuildWire` of its variant, whose `Display` is the scan's, so a
/// reader that shows the words (the MCP's `state.build`) shows today's and the Studio colours by the variant.
#[test]
fn a_build_state_crosses_as_its_mirror_in_the_same_words() {
    use vike_backtesthub_client::proto::StrategyFileBuildWire;
    use vike_strategy::file::scan::StrategyFileBuildState;
    let sha256 = "0123456789abcdef".repeat(4);
    let states = [
        (StrategyFileBuildState::NotBuilt, StrategyFileBuildWire::NotBuilt),
        (
            StrategyFileBuildState::Built { sha256: sha256.clone() },
            StrategyFileBuildWire::Built { sha256: sha256.clone() },
        ),
        (
            StrategyFileBuildState::BuildFailed { message: "error[E0425]".to_string() },
            StrategyFileBuildWire::BuildFailed { message: "error[E0425]".to_string() },
        ),
        (
            StrategyFileBuildState::CannotRunHere { why: "no sandbox".to_string() },
            StrategyFileBuildWire::CannotRunHere { why: "no sandbox".to_string() },
        ),
    ];
    for (state, wire) in states {
        let words = state.to_string();
        let crossed = crate::studio_run::strategy::build_wire(state);
        assert_eq!(crossed, wire);
        assert_eq!(crossed.to_string(), words);
    }
}
