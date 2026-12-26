//! The DISK bound on the log directory (`vike_log::DEFAULT_MAX_LOG_DAYS` days under
//! `vike_log::DEFAULT_MAX_FILE_BYTES` per file and `vike_log::DEFAULT_MAX_TOTAL_BYTES` per prefix),
//! and the prefix rule that makes it safe to have one. Two properties, and the second is why the
//! first can be a DEFAULT:
//!
//!   1. Retention actually deletes. `vike_log::rolling_file::RollingFile` prunes when it OPENS a
//!      part, i.e. at BUILD time too, so this is deterministic and needs no clock and no rotation
//!      wait. (The roll inside one day and across days needs the clock seam:
//!      `crates/vike-log/src/rolling_file_tests.rs`.)
//!   2. Pruning is scoped to ONE binary. It touches only names that parse as its own prefix's
//!      (`<prefix>[@<slot>].<YYYY-MM-DD>[.<part>]`), so a prefix that is a PREFIX OF ANOTHER (`vike`
//!      vs `vike-tradehub.<date>`) deletes nothing of the other's. (Two processes of ONE prefix
//!      write separate slots: `crates/vike-log/src/rolling_file_tests.rs` again.)

use std::io::Write;
use std::path::Path;

use vike_log::rolling_file::RollingFile;
use vike_log::{
    DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_LOG_DAYS, DEFAULT_MAX_TOTAL_BYTES, LogConfig,
    effective_file_prefix,
};

/// A scratch directory that removes itself (a `tempfile::TempDir`, named O_EXCL).
struct Scratch(tempfile::TempDir);

impl Scratch {
    fn new(tag: &str) -> Self {
        Self(
            tempfile::Builder::new()
                .prefix(&format!("vike-log-retention-{tag}-"))
                .tempdir()
                .expect("scratch dir"),
        )
    }
    fn path(&self) -> &Path {
        self.0.path()
    }
    /// The files in the directory, the writer's slot lock files (`.<prefix>.lock`) left out.
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.path())
            .expect("read scratch")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.ends_with(".lock"))
            .collect();
        v.sort();
        v
    }
}

/// A planted log file. The order retention prunes in is the DATE (then part) its name carries, so
/// planted files need no distinct timestamps.
fn plant(dir: &Path, name: &str) {
    let mut f = std::fs::File::create(dir.join(name)).expect("plant log file");
    writeln!(f, "{{\"old\":true}}").expect("write planted file");
}

/// A planted log file of exactly `bytes` bytes, for the total cap.
fn plant_sized(dir: &Path, name: &str, bytes: usize) {
    std::fs::write(dir.join(name), vec![b'x'; bytes]).expect("plant log file");
}

/// Build the writer the way `init_with_reload` does, from a `LogConfig`'s three caps, so the test
/// exercises the real construction path rather than a hand-rolled imitation of it.
fn build(dir: &Path, prefix: &str, config: &LogConfig) -> RollingFile {
    RollingFile::open(
        dir,
        prefix,
        config.file_max_days,
        config.file_max_bytes,
        config.file_max_total_bytes,
    )
    .expect("the writer opens in a writable scratch dir")
}

fn keep_days(days: Option<usize>) -> LogConfig {
    LogConfig { file_max_days: days, ..Default::default() }
}

/// The bound BITES: with six days already present and a retention of three, building the writer
/// leaves three: the two newest survivors plus today's, the one it is about to write.
///
/// ⚠ The planted dates are in 2020 on purpose: the writer names its new file for TODAY, so a
/// planted file dated today would be reopened instead of a further one created, and the count
/// would be off by one. A fixed past window can never collide with the day the suite runs.
#[test]
fn retention_prunes_old_files_on_build() {
    let s = Scratch::new("prunes");
    for d in ["2020-01-01", "2020-01-02", "2020-01-03", "2020-01-04", "2020-01-05", "2020-01-06"] {
        plant(s.path(), &format!("app.{d}"));
    }
    assert_eq!(s.names().len(), 6, "planted files: {:?}", s.names());

    drop(build(s.path(), "app", &keep_days(Some(3))));

    let after = s.names();
    assert_eq!(
        after.len(),
        3,
        "a retention of 3 days must leave 3 files (2 survivors + the newly opened one); got {after:?}"
    );
    assert!(
        after.iter().any(|n| n == "app.2020-01-05") && after.iter().any(|n| n == "app.2020-01-06"),
        "the NEWEST days must be the ones kept; got {after:?}"
    );
}

/// `None` means "keep everything", so a deployment that archives its own logs is not forced into
/// a retention.
#[test]
fn no_retention_keeps_every_file() {
    let s = Scratch::new("keeps");
    for d in ["2020-01-01", "2020-01-02", "2020-01-03", "2020-01-04", "2020-01-05", "2020-01-06"] {
        plant(s.path(), &format!("app.{d}"));
    }
    let config =
        LogConfig { file_max_days: None, file_max_total_bytes: None, ..Default::default() };
    drop(build(s.path(), "app", &config));
    assert!(s.names().len() >= 6, "with no retention nothing may be deleted; got {:?}", s.names());
}

/// The total cap removes the OLDEST first, by date and then by part NUMBER (part 2 before part 10,
/// which a name sort would get wrong), with the open part counted at its cap: 100-byte files, a
/// 100-byte part and 300 in all leave the others 200.
#[test]
fn the_total_cap_prunes_the_oldest_part_first() {
    let s = Scratch::new("total");
    for name in ["app.2020-01-01.2", "app.2020-01-01.10", "app.2020-01-02"] {
        plant_sized(s.path(), name, 100);
    }
    let config = LogConfig {
        file_max_days: None,
        file_max_bytes: Some(100),
        file_max_total_bytes: Some(300),
        ..Default::default()
    };
    drop(build(s.path(), "app", &config));

    let after = s.names();
    assert_eq!(after.len(), 3, "one planted file must go for today's; got {after:?}");
    assert!(
        !after.iter().any(|n| n == "app.2020-01-01.2"),
        "the oldest part must be the one pruned; got {after:?}"
    );
    assert!(
        after.iter().any(|n| n == "app.2020-01-01.10")
            && after.iter().any(|n| n == "app.2020-01-02")
    );
}

/// ⚠ THE ONE THAT KEEPS PRUNING SCOPED. Under the harshest caps (one day, nothing else kept), a
/// binary whose prefix is a PREFIX of other binaries' (`vike`) prunes only its own files: neither
/// `vike-app.*` nor `vike-tradehub.*`, nor a file of its own prefix whose name is not a log name.
#[test]
fn a_prefix_of_another_prefix_prunes_nothing_of_the_other_binarys_logs() {
    let s = Scratch::new("collide");
    // Two binaries' files in one shared log directory...
    for d in ["2026-08-01", "2026-08-02", "2026-08-03"] {
        plant(s.path(), &format!("vike-app.{d}"));
        plant(s.path(), &format!("vike-tradehub.{d}"));
    }
    // ...and two of the `vike` prefix: an old log, and a file that is no log name.
    plant(s.path(), "vike.2020-01-01");
    plant(s.path(), "vike.notes");

    let config =
        LogConfig { file_max_days: Some(1), file_max_total_bytes: Some(0), ..Default::default() };
    drop(build(s.path(), "vike", &config));

    let after = s.names();
    let foreign = after
        .iter()
        .filter(|n| n.starts_with("vike-app.") || n.starts_with("vike-tradehub."))
        .count();
    assert_eq!(foreign, 6, "another binary's files must all survive; got {after:?}");
    assert!(
        after.iter().any(|n| n == "vike.notes"),
        "a name that is no log name stays; got {after:?}"
    );
    assert!(!after.iter().any(|n| n == "vike.2020-01-01"), "its own old log goes; got {after:?}");
    assert_eq!(after.len(), 8, "6 foreign + `vike.notes` + today's; got {after:?}");
}

/// ...and the prefix itself: an unset prefix resolves to THIS executable's name, so two binaries
/// sharing a log directory cannot share a prefix (one set of files and caps) by default.
#[test]
fn the_default_prefix_is_the_executable_name() {
    assert_eq!(effective_file_prefix("", Some("vike-recorder")), "vike-recorder");
    assert_eq!(effective_file_prefix("   ", Some("backtest")), "backtest");
    // An explicit prefix always wins — the binaries that already set one are unaffected.
    assert_eq!(effective_file_prefix("vike-app", Some("vike-app.exe")), "vike-app");
    // Last resort when the executable cannot be read at all.
    assert_eq!(effective_file_prefix("", None), "vike");
    assert_eq!(effective_file_prefix("", Some("  ")), "vike");
}

/// The default config arms all three bounds and leaves the prefix to the executable.
#[test]
fn retention_is_on_by_default_and_the_prefix_is_unset() {
    let config = LogConfig::default();
    assert_eq!(
        config.file_max_days,
        Some(DEFAULT_MAX_LOG_DAYS),
        "the default must ARM the disk bound; an opt-in retention is the failure being fixed"
    );
    assert_eq!(config.file_max_bytes, Some(DEFAULT_MAX_FILE_BYTES), "one day's file is capped");
    assert_eq!(config.file_max_total_bytes, Some(DEFAULT_MAX_TOTAL_BYTES), "one prefix is capped");
    assert!(
        config.file_prefix.is_empty(),
        "the default prefix must be empty (derive from the executable). A shared literal default \
         plus a retention default is how one binary deletes another's logs"
    );
}
