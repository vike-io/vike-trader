//! The gallery-born strategy files' contract (plan 2b, C3; the strategy gallery's own tests, moved to
//! the files): every one builds from empty params; its header runs it on paper with no key and a
//! `[run]` the lab reads, except the files that look into the future, which run in a backtest only and
//! say so (`looks_into_the_future/`, decision 0271's amendment); every file that opens with a licence
//! header is one of them and every one opens with an allowed one; no file names a collection or a
//! competitor outside its notices; the licence files ship beside them; none calls a platform
//! transcendental, and none names what makes two runs of it differ (a hash map's order, the wall
//! clock, the machine, process-wide state).
//!
//! Reads `strategies/` at RUN time: a tree without it (the public mirror until the shipped set is
//! published there) skips loudly. The files themselves compile in this crate's library.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use vike_model::params::Params;
use vike_strategy::file::{StrategyFileHeader, StrategyFileRunsOn};
use vike_strategy_lab::{gallery, gallery_file};
use vike_utility::libm_walk::{banned_needles, cfg_test_ranges};

// A gallery file's backtest over a store with no properties record: the tick its kept row lends.
#[path = "gallery/kept_tick.rs"]
mod kept_tick;

/// The SPDX lines a gallery-born file may open with (decision 0269 item 4: GPL never, nothing unlisted).
const LICENCES: [&str; 4] = [
    "// SPDX-License-Identifier: Apache-2.0",
    "// SPDX-License-Identifier: Apache-2.0 AND MPL-2.0",
    "// SPDX-License-Identifier: MPL-2.0",
    "// SPDX-License-Identifier: MIT",
];

const CHANGED: &str = "// Changed: rewritten by hand in Rust for vike.";

/// `strategies/` at the repository root, or `None` (with the reason printed) on a tree without it.
fn root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    if root.is_dir() {
        Some(root)
    } else {
        eprintln!("SKIPPED: {} is absent from this tree", root.display());
        None
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every `.rs` under `root`, as its path relative to it with `/`, sorted.
fn rust_files(root: &Path) -> Vec<String> {
    let (mut out, mut stack) = (Vec::new(), vec![root.to_path_buf()]);
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
            let path = entry.expect("a readable directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let rel = path.strip_prefix(root).expect("under the root");
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

/// The licence header: every line before the first empty one.
fn licence_header(text: &str) -> Vec<&str> {
    text.lines().take_while(|l| !l.is_empty()).collect()
}

#[test]
fn every_file_builds_from_empty_params_and_its_path_is_unique_and_in_order() {
    for pair in gallery::FILES.windows(2) {
        assert!(
            pair[0].path < pair[1].path,
            "{:?} must sort before {:?}",
            pair[0].path,
            pair[1].path
        );
    }
    let stems: BTreeSet<&str> = gallery::FILES
        .iter()
        .map(|e| Path::new(e.path).file_stem().and_then(|s| s.to_str()).expect("a stem"))
        .collect();
    assert_eq!(stems.len(), gallery::FILES.len(), "two files share a stem");
    // The list is the folder's, written at build time (`build.rs`), so it states no count: the licence
    // test below holds it equal to the folder's licensed files.
    assert!(root().is_none() || !gallery::FILES.is_empty(), "the build wrote an empty gallery");
    for entry in gallery::FILES {
        let _rule = (entry.rule)(&Params::default());
        assert!(entry.path.split('/').count() == 2, "{} is not <category>/<name>.rs", entry.path);
    }
}

/// The folder of the files that read an input's whole series, the bars still to come (decision 0271's
/// amendment): each runs in a backtest only, its `why` saying it looks into the future.
const LOOKS_AHEAD: &str = "looks_into_the_future/";

#[test]
fn every_header_runs_on_paper_with_no_key_and_the_lab_reads_its_run() {
    let Some(root) = root() else { return };
    let mut ahead = 0;
    for &gallery::GalleryFileEntry { path, .. } in gallery::FILES {
        let header = StrategyFileHeader::parse(&read(&root.join(path)))
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        if path.starts_with(LOOKS_AHEAD) {
            ahead += 1;
            assert_eq!(header.strategy.runs_on, StrategyFileRunsOn::Backtest, "{path}");
            let why = header.strategy.why.as_deref().unwrap_or_default();
            assert!(why.starts_with("looks into the future: "), "{path}'s why: {why:?}");
        } else {
            assert_eq!(header.strategy.runs_on, StrategyFileRunsOn::Paper, "{path}");
            assert!(
                header.strategy.why.is_none(),
                "{path} argues live: the owner decides live per rule"
            );
        }
        assert!(
            header.params.iter().all(|(key, _)| key == "size"),
            "{path} declares a key; no gallery rule reads one but its trade size, `[params.size]`"
        );
        let stem = Path::new(path).file_stem().and_then(|s| s.to_str()).expect("a stem");
        let file =
            gallery_file(&root, stem).unwrap_or_else(|| panic!("{stem} is not found by its stem"));
        assert_eq!(file.path, path);
        let run = header.run.unwrap_or_default();
        assert_eq!(
            (
                file.run.bound_exits,
                file.run.stacked_closes,
                file.run.fills_a_day,
                file.run.touch_at_market
            ),
            (run.bound_exits, run.stacked_closes, run.fills_a_day, run.touch_at_market),
            "{path}"
        );
    }
    assert!(gallery_file(&root, "no_such_rule").is_none(), "an absent stem is none");
    assert_eq!(ahead, 6, "the six files that look into the future");
}

/// A file opening with a licence header of its own is one of the gallery's, and every one of the
/// gallery's opens with an allowed SPDX line and carries the statement of change, before the first
/// empty line.
#[test]
fn every_licensed_file_is_the_gallerys_and_carries_an_allowed_licence_header() {
    let Some(root) = root() else { return };
    let licensed: Vec<String> = rust_files(&root)
        .into_iter()
        .filter(|rel| read(&root.join(rel)).starts_with("// SPDX-License-Identifier:"))
        .collect();
    let files: Vec<String> = gallery::FILES.iter().map(|e| e.path.to_string()).collect();
    assert_eq!(licensed, files, "the files with a licence header are not the gallery's");
    for path in &files {
        let text = read(&root.join(path));
        let header = licence_header(&text);
        assert!(
            header.first().is_some_and(|l| LICENCES.contains(l)),
            "{path} does not open with an allowed SPDX line ({LICENCES:?})"
        );
        assert!(header.iter().any(|l| l.starts_with(CHANGED)), "{path} lacks {CHANGED:?}");
    }
}

#[test]
fn the_licence_files_ship_non_empty_beside_them() {
    let Some(root) = root() else { return };
    for name in ["NOTICE", "LICENSE-APACHE-2.0.txt", "LICENSE-MPL-2.0.txt", "LICENSE-MIT"] {
        assert!(!read(&root.join(name)).trim().is_empty(), "{name} is empty");
    }
}

/// The collection or competitor name `text` carries, by the naming rule's list (no file name, code or
/// doc carries one; the licence notices a file opens with keep theirs verbatim). A link names its
/// site, so it is passed over.
fn banned_word(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().filter(|w| !w.contains("://")).collect();
    let words = words.join(" ");
    for stem in ["pine", "pyne"] {
        let starts_a_word = |(at, _): (usize, &str)| {
            !words[..at].chars().next_back().is_some_and(|c| c.is_ascii_lowercase())
        };
        if words.match_indices(stem).any(starts_a_word) {
            return Some(stem);
        }
    }
    const NAMES: [&str; 12] = [
        "tradingview",
        "quantconnect",
        "metatrader",
        "ninjatrader",
        "multicharts",
        "amibroker",
        "prorealtime",
        "backtrader",
        "freqtrade",
        "3commas",
        "cryptohopper",
        "trendspider",
    ];
    if let Some(name) = NAMES.into_iter().find(|n| words.contains(n)) {
        return Some(name);
    }
    words.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "wild").then_some("wild")
}

#[test]
fn no_file_names_a_collection_or_a_competitor_outside_its_notices() {
    assert_eq!(banned_word("a rule from x_pine"), Some("pine"), "the check finds one");
    assert_eq!(banned_word("a spine, see https://www.tradingview.com/x"), None, "a link passes");
    let Some(root) = root() else { return };
    for &gallery::GalleryFileEntry { path, .. } in gallery::FILES {
        assert_eq!(banned_word(path), None, "the file name {path}");
        let text = read(&root.join(path));
        for line in text.lines().skip_while(|l| !l.is_empty()) {
            if let Some(word) = banned_word(line) {
                panic!("{path} names {word:?} outside its notices: {line}");
            }
        }
    }
}

/// Every shipped `.rs` calls no platform transcendental: `libm::log` for `.ln()`, `libm::pow` for
/// `.powf()`, a multiplication for a square (decision 0032). A file's numbers decide orders, so they
/// must be the same on every platform. The needles' blind spots are
/// `vike_utility::libm_walk::banned_needles`'; a file's `#[cfg(test)]` items (the taker files carry
/// their twins' unit tests) are skipped by `vike_utility::libm_walk::cfg_test_ranges`, each asserted closed.
#[test]
fn no_file_calls_a_platform_transcendental() {
    let Some(root) = root() else { return };
    let banned = banned_needles();
    let files = rust_files(&root);
    assert!(files.len() >= gallery::FILES.len(), "the scan read {} files", files.len());
    let mut found = Vec::new();
    for rel in &files {
        let text = read(&root.join(rel));
        let lines: Vec<&str> = text.lines().collect();
        let test_items = cfg_test_ranges(&lines);
        for &(start, _, closed) in &test_items {
            assert!(closed, "{rel}: the test item opening at line {} never closes", start + 1);
        }
        let in_test =
            |i: usize| test_items.iter().any(|&(start, end, _)| (start..end).contains(&i));
        for (i, line) in lines.iter().enumerate() {
            let code = line.trim_start();
            if !in_test(i)
                && !code.starts_with("//")
                && banned.iter().any(|pat| line.contains(pat.as_str()))
            {
                found.push(format!("  {rel}:{} {code}", i + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "a strategy file takes its transcendentals from the `libm` crate (`libm::log`, `libm::pow`, ...) and a square \
         as a multiplication (decision 0032):\n{}",
        found.join("\n")
    );
}

/// What makes two runs of one strategy file differ, as the names a file reaches it by, each source with why it is
/// refused. The SDK's own wall-clock items are `vike_model::time::clock::WALL_CLOCK_READERS`, read beside these.
const UNSTEADY: [(&[&str], &str); 5] = [
    (
        &["HashMap", "HashSet", "RandomState"],
        "a hash map's iteration order is random per process: a `BTreeMap` or a `BTreeSet`",
    ),
    (
        &["SystemTime", "Instant", "UNIX_EPOCH", "Utc::now", "Local::now"],
        "the wall clock: a strategy's time is its bar's or its tick's",
    ),
    (
        &["OrderClientIdGenerator"],
        "draws its session from the OS: the host mints every order client id",
    ),
    (
        &["std::env", "std::fs", "std::net", "std::thread", "std::process"],
        "the machine the file runs on (its environment, files, network, threads, process): the host lends all it reads",
    ),
    (
        &["static ", "thread_local!", "OnceLock", "LazyLock", "Atomic"],
        "process-wide state outlives a run: a second run in the process (a scan's, a window's) starts from the first's",
    ),
];

/// Whether the code of one line names `needle`: `static ` as an item, `Atomic` as the start of a name, a path or a
/// macro (`std::fs`, `thread_local!`) not inside a longer name, any other needle as a whole name.
fn names(code: &str, needle: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut words = code.split(|c: char| !ident(c));
    match needle {
        "static " => {
            let unscoped = code.strip_prefix("pub").map_or(code, |rest| {
                rest.strip_prefix('(').and_then(|r| r.split_once(')')).map_or(rest, |(_, r)| r)
            });
            unscoped.trim_start().starts_with(needle)
        }
        "Atomic" => words.any(|w| w.starts_with(needle)),
        _ if needle.contains("::") || needle.ends_with('!') => {
            code.match_indices(needle).any(|(at, _)| {
                code[..at].chars().next_back().is_none_or(|c| !ident(c))
                    && code[at + needle.len()..].chars().next().is_none_or(|c| !ident(c))
            })
        }
        _ => words.any(|w| w == needle),
    }
}

/// **Every shipped `.rs` names nothing that makes two runs of it differ** ([`UNSTEADY`], and the SDK's
/// `vike_model::time::clock::WALL_CLOCK_READERS`): a hash map's order, the wall clock, an id the OS seeds, the
/// machine, process-wide state. A strategy must be deterministic: replay and backtest = live. Its `#[cfg(test)]`
/// items and comments are skipped as [`no_file_calls_a_platform_transcendental`] skips them.
#[test]
fn no_file_names_what_makes_two_runs_differ() {
    assert!(names("use std::collections::HashMap;", "HashMap"), "the check finds one");
    assert!(!names("let hash_map_size = 3;", "HashMap") && !names("x.instant_fill()", "Instant"));
    assert!(names("pub(crate) static N: u32 = 1;", "static ") && !names("&'static str", "static "));
    assert!(
        names("let n = AtomicU64::new(0);", "Atomic") && names("::std::fs::read(p)", "std::fs")
    );
    assert!(!names("my_std::fsx()", "std::fs") && !names("broker.now()", "Utc::now"));
    let Some(root) = root() else { return };
    let clock = vike_model::time::clock::WALL_CLOCK_READERS;
    let mut sources: Vec<(&[&str], &str)> = UNSTEADY.to_vec();
    sources
        .push((&clock, "an SDK wall-clock reader: a strategy's time is its bar's or its tick's"));
    let files = rust_files(&root);
    assert!(files.len() >= gallery::FILES.len(), "the scan read {} files", files.len());
    let mut found = Vec::new();
    for rel in &files {
        let text = read(&root.join(rel));
        let lines: Vec<&str> = text.lines().collect();
        let test_items = cfg_test_ranges(&lines);
        for &(start, _, closed) in &test_items {
            assert!(closed, "{rel}: the test item opening at line {} never closes", start + 1);
        }
        let in_test =
            |i: usize| test_items.iter().any(|&(start, end, _)| (start..end).contains(&i));
        for (i, line) in lines.iter().enumerate() {
            let code = line.trim_start();
            if in_test(i) || code.starts_with("//") {
                continue;
            }
            for (needles, why) in &sources {
                if let Some(needle) = needles.iter().find(|n| names(code, n)) {
                    found.push(format!("  {rel}:{} names `{}`: {why}", i + 1, needle.trim_end()));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "a strategy must be deterministic: replay and backtest = live. These lines reach what makes two runs \
         of one file differ:\n{}",
        found.join("\n")
    );
}
