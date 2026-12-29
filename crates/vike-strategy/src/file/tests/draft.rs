//! [`crate::file::draft`]: a Studio's unsaved Rhai buffer written as a file it can run, a backtest only.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use vike_paths::scratch::ScratchDir;

use crate::file::StrategyFileHeader;
use crate::file::draft::{DRAFT_KEPT_FOR, DRAFTS_FOLDER, DRAFTS_KEPT, draft_of, prune_drafts};
use crate::file::scan::StrategyFileLanguage;
use crate::file::{ParamType, StrategyFileFill, StrategyFileRunsOn};

const BUFFER: &str = "let fast = param(\"fast\", 5.0);\nfn on_bar(strategy) {}\n";

fn header_of(text: &str) -> StrategyFileHeader {
    StrategyFileHeader::parse_file(text, StrategyFileLanguage::Rhai)
        .expect("the draft's header parses")
}

/// A buffer with no header gets one: a backtest only, each key the run hands it declared a number, a cost key left
/// out (every file has them); the buffer follows byte for byte; the name is the text's own hash, so the same buffer
/// at the same keys is the same file, and another text another file.
#[test]
fn a_headerless_buffer_is_a_backtest_only_file_declaring_its_keys() {
    let draft = draft_of(BUFFER, &["fast", "slow", "commission"]).expect("a draft");
    let header = header_of(&draft.text);
    assert_eq!(header.strategy.runs_on, StrategyFileRunsOn::Backtest);
    let declared: Vec<&str> = header.params.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(declared, ["fast", "slow"]);
    assert!(header.params.iter().all(|(_, p)| p.r#type == ParamType::Number));
    assert!(draft.text.ends_with(BUFFER), "the buffer is unchanged below its header");
    let name = draft.file.strip_prefix(&format!("{DRAFTS_FOLDER}/")).expect("in the drafts folder");
    let hex = name.strip_suffix(".rhai").expect("a .rhai file");
    assert!(hex.len() == 16 && hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()));
    assert_eq!(draft_of(BUFFER, &["fast", "slow", "commission"]).expect("again"), draft);
    assert_ne!(draft_of(BUFFER, &["fast"]).expect("other keys").file, draft.file);
}

/// The trade size is declared as the `size` param, `type = "size"`, whether the run hands it `size` or a grid axis of
/// it (`size.order_units`): the name the backtest judges a size axis by, never the axis's own spelling.
#[test]
fn a_size_key_or_a_size_axis_declares_the_size_param() {
    for keys in [&["size.order_units"][..], &["size"], &["size", "size.order_units", "size.atr"]] {
        let header = header_of(&draft_of(BUFFER, keys).expect("a draft").text);
        let declared: Vec<&str> = header.params.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(declared, ["size"], "{keys:?}");
        assert_eq!(header.param("size").map(|p| p.r#type), Some(ParamType::Size), "{keys:?}");
    }
}

/// A buffer WITH a header keeps its declarations and words, its `runs_on` written over (a draft is never mounted), and
/// gains only the keys it did not declare; one whose header the file would be refused for is refused in those words.
#[test]
fn a_buffers_own_header_is_kept_but_never_its_runs_on() {
    let own = "//! ```toml\n//! [strategy]\n//! runs_on = \"live\"\n//! why = \"a test\"\n//! fill = \"close\"\n\
               //! [params.fast]\n//! type = \"integer\"\n//! range = [1, 50]\n//! ```\n";
    let draft = draft_of(&format!("{own}{BUFFER}"), &["fast", "slow"]).expect("a draft");
    let header = header_of(&draft.text);
    assert_eq!(header.strategy.runs_on, StrategyFileRunsOn::Backtest, "never the buffer's live");
    assert_eq!(header.strategy.fill, StrategyFileFill::Close, "its own words kept");
    let fast = header.param("fast").expect("its own declaration");
    assert_eq!(fast.r#type, ParamType::Integer, "its own type kept");
    assert_eq!(header.param("slow").map(|p| p.r#type), Some(ParamType::Number));

    let pinned = "//! ```toml\n//! [strategy]\n//! sdk = 3\n//! ```\n";
    let refused =
        draft_of(&format!("{pinned}{BUFFER}"), &[]).expect_err("a .rhai file pins no SDK");
    assert!(refused.contains("sdk"), "{refused}");
    let unclosed =
        draft_of("//! ```toml\n//! [strategy]\nfn on_bar() {}\n", &[]).expect_err("unclosed");
    assert!(unclosed.contains("not closed"), "{unclosed}");
}

/// Write `relative` under `root` and stamp its modification time `age` before `now`.
fn stamped(root: &Path, relative: &str, now: SystemTime, age: Duration) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    fs::write(&path, "fn on_bar(strategy) {}\n").expect("write");
    fs::File::options()
        .write(true)
        .open(&path)
        .expect("open")
        .set_modified(now - age)
        .expect("stamp");
}

fn draft_name(i: usize) -> String {
    format!("{DRAFTS_FOLDER}/{i:016x}.rhai")
}

/// A save keeps the newest [`DRAFTS_KEPT`] drafts and removes an older one only past [`DRAFT_KEPT_FOR`]; "now" is the
/// saved draft's own stamp. Nothing but a draft-named file of `drafts/` is ever touched, a second save removes nothing
/// more, and a save of a file that is not a draft prunes nothing.
#[test]
fn a_save_keeps_the_newest_drafts_and_removes_only_old_draft_files() {
    let scratch =
        ScratchDir::create_in(&std::env::temp_dir(), "strategy-drafts-prune").expect("scratch");
    let root = scratch.path().join("strategies");
    let saved = draft_name(999);
    stamped(
        &root,
        &saved,
        SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000),
        Duration::ZERO,
    );
    let now = fs::metadata(root.join(&saved)).expect("saved").modified().expect("stamp");
    let old = |i: usize| DRAFT_KEPT_FOR + Duration::from_secs(60 * (i as u64 + 1));
    for i in 0..DRAFTS_KEPT + 5 {
        stamped(&root, &draft_name(i), now, old(i));
    }
    let bystanders = [
        format!("{DRAFTS_FOLDER}/notes.rhai"),
        format!("{DRAFTS_FOLDER}/deeper/{:016x}.rhai", 7),
        draft_name(3).replace(DRAFTS_FOLDER, "trend"),
    ];
    for path in &bystanders {
        stamped(&root, path, now, old(1_000));
    }

    assert_eq!(
        prune_drafts(&root, "trend/momentum.rhai").expect("not a draft"),
        Vec::<String>::new()
    );
    let mut removed = prune_drafts(&root, &saved).expect("pruned");
    removed.sort();
    // 26 drafts: the saved one and the 19 youngest old ones stay, the 6 oldest go.
    let mut oldest: Vec<String> = (DRAFTS_KEPT - 1..DRAFTS_KEPT + 5).map(draft_name).collect();
    oldest.sort();
    assert_eq!(removed, oldest);
    let left = fs::read_dir(root.join(DRAFTS_FOLDER)).expect("the folder").count();
    assert_eq!(left, DRAFTS_KEPT + 2, "the 20 kept, `notes.rhai` and the `deeper` folder");
    for path in &bystanders {
        assert!(
            root.join(path).exists(),
            "{path} is not a draft of the folder and is never removed"
        );
    }
    assert_eq!(prune_drafts(&root, &saved).expect("again"), Vec::<String>::new());
}

/// A draft past [`DRAFTS_KEPT`] that is younger than [`DRAFT_KEPT_FOR`] stays: a running job may still read it.
#[test]
fn a_draft_younger_than_a_job_may_run_is_kept_whatever_the_count() {
    let scratch =
        ScratchDir::create_in(&std::env::temp_dir(), "strategy-drafts-young").expect("scratch");
    let root = scratch.path().join("strategies");
    let saved = draft_name(999);
    stamped(
        &root,
        &saved,
        SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000),
        Duration::ZERO,
    );
    let now = fs::metadata(root.join(&saved)).expect("saved").modified().expect("stamp");
    for i in 0..DRAFTS_KEPT * 2 {
        stamped(
            &root,
            &draft_name(i),
            now,
            DRAFT_KEPT_FOR - Duration::from_secs(60 * (i as u64 + 1)),
        );
    }
    assert_eq!(prune_drafts(&root, &saved).expect("pruned"), Vec::<String>::new());
    assert_eq!(
        fs::read_dir(root.join(DRAFTS_FOLDER)).expect("the folder").count(),
        DRAFTS_KEPT * 2 + 1
    );
}
