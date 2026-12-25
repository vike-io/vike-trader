use super::*;

use std::sync::atomic::{AtomicUsize, Ordering};

/// A private directory under the system temp dir, unique per process and per call (this crate
/// takes no `tempfile`), removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("vike-shipped-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).expect("scratch dir");
        Self(p)
    }

    fn at(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn put(root: &Path, relative: &str, body: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, body).expect("write");
}

fn paths(list: &[&str]) -> Vec<PathBuf> {
    list.iter().map(PathBuf::from).collect()
}

/// A user's folder as the retired seed left it: a copy of today's library, a copy of the version the seed
/// copied (the library moved on since), an edited copy, the user's own file, a licence copy and a dot name.
fn as_the_seed_left_it(d: &Scratch) -> (PathBuf, PathBuf, PathBuf) {
    let library = d.at("vendor/vike-strategies");
    let seeded = d.at("vendor/vike-strategies-seeded");
    let mine = d.at("users/local/strategies");
    put(&library, "trend/momentum.rs", "// momentum\n");
    put(&library, "trend/breakout.rs", "// breakout, the new release\n");
    put(&library, "other/example.rs", "// example\n");
    put(&library, "LICENSE-MIT", "licence\n");
    put(&seeded, "trend/breakout.rs", "// breakout\n");
    put(&mine, "trend/momentum.rs", "// momentum\n");
    put(&mine, "trend/breakout.rs", "// breakout\n");
    put(&mine, "other/example.rs", "// example, edited\n");
    put(&mine, "mine/own.rs", "// mine\n");
    put(&mine, "LICENSE-MIT", "licence\n");
    put(&mine, ".hidden.rs", "// momentum\n");
    (library, seeded, mine)
}

#[test]
fn a_library_copy_is_identical_to_the_library_or_to_what_the_seed_copied() {
    let d = Scratch::new();
    let (library, seeded, mine) = as_the_seed_left_it(&d);
    assert_eq!(
        library_copies(&[library.as_path(), seeded.as_path()], &mine).expect("read"),
        paths(&["LICENSE-MIT", "trend/breakout.rs", "trend/momentum.rs"]),
        "the edited copy and the user's own file are not copies"
    );
    assert_eq!(
        library_copies(&[library.as_path()], &mine).expect("read"),
        paths(&["LICENSE-MIT", "trend/momentum.rs"]),
        "without the seed's record, only today's library counts"
    );
    assert!(library_copies(&[library.as_path()], &d.at("no-folder")).expect("read").is_empty());
}

#[test]
fn archiving_writes_the_manifest_and_moves_the_chosen_files_deleting_nothing() {
    let d = Scratch::new();
    let (library, _, mine) = as_the_seed_left_it(&d);
    let to = d.at("users/local/archive/library-copies-1");
    archive(&mine, &to, &paths(&["trend/momentum.rs", "LICENSE-MIT"])).expect("archive");
    assert!(!mine.join("trend/momentum.rs").exists(), "moved out");
    assert_eq!(std::fs::read_to_string(to.join("trend/momentum.rs")).unwrap(), "// momentum\n");
    assert_eq!(
        std::fs::read_to_string(to.join(ARCHIVE_MANIFEST)).unwrap(),
        "trend/momentum.rs\nLICENSE-MIT\n"
    );
    assert!(mine.join("trend/breakout.rs").exists(), "not chosen, not moved");
    assert!(library.join("trend/momentum.rs").exists(), "the library is never touched");
}

#[test]
fn an_archive_is_never_written_over_and_a_name_may_not_climb_out() {
    let d = Scratch::new();
    let (_, _, mine) = as_the_seed_left_it(&d);
    let to = d.at("users/local/archive/library-copies-1");
    put(&to, "trend/momentum.rs", "// archived before\n");
    let refused = archive(&mine, &to, &paths(&["LICENSE-MIT", "trend/momentum.rs"]));
    assert_eq!(refused.expect_err("taken").kind(), io::ErrorKind::AlreadyExists);
    assert!(mine.join("LICENSE-MIT").exists(), "refused before anything moved");
    assert!(!to.join(ARCHIVE_MANIFEST).exists(), "refused before the manifest");
    let refused = archive(&mine, &to, &paths(&["../escape.rs"]));
    assert_eq!(refused.expect_err("climbs").kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn the_edited_mark_is_a_library_twin_with_other_bytes() {
    let d = Scratch::new();
    let (library, _, mine) = as_the_seed_left_it(&d);
    assert!(differs_from_shipped(&library, &mine, Path::new("other/example.rs")));
    assert!(!differs_from_shipped(&library, &mine, Path::new("trend/momentum.rs")), "as shipped");
    assert!(!differs_from_shipped(&library, &mine, Path::new("mine/own.rs")), "no twin, no mark");
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_in_the_users_folder_is_never_a_copy() {
    let d = Scratch::new();
    let (library, _, mine) = as_the_seed_left_it(&d);
    std::os::unix::fs::symlink(library.join("trend/momentum.rs"), mine.join("trend/linked.rs"))
        .expect("link");
    std::os::unix::fs::symlink(library.join("trend/momentum.rs"), library.join("trend/linked.rs"))
        .expect("link");
    assert!(
        !library_copies(&[library.as_path()], &mine)
            .expect("read")
            .contains(&PathBuf::from("trend/linked.rs"))
    );
}

#[test]
fn the_library_spelling_names_a_relative_file() {
    assert_eq!(
        library_relative("vendor/vike-strategies/trend/momentum.rs"),
        Some("trend/momentum.rs")
    );
    assert_eq!(library_relative("trend/momentum.rs"), None);
    assert_eq!(library_relative("vendor/vike-strategies/"), None);
    assert_eq!(library_relative("vendor/vike-strategies-seeded/x.rs"), None);
}

/// A library file becomes the user's by ONE copy: created when absent, nothing when the same bytes are there, a
/// different file of the user's is refused and never overwritten, a dry run writes nothing.
#[test]
fn a_library_file_is_copied_once_and_never_over_a_different_one() {
    let d = Scratch::new();
    let s = d.at("vendor/vike-strategies");
    put(&s, "trend/momentum.rs", "// momentum\n");
    let mine = d.at("users/local/strategies");
    let file = Path::new("trend/momentum.rs");
    let copy = |dry_run| copy_library_file(&s, &mine, file, dry_run);
    assert_eq!(copy(true).expect("a dry run"), LibraryCopy::Copied);
    assert!(!mine.join(file).exists(), "a dry run writes nothing");
    assert_eq!(copy(false).expect("copied"), LibraryCopy::Copied);
    assert_eq!(std::fs::read_to_string(mine.join(file)).expect("read"), "// momentum\n");
    assert_eq!(copy(false).expect("the same bytes"), LibraryCopy::AlreadyThere);

    put(&mine, "trend/momentum.rs", "// mine\n");
    let refused = copy(false).expect_err("a different file");
    assert!(matches!(refused, LibraryCopyRefusal::Differs { .. }), "{refused}");
    assert!(refused.to_string().contains("never overwritten"), "{refused}");
    assert_eq!(
        std::fs::read_to_string(mine.join(file)).expect("read"),
        "// mine\n",
        "the user's file is untouched"
    );

    let missing = copy_library_file(&s, &mine, Path::new("nope.rs"), false).expect_err("absent");
    assert!(matches!(missing, LibraryCopyRefusal::NotInLibrary { .. }), "{missing}");
}
