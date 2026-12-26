//! `Manifest`'s commit index ([`CommitIndex`]) against the scan it replaced, through every edit.

use super::*;

fn fe(name: &str, date: &str, keys: &[&str]) -> FileEntry {
    FileEntry {
        name: name.to_string(),
        date: date.parse().unwrap(),
        ts_min: 0,
        ts_max: 1,
        rows: 1,
        commit_keys: keys.iter().map(|k| k.to_string()).collect(),
    }
}

/// What `has_commit` answered before the index: a scan of every key's text.
fn scanned(m: &Manifest, key: &str) -> bool {
    m.orphan_commits().iter().any(|c| c == key)
        || m.files().iter().any(|f| f.commit_keys.iter().any(|c| c == key))
}

/// The index answers every key as the scan does and counts exactly what the fields hold.
#[track_caller]
fn agrees(m: &Manifest, keys: &[&str]) {
    for key in keys {
        assert_eq!(m.has_commit(key), scanned(m, key), "{key}");
    }
    assert!(m.commit_index_is_exact(), "{m:?}");
}

/// Every edit keeps a BUILT index in step: a part pushed, parts removed (a key on two parts stays
/// spent while one of them is listed), orphans added, a frame applied (its adds, its removes, its
/// `keys_add` and its `keys_rm`), and the keys dropped.
#[test]
fn every_edit_keeps_the_built_index_in_step() {
    let keys = ["a", "b", "spanning", "orphan", "late", "never", "pmxt:keep"];
    let mut m = Manifest {
        version: 1,
        files: vec![fe("part-00001.parquet", "2026-01-01", &["a", "spanning"])],
        ..Manifest::empty()
    };
    agrees(&m, &keys); // the first question builds it

    m.push_file(fe("part-00001.parquet", "2026-01-02", &["spanning", "b"]));
    agrees(&m, &keys);

    let gone = m.remove_files(|f| f.date.to_string() == "2026-01-01");
    assert_eq!(gone.len(), 1);
    assert!(m.has_commit("spanning"), "still on the second day's part");
    assert!(!m.has_commit("a"), "its one part left");
    agrees(&m, &keys);

    m.add_orphans(vec!["orphan".into()]);
    agrees(&m, &keys);

    m.apply(&DeltaFrame {
        version: 2,
        files_add: vec![fe("part-c00000002.parquet", "2026-01-02", &["late", "pmxt:keep"])],
        files_rm: vec![("part-00001.parquet".into(), "2026-01-02".parse().unwrap())],
        keys_add: vec!["a".into(), "orphan".into()],
        ..Default::default()
    });
    assert!(m.has_commit("a") && !m.has_commit("b") && !m.has_commit("spanning"));
    assert_eq!(m.orphan_commits(), ["orphan", "a"], "a key already spent is not added twice");
    agrees(&m, &keys);

    m.apply(&DeltaFrame { version: 3, keys_rm: vec!["late".into()], ..Default::default() });
    assert!(!m.has_commit("late") && m.has_commit("pmxt:keep"));
    agrees(&m, &keys);

    m.drop_commit_keys();
    assert!(keys.iter().all(|k| !m.has_commit(k)));
    agrees(&m, &keys);
}

/// A manifest read from its files carries no built index, and a clone of one that is built carries
/// it along, equal to the original either way.
#[test]
fn the_index_is_not_on_disk_and_not_compared() {
    let m = Manifest {
        version: 1,
        files: vec![fe("part-00001.parquet", "2026-01-01", &["a"])],
        ..Manifest::empty()
    };
    let read: Manifest = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(m.has_commit("a"));
    assert_eq!(read, m, "a built index changes no equality");
    assert!(read.has_commit("a") && !read.has_commit("b"));
    let copy = m.clone();
    assert!(copy.commit_index_is_exact() && copy.has_commit("a"));
}
