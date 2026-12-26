//! The FALLBACK's reasons, over folders that stand for a cgroup a process may not hand on (plain files where the
//! kernel's are): each refusal is told by name and leaves the folder as it was. The kernel's half, a real delegated
//! cgroup, is `crates/vike-sandbox/tests/job_cgroup.rs`'s.

use super::*;

/// The files of a folder that stands for a cgroup, each `(name, text)`.
type Files<'a> = &'a [(&'a str, &'a str)];

/// A folder holding `files`, each `(name, text)`.
fn cgroup_of(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("scratch");
    for (name, text) in files {
        fs::write(dir.path().join(name), text).expect("a file");
    }
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("listed")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn every_reason_not_to_claim_is_told_and_changes_nothing() {
    let me = 4242;
    let complete = [
        ("cgroup.controllers", "cpuset cpu io memory pids"),
        ("cgroup.kill", ""),
        ("memory.peak", "0"),
        ("cgroup.procs", "4242\n"),
    ];
    let not_a_cgroup = tempfile::tempdir().expect("scratch");
    assert!(matches!(JobCgroups::claim_in(not_a_cgroup.path(), me), Err(Unclaimed::NoCgroup2(_))));
    let cases: [(Files<'_>, Unclaimed); 3] = [
        (
            &[("cgroup.controllers", "memory io pids"), complete[1], complete[2], complete[3]],
            Unclaimed::Controllers("cpu".to_string()),
        ),
        (&[complete[0], complete[2], complete[3]], Unclaimed::Kernel("cgroup.kill")),
        (
            &[complete[0], complete[1], complete[2], ("cgroup.procs", "1\n4242\n7\n")],
            Unclaimed::Shared(2),
        ),
    ];
    for (files, expected) in cases {
        let dir = cgroup_of(files);
        let before = names(dir.path());
        let why = JobCgroups::claim_in(dir.path(), me).expect_err("no claim");
        assert_eq!(why, expected);
        assert!(!why.to_string().is_empty(), "it says why");
        assert_eq!(names(dir.path()), before, "a refusal leaves the cgroup as it was");
    }
}
